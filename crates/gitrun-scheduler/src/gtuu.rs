//! GTUU — GitRun Updater Utility.
//!
//! Updates GitRun-managed *permanent* runner containers one at a time when a
//! new runner image is available. Dynamic runners are left alone: they pick
//! up the current image automatically whenever the autoscaler recreates them,
//! so there's no need to touch them here.
//!
//! Ported from `autoscaler/gitrun_updater_utility.py`, with one correctness
//! fix: the Python `token()` helper computed the token, checked it wasn't
//! empty, but never returned it — so every `Authorization: Bearer {token()}`
//! header actually sent the literal string "Bearer None". GTUU would have
//! failed on its very first authenticated call any time it was actually
//! invoked with `GITRUN_AUTO_CONTAINER_UPDATE=true`. This module takes the
//! token as an explicit constructor argument instead, so it can't be
//! silently dropped again.

#[cfg(verus)]
use vstd::prelude::{verus_spec, verus_verify};

#[cfg(not(any(kani, verus)))]
use crate::docker::{self, sanitize};
#[cfg(not(any(kani, verus)))]
use crate::github::GitHubClient;
#[cfg(not(any(kani, verus)))]
use std::fs;
#[cfg(all(unix, not(any(kani, verus))))]
use std::fs::OpenOptions;
#[cfg(all(unix, not(any(kani, verus))))]
use std::os::fd::AsRawFd;
#[cfg(all(unix, not(any(kani, verus))))]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(not(any(kani, verus)))]
use std::path::{Path, PathBuf};
#[cfg(not(any(kani, verus)))]
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
#[cfg(not(any(kani, verus)))]
use thiserror::Error;

#[derive(Debug, Error)]
#[cfg(not(any(kani, verus)))]
pub enum GtuuError {
    #[error("another GTUU run is already active")]
    AlreadyRunning,
    #[error(transparent)]
    Docker(#[from] crate::docker::DockerError),
    #[error(transparent)]
    GitHub(#[from] crate::github::GitHubError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("GitVault secret resolution failed: {0}")]
    Vault(String),
    #[error("GitDockRun binding state could not be verified: {0}")]
    DockBinding(String),
    #[error("local runner image refresh failed: {0}")]
    RunnerImageRefresh(String),
}

#[cfg(not(any(kani, verus)))]
pub type Result<T> = std::result::Result<T, GtuuError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub enum UpdateOutcome {
    Updated,
    Current,
    Busy,
    Missing,
    Offline,
}

/// Filesystem lock preventing two GTUU runs from overlapping.
///
/// On Unix, a persistent sidecar file is locked with nonblocking `flock`
/// before inspecting or reclaiming the legacy PID directory. The kernel
/// releases that lock on process exit, including SIGKILL, and the sidecar is
/// deliberately never unlinked: unlinking a lock file can split contenders
/// across different inodes. Holding this guard across the stale-check and
/// directory rename prevents concurrent current-version GTUU runs from
/// reclaiming a newly-created live lock based on an earlier stale observation.
///
/// Non-Unix platforms retain an age-based PID-directory fallback because
/// portable process-liveness checks are unavailable there. It can reclaim an
/// old live lock after the cutoff, so its race and crash-recovery guarantees
/// are weaker than the Unix flock implementation.
#[cfg(not(any(kani, verus)))]
pub struct GtuuLock {
    path: PathBuf,
    #[cfg(unix)]
    _guard: fs::File,
}

/// Fallback age for locks whose owner cannot be determined. Unix checks
/// valid PIDs directly; the non-Unix fallback uses this age cutoff for every
/// lock and can therefore reclaim an unusually long-running operation.
#[cfg(not(any(kani, verus)))]
const STALE_LOCK_AGE: Duration = Duration::from_secs(60 * 60);

#[cfg(not(any(kani, verus)))]
impl GtuuLock {
    pub fn acquire(state_dir: &Path) -> Result<Self> {
        Self::acquire_with_retry(state_dir, Duration::ZERO)
    }

    /// Wait for an in-flight scheduler reconciliation or GTUU operation to
    /// release the lifecycle lock before starting a system update.
    ///
    /// Scheduler reconciliation intentionally uses the nonblocking acquire
    /// path so it can defer a repository cycle instead of stalling its poll
    /// loop. System updates use this bounded retry path because failing on a
    /// short-lived reconciliation would make ordinary updates spuriously fail.
    pub fn acquire_wait(state_dir: &Path, timeout: Duration) -> Result<Self> {
        Self::acquire_with_retry(state_dir, timeout)
    }

    fn acquire_with_retry(state_dir: &Path, timeout: Duration) -> Result<Self> {
        let deadline = Instant::now() + timeout;
        loop {
            match Self::acquire_once(state_dir) {
                Err(GtuuError::AlreadyRunning) if Instant::now() < deadline => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    std::thread::sleep(remaining.min(Duration::from_millis(100)));
                }
                result => return result,
            }
        }
    }

    fn acquire_once(state_dir: &Path) -> Result<Self> {
        fs::create_dir_all(state_dir)?;
        // Serialize stale detection, reclamation, and creation as one critical
        // section. A PID check followed by rename alone is racy: another
        // process can replace the stale directory between those operations.
        #[cfg(unix)]
        let guard = acquire_guard(state_dir)?;
        let path = state_dir.join("gtuu.lock");

        loop {
            match fs::create_dir(&path) {
                Ok(()) => {
                    if let Err(error) = fs::write(path.join("pid"), std::process::id().to_string())
                    {
                        let _ = fs::remove_dir_all(&path);
                        return Err(error.into());
                    }
                    return Ok(Self {
                        path,
                        #[cfg(unix)]
                        _guard: guard,
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    if !is_stale(&path) {
                        return Err(GtuuError::AlreadyRunning);
                    }

                    // Reclaim atomically: rename the stale lock out of the
                    // canonical path first. If another GTUU process wins the
                    // race, its successful rename removes our stale source
                    // and we simply retry against the canonical path.
                    let quarantine = state_dir.join(format!(
                        "gtuu.lock.reclaim-{}-{}",
                        std::process::id(),
                        SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_nanos())
                            .unwrap_or(0)
                    ));
                    match fs::rename(&path, &quarantine) {
                        Ok(()) => {
                            let _ = fs::remove_dir_all(&quarantine);
                        }
                        Err(rename_error)
                            if rename_error.kind() == std::io::ErrorKind::NotFound =>
                        {
                            continue;
                        }
                        Err(rename_error) => return Err(rename_error.into()),
                    }
                }
                Err(error) => return Err(GtuuError::Io(error)),
            }
        }
    }
}

#[cfg(all(unix, not(any(kani, verus))))]
fn acquire_guard(state_dir: &Path) -> Result<fs::File> {
    let guard_path = state_dir.join("gtuu.lock.guard");
    let guard = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(guard_path)?;
    // The guard file is intentionally persistent. Never unlink it after
    // unlocking, or a waiter could hold the old inode while a third process
    // locks a newly-created inode at the same path.
    let result = unsafe { libc::flock(guard.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if result != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EWOULDBLOCK)
            || error.raw_os_error() == Some(libc::EAGAIN)
        {
            return Err(GtuuError::AlreadyRunning);
        }
        return Err(error.into());
    }
    Ok(guard)
}

/// On Unix, a readable PID is checked for liveness and an absent or
/// unreadable PID falls back to the age cutoff. On non-Unix systems, all
/// locks use the age cutoff because portable process-liveness checks are not
/// available in this implementation.
#[cfg(not(any(kani, verus)))]
fn is_stale(lock_path: &Path) -> bool {
    #[cfg(unix)]
    {
        let recorded_pid: Option<u32> = fs::read_to_string(lock_path.join("pid"))
            .ok()
            .and_then(|raw| raw.trim().parse().ok());
        match recorded_pid {
            Some(pid) => !process_is_alive(pid),
            None => lock_age_exceeded(lock_path),
        }
    }

    #[cfg(not(unix))]
    {
        // Do not treat an unverifiable PID as definitely alive forever: that
        // would make a crash-abandoned lock unrecoverable on non-Unix hosts.
        // Without a portable liveness query, the fallback is necessarily
        // age-based and less precise than Unix flock + PID validation.
        lock_age_exceeded(lock_path)
    }
}

#[cfg(not(any(kani, verus)))]
fn lock_age_exceeded(lock_path: &Path) -> bool {
    fs::metadata(lock_path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age > STALE_LOCK_AGE)
}

#[cfg(all(unix, not(any(kani, verus))))]
fn process_is_alive(pid: u32) -> bool {
    // PID 0 and values that cannot fit in kill(2)'s signed pid_t are not
    // valid process IDs here. In particular, casting u32::MAX would turn it
    // into -1, which has process-group-wide signal semantics.
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    // Signal 0 performs no actual signal delivery, only existence/permission
    // checks (see kill(2)) — the standard portable way to ask "is this PID
    // alive" without a `/proc` dependency.
    let result = unsafe { libc_kill(pid as i32, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(1) // EPERM: alive, just not ours
}

#[cfg(unix)]
extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}

#[cfg(not(any(kani, verus)))]
impl Drop for GtuuLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.path.join("pid"));
        let _ = fs::remove_dir(&self.path);
        // Unlock explicitly before the guard file is closed. The sidecar inode
        // remains persistent so contenders always coordinate on the same lock.
        #[cfg(unix)]
        {
            let _ = unsafe { libc::flock(self._guard.as_raw_fd(), libc::LOCK_UN) };
        }
    }
}

#[cfg(not(any(kani, verus)))]
type SecretEnvForRepo<'a> = dyn Fn(&str) -> std::result::Result<Vec<(String, String)>, String> + 'a;

#[cfg(not(any(kani, verus)))]
pub struct GtuuConfig<'a> {
    /// Protected service state directory used for durable conversion intents.
    pub state_dir: &'a Path,
    /// Per-repository runner ceiling used when recovering pending conversions.
    pub max_runners: u32,
    pub image: &'a str,
    pub repositories: &'a [String],
    pub runner_labels: &'a str,
    pub ephemeral: bool,
    pub disable_update: bool,
    pub cpus: &'a str,
    pub memory: &'a str,
    pub pids_limit: &'a str,
    pub shared_cache_volume: &'a str,
    pub cache_scope: &'a str,
    pub network: &'a str,
    pub seccomp_profile: &'a str,
    pub apparmor_profile: &'a str,
    pub docker_socket_gid: &'a str,
    pub runner_home_size: &'a str,
    /// See `docker::RunnerHomeBackend` / `Config::runner_home_backend`.
    pub runner_home_backend: docker::RunnerHomeBackend,
    pub runner_rootfs_read_only: bool,
    pub runner_windows_hyperv_isolation: bool,
    /// Looks up (and decrypts) GitVault secrets for a given repo, returning
    /// them ready to inject as environment variables. Passed as a closure
    /// rather than a fixed list because GTUU updates containers across
    /// potentially many repos in one run, each needing its own repo-scoped
    /// secrets — see `main.rs::vault_env_for_repo`, which this wraps.
    pub secret_env_for_repo: &'a SecretEnvForRepo<'a>,
    pub online_wait_timeout: Duration,
    /// See `Config::gsr_docker_socket_hardening` / `RunnerSpec::docker_socket_hardening`.
    pub docker_socket_hardening: bool,
    /// GSR policy values snapshotted by the runner entrypoint before startup.
    pub gsr_policy_env: &'a [(String, String)],
    /// Repository-specific Docker socket compatibility policy.
    pub docker_socket_enabled_for_repo: &'a dyn Fn(&str) -> bool,
    /// Host-mount-capable repositories require one-use runner registrations.
    pub single_use_for_mounts_for_repo: &'a dyn Fn(&str) -> bool,
}

#[cfg(not(any(kani, verus)))]
fn pending_conversion_directory(state_dir: &Path) -> PathBuf {
    state_dir.join("gtuu-pending-conversions")
}

#[cfg(not(any(kani, verus)))]
fn pending_conversion_path(state_dir: &Path, repo: &str, name: &str) -> PathBuf {
    let mut hash = 14_695_981_039_346_656_037u64;
    for byte in format!("{repo}\0{name}").bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(1_099_511_628_211);
    }
    pending_conversion_directory(state_dir).join(format!("{hash:016x}.intent"))
}

#[cfg(not(any(kani, verus)))]
fn validate_pending_conversion_directory(directory: &Path) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let metadata = fs::symlink_metadata(directory)?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o077 != 0
    {
        return Err(GtuuError::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "GTUU pending-conversion directory must be private and service-owned",
        )));
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn persist_pending_conversion(state_dir: &Path, repo: &str, name: &str) -> Result<PathBuf> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let directory = pending_conversion_directory(state_dir);
    match fs::create_dir(&directory) {
        Ok(()) => fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    // Never chmod through a pre-existing symlink: validate the directory
    // entry before using it as the durable marker namespace.
    validate_pending_conversion_directory(&directory)?;
    // The marker directory's own fsync persists its contents, but not the
    // directory entry that first linked it into state_dir. Persist that parent
    // entry before the old runner can be removed.
    fs::File::open(state_dir)?.sync_all()?;

    let destination = pending_conversion_path(state_dir, repo, name);
    match fs::symlink_metadata(&destination) {
        Ok(metadata) => {
            use std::os::unix::fs::MetadataExt;
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || metadata.nlink() != 1
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.permissions().mode() & 0o077 != 0
            {
                return Err(GtuuError::Io(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "existing GTUU conversion intent is not a private regular file",
                )));
            }
            if fs::read_to_string(&destination)? != format!("{repo}\n{name}\n") {
                return Err(GtuuError::Io(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "GTUU conversion intent key collision",
                )));
            }
            // Make a pre-existing marker durable before recovery relies on it.
            fs::File::open(&directory)?.sync_all()?;
            return Ok(destination);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = directory.join(format!(".{}-{nonce:x}.tmp", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let result = (|| {
        let mut file = options.open(&temporary)?;
        file.write_all(format!("{repo}\n{name}\n").as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, &destination)?;
        fs::File::open(&directory)?.sync_all()?;
        Ok::<(), std::io::Error>(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result?;
    Ok(destination)
}

#[cfg(not(any(kani, verus)))]
fn remove_pending_conversion(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => {
            if let Some(parent) = path.parent() {
                fs::File::open(parent)?.sync_all()?;
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(not(any(kani, verus)))]
fn load_pending_conversions(state_dir: &Path) -> Result<Vec<(PathBuf, String, String)>> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

    let directory = pending_conversion_directory(state_dir);
    let metadata = match fs::symlink_metadata(&directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o077 != 0
    {
        return Err(GtuuError::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "GTUU pending-conversion directory is not private and service-owned",
        )));
    }

    let mut pending = Vec::new();
    for entry in fs::read_dir(&directory)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("intent") {
            continue;
        }
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink()
            || !metadata.is_file()
            || metadata.nlink() != 1
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.permissions().mode() & 0o077 != 0
        {
            return Err(GtuuError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "GTUU pending-conversion intent is not a private regular file",
            )));
        }
        let mut options = fs::OpenOptions::new();
        options
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        let file = options.open(&path)?;
        let mut contents = String::new();
        file.take(4097).read_to_string(&mut contents)?;
        if contents.len() > 4096 {
            return Err(GtuuError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "GTUU pending-conversion intent exceeds its size limit",
            )));
        }
        let mut lines = contents.lines();
        let repo = lines.next().unwrap_or_default().to_owned();
        let name = lines.next().unwrap_or_default().to_owned();
        if lines.next().is_some()
            || !valid_pending_repository(&repo)
            || !valid_pending_runner_name(&name)
            || pending_conversion_path(state_dir, &repo, &name) != path
        {
            return Err(GtuuError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "GTUU pending-conversion intent is malformed",
            )));
        }
        pending.push((path, repo, name));
    }
    // A visible intent may have been renamed into this directory immediately
    // before a crash. Make its directory entry durable before callers use the
    // marker to retire a runner.
    fs::File::open(&directory)?.sync_all()?;
    Ok(pending)
}

#[cfg(not(any(kani, verus)))]
pub fn pending_conversion_count(state_dir: &Path, repo: &str) -> Result<u32> {
    pending_conversion_count_excluding_live(state_dir, repo, &std::collections::HashSet::new())
}

#[cfg(not(any(kani, verus)))]
pub fn pending_conversion_count_excluding_live(
    state_dir: &Path,
    repo: &str,
    live_runner_names: &std::collections::HashSet<String>,
) -> Result<u32> {
    let count = load_pending_conversions(state_dir)?
        .iter()
        .filter(|(_, pending_repo, name)| {
            pending_repo.eq_ignore_ascii_case(repo) && !live_runner_names.contains(name)
        })
        .count();
    Ok(count.min(u32::MAX as usize) as u32)
}

#[cfg(not(any(kani, verus)))]
fn valid_pending_repository(repo: &str) -> bool {
    let Some((owner, name)) = repo.split_once('/') else {
        return false;
    };
    !owner.is_empty()
        && !name.is_empty()
        && !name.contains('/')
        && [owner, name].iter().all(|part| {
            part.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        })
}

#[cfg(not(any(kani, verus)))]
fn valid_pending_runner_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

#[cfg(not(any(kani, verus)))]
struct SingleUseRunnerSpec<'a> {
    repo: &'a str,
    name: &'a str,
    image: &'a str,
    registration_token: &'a str,
    secret_env: &'a [(String, String)],
    docker_socket_enabled: bool,
}

#[cfg(not(any(kani, verus)))]
fn create_single_use_runner(
    client: &GitHubClient,
    config: &GtuuConfig,
    runner: SingleUseRunnerSpec<'_>,
) -> Result<bool> {
    docker::create_runner(&crate::docker::RunnerSpec {
        name: runner.name,
        repo: runner.repo,
        permanent: true,
        registration_token: runner.registration_token,
        image: runner.image,
        labels: config.runner_labels,
        no_default_labels: false,
        ephemeral: true,
        disable_update: config.disable_update,
        cpus: config.cpus,
        memory: config.memory,
        pids_limit: config.pids_limit,
        shared_cache_volume: config.shared_cache_volume,
        cache_scope: config.cache_scope,
        network: config.network,
        seccomp_profile: config.seccomp_profile,
        apparmor_profile: config.apparmor_profile,
        docker_socket_gid: config.docker_socket_gid,
        runner_home_size: config.runner_home_size,
        home_backend: config.runner_home_backend,
        rootfs_read_only: config.runner_rootfs_read_only,
        secret_env: runner.secret_env,
        gsr_policy_env: config.gsr_policy_env,
        is_windows: false,
        workflow_job_name: None,
        workflow_run_id: None,
        workflow_job_id: None,
        workload_routing_id: None,
        prewarm_workload_id: None,
        prewarm_target_epoch: None,
        prewarm_hold_until_epoch: None,
        dock_target: false,
        docker_socket_enabled: runner.docker_socket_enabled,
        docker_socket_hardening: config.docker_socket_hardening,
        windows_hyperv_isolation: config.runner_windows_hyperv_isolation,
    })?;
    wait_for_online(client, runner.repo, runner.name, config.online_wait_timeout)
}

#[cfg(not(any(kani, verus)))]
fn other_live_runner_count<'a>(
    converting_name: &str,
    containers: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> u32 {
    containers
        .into_iter()
        .filter(|(name, status)| {
            if *name == converting_name {
                return false;
            }
            // Match the planner: only an explicitly exited container is
            // unoccupied. Created, dead, removing, paused, and unknown states
            // remain reserved until Docker reports the exact terminal state.
            !status.trim().eq_ignore_ascii_case("exited")
        })
        .count()
        .min(u32::MAX as usize) as u32
}

#[cfg(not(any(kani, verus)))]
fn nonlocal_managed_runner_count<'a>(
    converting_name: &str,
    runners: impl IntoIterator<Item = (&'a str, bool, bool, bool)>,
) -> u32 {
    runners
        .into_iter()
        .filter(|(name, active, represented_by_local_container, managed)| {
            *name != converting_name && *active && !*represented_by_local_container && *managed
        })
        .count()
        .min(u32::MAX as usize) as u32
}

#[cfg(not(any(kani, verus)))]
fn runner_is_dock_bound(config: &GtuuConfig, repo: &str, name: &str) -> Result<bool> {
    crate::api_service::is_dock_bound(config.state_dir, repo, name).map_err(GtuuError::DockBinding)
}

#[cfg(not(any(kani, verus)))]
pub fn has_pending_conversions(state_dir: &Path) -> Result<bool> {
    Ok(!load_pending_conversions(state_dir)?.is_empty())
}

#[cfg(not(any(kani, verus)))]
pub fn has_pending_conversion_for_runner(
    state_dir: &Path,
    repository: &str,
    runner_name: &str,
) -> Result<bool> {
    Ok(load_pending_conversions(state_dir)?
        .iter()
        .any(|(_, repo, name)| repo.eq_ignore_ascii_case(repository) && name == runner_name))
}

#[cfg(not(any(kani, verus)))]
pub fn recover_pending_conversions(
    client: &GitHubClient,
    config: &GtuuConfig,
    repository_filter: Option<&str>,
    new_image_id: &str,
) -> Result<u32> {
    let mut recovered = 0u32;
    for (marker, repo, name) in load_pending_conversions(config.state_dir)? {
        if !config
            .repositories
            .iter()
            .any(|entry| entry.eq_ignore_ascii_case(&repo))
            || repository_filter.is_some_and(|filter| !repo.eq_ignore_ascii_case(filter))
        {
            continue;
        }
        // GSR bans apply to pending recovery exactly as they do to ordinary
        // runner creation. Read failures fail closed and leave the durable
        // intent untouched; banned repositories are deferred before any
        // inventory, cleanup, token request, deregistration, or provisioning.
        let ban_store = crate::gsr_poll::BanStore::load(config.state_dir).map_err(|error| {
            GtuuError::Docker(docker::DockerError::Command(format!(
                "cannot safely recover pending conversion for {repo}: GSR ban state is unreadable: {error}"
            )))
        })?;
        if ban_store.is_banned(&repo) {
            continue;
        }

        // A persistent GitDockRun binding outlives the GitHub job's busy
        // state. Do not let pending conversion recovery destroy its container
        // or runner home; an unreadable registry is an error, never "unbound".
        if runner_is_dock_bound(config, &repo, &name)? {
            continue;
        }
        // Resolve pending recovery only through the GitRun-managed inventory.
        // A Docker name is mutable and may have been claimed by an unrelated
        // container after the original runner was removed. The inventory is
        // filtered by both GitRun's managed-runner marker and repository label,
        // and carries the immutable container ID used for every destructive
        // operation below.
        let inventory = docker::managed_containers(&repo)?;
        let managed = inventory.iter().find(|container| container.name == name);
        let container_id = match managed {
            Some(container) => {
                let current_id = docker::container_id(&name)?;
                if current_id.as_deref() != Some(container.id.as_str()) {
                    return Err(docker::DockerError::Command(format!(
                        "pending GTUU recovery for {repo}/{name} found a Docker name collision; refusing to touch a container whose identity changed"
                    )).into());
                }
                let managed_label = docker::container_label_on(
                    &docker::DockerHost::Local,
                    &container.id,
                    "gitrun.managed",
                )?;
                let repo_label = docker::container_label_on(
                    &docker::DockerHost::Local,
                    &container.id,
                    "gitrun.repo",
                )?;
                if managed_label.as_deref() != Some("true")
                    || repo_label.as_deref() != Some(repo.as_str())
                {
                    return Err(docker::DockerError::Command(format!(
                        "pending GTUU recovery for {repo}/{name} has missing or mismatched GitRun ownership labels"
                    )).into());
                }
                let permanent_label = docker::container_label_on(
                    &docker::DockerHost::Local,
                    &container.id,
                    "gitrun.permanent",
                )?;
                let dynamic_label = docker::container_label_on(
                    &docker::DockerHost::Local,
                    &container.id,
                    "gitrun.dynamic",
                )?;
                let ephemeral_label = docker::container_label_on(
                    &docker::DockerHost::Local,
                    &container.id,
                    "gitrun.ephemeral",
                )?;
                let parse_bool = |label: Option<String>, key: &str| -> Result<bool> {
                    match label.as_deref() {
                        Some("true") => Ok(true),
                        Some("false") => Ok(false),
                        _ => Err(docker::DockerError::Command(format!(
                            "pending GTUU recovery for {repo}/{name} has a missing or invalid {key} ownership label"
                        ))
                        .into()),
                    }
                };
                let permanent = parse_bool(permanent_label, "gitrun.permanent")?;
                let dynamic = parse_bool(dynamic_label, "gitrun.dynamic")?;
                let ephemeral = match ephemeral_label.as_deref() {
                    Some("true") => true,
                    Some("false") | None => false,
                    Some(_) => {
                        return Err(docker::DockerError::Command(format!(
                            "pending GTUU recovery for {repo}/{name} has an invalid gitrun.ephemeral ownership label"
                        ))
                        .into());
                    }
                };
                if permanent == dynamic || permanent != container.permanent {
                    return Err(docker::DockerError::Command(format!(
                        "pending GTUU recovery for {repo}/{name} has inconsistent permanent/dynamic ownership labels"
                    )).into());
                }
                Some((container.id.clone(), ephemeral))
            }
            None => {
                if docker::container_id(&name)?.is_some() {
                    return Err(docker::DockerError::Command(format!(
                        "pending GTUU recovery for {repo}/{name} found a container without matching GitRun ownership labels; refusing to modify it"
                    )).into());
                }
                None
            }
        };
        match container_id {
            Some((container_id, ephemeral)) => {
                if ephemeral {
                    let initial_status = docker::container_status(&container_id)?;
                    let failed_before_registration = matches!(
                        initial_status.as_deref(),
                        Some("created" | "exited" | "dead")
                    );
                    if !failed_before_registration
                        && wait_for_online(client, &repo, &name, config.online_wait_timeout)?
                    {
                        remove_pending_conversion(&marker)?;
                        recovered = recovered.saturating_add(1);
                    } else if failed_before_registration
                        || matches!(
                            docker::container_status(&container_id)?.as_deref(),
                            Some("created" | "exited" | "dead")
                        )
                    {
                        // A replacement that exited before registration can never
                        // become online. Keep a still-booting container untouched,
                        // but safely recreate a confirmed failed replacement.
                        let runners = client.list_runners(&repo)?;
                        let runner = runners.iter().find(|runner| runner.name == name);
                        if runner.is_some_and(|runner| runner.busy) {
                            continue;
                        }
                        // Match the missing-container recovery path: do not retire
                        // a failed replacement unless another runner slot is available.
                        let inventory = docker::managed_containers(&repo)?;
                        let docker_occupied = other_live_runner_count(
                            &name,
                            inventory.iter().map(|container| {
                                (container.name.as_str(), container.status.as_str())
                            }),
                        );
                        let nonlocal_occupied = nonlocal_managed_runner_count(
                            &name,
                            runners.iter().map(|runner| {
                                (
                                    runner.name.as_str(),
                                    runner.is_online() || runner.busy,
                                    inventory
                                        .iter()
                                        .any(|container| container.name == runner.name),
                                    runner.labels.iter().any(|label| {
                                        label.name == "gitrun" || label.name == "gitrun-ci"
                                    }),
                                )
                            }),
                        );
                        if docker_occupied.saturating_add(nonlocal_occupied) >= config.max_runners {
                            continue;
                        }
                        let registration_token = client.registration_token(&repo)?;
                        let secret_env =
                            (config.secret_env_for_repo)(&repo).map_err(GtuuError::Vault)?;
                        let docker_socket_enabled = (config.docker_socket_enabled_for_repo)(&repo);
                        #[cfg(target_os = "linux")]
                        let dock_lifecycle_guard = Some(
                            crate::api_service::acquire_gitdock_lifecycle_guard(config.state_dir)
                                .map_err(GtuuError::DockBinding)?,
                        );
                        #[cfg(not(target_os = "linux"))]
                        let dock_lifecycle_guard: Option<()> = None;
                        if runner_is_dock_bound(config, &repo, &name)? {
                            continue;
                        }
                        if docker::container_id(&name)?.as_deref() != Some(container_id.as_str()) {
                            return Err(docker::DockerError::Command(format!(
                                "pending GTUU recovery for {repo}/{name} changed Docker identity before retirement"
                            )).into());
                        }
                        if let Some(runner) = runner {
                            client.delete_runner(&repo, runner.id)?;
                        }
                        docker::remove_container(&container_id)?;
                        // The old identity is retired. Do not serialize unrelated
                        // GitDockRun CONNECT requests behind replacement registration.
                        drop(dock_lifecycle_guard);
                        if create_single_use_runner(
                            client,
                            config,
                            SingleUseRunnerSpec {
                                repo: &repo,
                                name: &name,
                                image: new_image_id,
                                registration_token: &registration_token,
                                secret_env: &secret_env,
                                docker_socket_enabled,
                            },
                        )? {
                            remove_pending_conversion(&marker)?;
                            recovered = recovered.saturating_add(1);
                        }
                    }
                } else if update_one(
                    client,
                    config,
                    &repo,
                    &name,
                    &container_id,
                    new_image_id,
                    false,
                )? == UpdateOutcome::Updated
                {
                    recovered = recovered.saturating_add(1);
                }
            }
            None => {
                // Reconciliation may already have restored this repository's
                // capacity under a fresh runner name while the durable intent
                // still refers to the removed name. Do not recreate the old
                // name on top of that capacity: with max_runners=1 this would
                // produce two runners. Defer recovery until the other managed
                // container is gone; the intent remains durable and continues
                // to reserve the conversion slot. Unknown Docker states count
                // as occupied (fail closed).
                let inventory = docker::managed_containers(&repo)?;
                let runners = client.list_runners(&repo)?;
                let docker_occupied = other_live_runner_count(
                    &name,
                    inventory
                        .iter()
                        .map(|container| (container.name.as_str(), container.status.as_str())),
                );
                // VM-backed and remote-Docker runners do not appear in the
                // local daemon inventory. Count their live GitHub registrations
                // when they carry GitRun's managed runner labels, avoiding
                // double-counting registrations already represented by Docker.
                let nonlocal_occupied = nonlocal_managed_runner_count(
                    &name,
                    runners.iter().map(|runner| {
                        (
                            runner.name.as_str(),
                            runner.is_online() || runner.busy,
                            inventory
                                .iter()
                                .any(|container| container.name == runner.name),
                            runner
                                .labels
                                .iter()
                                .any(|label| label.name == "gitrun" || label.name == "gitrun-ci"),
                        )
                    }),
                );
                let other_occupied = docker_occupied.saturating_add(nonlocal_occupied);
                if other_occupied >= config.max_runners {
                    continue;
                }

                // Docker may have removed the old container successfully while
                // quota cleanup failed. Retry registered storage cleanup before
                // provisioning a replacement; never reuse an unverified home.
                crate::runner_home_storage::cleanup_registered(
                    Path::new("/var/lib/gitrun/runner-homes"),
                    &name,
                )
                .map_err(|error| GtuuError::Docker(crate::docker::DockerError::Command(error)))?;
                let registration_token = client.registration_token(&repo)?;
                let secret_env = (config.secret_env_for_repo)(&repo).map_err(GtuuError::Vault)?;
                let docker_socket_enabled = (config.docker_socket_enabled_for_repo)(&repo);
                if let Some(runner) = runners.iter().find(|runner| runner.name == name) {
                    if runner.busy {
                        continue;
                    }
                    client.delete_runner(&repo, runner.id)?;
                }
                if create_single_use_runner(
                    client,
                    config,
                    SingleUseRunnerSpec {
                        repo: &repo,
                        name: &name,
                        image: new_image_id,
                        registration_token: &registration_token,
                        secret_env: &secret_env,
                        docker_socket_enabled,
                    },
                )? {
                    remove_pending_conversion(&marker)?;
                    recovered = recovered.saturating_add(1);
                }
            }
        }
    }
    Ok(recovered)
}

/// Updates every permanent container for the configured repositories whose
/// image differs from the freshly pulled one. Returns the number actually
/// updated (mirrors the Python `update_permanent_containers` return value).
#[cfg(not(any(kani, verus)))]
pub fn update_permanent_containers(client: &GitHubClient, config: &GtuuConfig) -> Result<u32> {
    update_permanent_containers_with_options(client, config, None, false, false)
}

/// Reconcile selected permanent runners. A forced rebuild validates a fresh
/// local image before promoting its tag; a forced replacement bypasses only
/// the image-ID equality shortcut, never the busy-runner safety gate.
#[cfg(not(any(kani, verus)))]
pub fn update_permanent_containers_with_options(
    client: &GitHubClient,
    config: &GtuuConfig,
    repository_filter: Option<&str>,
    force_rebuild: bool,
    force_replace: bool,
) -> Result<u32> {
    if force_rebuild {
        gitrun_setup::rebuild_local_runner_image(config.image)
            .map_err(|error| GtuuError::RunnerImageRefresh(error.to_string()))?;
    } else {
        gitrun_setup::refresh_local_runner_image_if_stale(config.image)
            .map_err(|error| GtuuError::RunnerImageRefresh(error.to_string()))?;
    }
    docker::ensure_shared_cache_volume(config.shared_cache_volume)?;
    let new_image_id = pull_image(config.image)?;

    // Resume conversions whose old container was already removed by a prior
    // GTUU attempt. The durable marker preserves the repo/name inventory even
    // when GitHub registration or the Docker container is temporarily absent.
    let mut updated =
        recover_pending_conversions(client, config, repository_filter, &new_image_id)?;

    for repo in config
        .repositories
        .iter()
        .filter(|repo| repository_filter.is_none_or(|filter| repo.eq_ignore_ascii_case(filter)))
    {
        for container in docker::managed_containers(repo)? {
            if !container.permanent {
                continue;
            }
            if update_one(
                client,
                config,
                repo,
                &container.name,
                &container.id,
                &new_image_id,
                force_replace,
            )? == UpdateOutcome::Updated
            {
                updated += 1;
            }
        }
    }
    Ok(updated)
}

/// Read-only inventory for the GTUU CLI. It reports the configured image,
/// permanent container state, and whether each container uses the current
/// image without contacting GitHub or mutating Docker resources.
#[cfg(not(any(kani, verus)))]
pub fn check_permanent_containers(
    config: &GtuuConfig,
    repository_filter: Option<&str>,
) -> Result<Vec<String>> {
    let expected_image = docker::image_id(config.image).ok();
    let mut report = vec![format!(
        "configured_image={} image_id={}",
        config.image,
        expected_image.as_deref().unwrap_or("MISSING")
    )];
    let mut found = 0usize;
    for repo in config
        .repositories
        .iter()
        .filter(|repo| repository_filter.is_none_or(|filter| repo.eq_ignore_ascii_case(filter)))
    {
        let containers = docker::managed_containers(repo)?;
        for container in containers.into_iter().filter(|item| item.permanent) {
            found += 1;
            let image_id = docker::container_image_id(&container.name)?
                .unwrap_or_else(|| "MISSING".to_owned());
            let matches_image = expected_image.as_deref() == Some(image_id.as_str());
            report.push(format!(
                "repo={} name={} status={} image_id={} image_match={}",
                repo, container.name, container.status, image_id, matches_image
            ));
        }
    }
    if found == 0 {
        report.push(
            "No permanent GitRun runner containers found for the selected repository scope."
                .to_owned(),
        );
    }
    Ok(report)
}

#[cfg_attr(verus, verus_verify(dual_spec, closed))]
#[cfg_attr(verus, verus_spec(returns byte == b'/'))]
pub(crate) fn registry_image_separator_byte(byte: u8) -> bool {
    byte == b'/'
}

fn is_registry_image_reference(image: &str) -> bool {
    image
        .as_bytes()
        .iter()
        .any(|byte| registry_image_separator_byte(*byte))
}

#[cfg(not(any(kani, verus)))]
fn pull_image(image: &str) -> Result<String> {
    // Bootstrap builds the default `gitrun-runner:latest` image locally.
    // An unqualified reference has no registry/namespace, so blindly running
    // `docker pull` rewrites it to Docker Hub's `library/<name>` and fails
    // even when the locally built runner image is present.
    if !is_registry_image_reference(image) {
        return docker::image_id(image).map_err(|error| {
            GtuuError::Docker(crate::docker::DockerError::Command(format!(
                "local runner image {image:?} is unavailable; rebuild it with GitRun setup or configure a registry-qualified runner image: {error}"
            )))
        });
    }

    docker::pull_image(image)?;
    docker::image_id(image).map_err(Into::into)
}

#[cfg(not(any(kani, verus)))]
fn current_image_id(container_name: &str) -> Result<UpdateCurrentImage> {
    match docker::container_image_id(container_name)? {
        Some(id) => Ok(UpdateCurrentImage::Present(id)),
        None => Ok(UpdateCurrentImage::Missing),
    }
}

#[cfg(not(any(kani, verus)))]
enum UpdateCurrentImage {
    Present(String),
    Missing,
}

#[cfg(not(any(kani, verus)))]
fn update_one(
    client: &GitHubClient,
    config: &GtuuConfig,
    repo: &str,
    name: &str,
    expected_container_id: &str,
    new_image_id: &str,
    force_replace: bool,
) -> Result<UpdateOutcome> {
    let ban_store = crate::gsr_poll::BanStore::load(config.state_dir).map_err(|error| {
        GtuuError::Docker(docker::DockerError::Command(format!(
            "cannot safely update runner {repo}/{name}: GSR ban state is unreadable: {error}"
        )))
    })?;
    if ban_store.is_banned(repo) {
        return Ok(UpdateOutcome::Busy);
    }
    let current_id = docker::container_id(name)?;
    if current_id.as_deref() != Some(expected_container_id) {
        return Err(docker::DockerError::Command(format!(
            "GTUU runner {repo}/{name} changed Docker identity before update; refusing to act on a replacement container"
        ))
        .into());
    }
    let old_image_id = match current_image_id(expected_container_id)? {
        UpdateCurrentImage::Present(id) => id,
        UpdateCurrentImage::Missing => return Ok(UpdateOutcome::Missing),
    };
    // This guard covers both reusable-to-ephemeral conversion and ordinary
    // image replacement. A bound runner is not replaceable even when GitHub
    // reports it idle; registry read failures are propagated fail-closed.
    if runner_is_dock_bound(config, repo, name)? {
        return Ok(UpdateOutcome::Busy);
    }
    let require_single_use = (config.single_use_for_mounts_for_repo)(repo);
    let ephemeral_mismatch =
        require_single_use && !docker::container_is_ephemeral(expected_container_id)?;

    if ephemeral_mismatch {
        // Never overlap an old reusable runner with its one-use replacement:
        // both registrations would be eligible for the same queued jobs until
        // the old one was removed. Drain first, then recreate fail-closed.
        let runners = client.list_runners(repo)?;
        let runner = runners.iter().find(|runner| runner.name == name);
        if runner.is_some_and(|runner| runner.busy)
            || (runner.is_none()
                && client
                    .find_active_workflow_job_for_runner(repo, name)?
                    .is_some())
        {
            // A missing runner registration is not proof that its container
            // is idle: an in-progress workflow may outlive that registration.
            return Ok(UpdateOutcome::Busy);
        }
        // Complete every fallible credential/policy lookup before removing
        // the only inventory entry GTUU can use to retry this conversion.
        // A temporary GitHub outage or Vault error must leave the reusable
        // runner intact for the next reconciliation.
        let registration_token = client.registration_token(repo)?;
        let secret_env = (config.secret_env_for_repo)(repo).map_err(GtuuError::Vault)?;
        let docker_socket_enabled = (config.docker_socket_enabled_for_repo)(repo);

        // Serialize the retirement decision with GitDockRun binding publication.
        // Recheck both the binding and immutable container identity after taking
        // the guard; a binding committed while credentials were being resolved
        // must prevent deregistration and removal.
        #[cfg(target_os = "linux")]
        let _dock_lifecycle_guard =
            crate::api_service::acquire_gitdock_lifecycle_guard(config.state_dir)
                .map_err(GtuuError::DockBinding)?;
        if runner_is_dock_bound(config, repo, name)? {
            return Ok(UpdateOutcome::Busy);
        }
        if docker::container_id(name)?.as_deref() != Some(expected_container_id) {
            return Err(docker::DockerError::Command(format!(
                "GTUU runner {repo}/{name} changed Docker identity before retirement"
            ))
            .into());
        }

        // Persist intent before removing the only Docker/GitHub inventory
        // entry for this runner. Token/Vault outages and later creation failures
        // can then be retried by a subsequent GTUU invocation.
        let marker = persist_pending_conversion(config.state_dir, repo, name)?;

        if let Some(runner) = runner {
            client.delete_runner(repo, runner.id)?;
        }
        docker::remove_container(expected_container_id)?;
        // The binding decision and old-container retirement are now complete.
        // Do not hold the lifecycle lock while Docker creates the replacement
        // or while GitHub registration becomes visible.
        #[cfg(target_os = "linux")]
        drop(_dock_lifecycle_guard);

        if !create_single_use_runner(
            client,
            config,
            SingleUseRunnerSpec {
                repo,
                name,
                image: new_image_id,
                registration_token: &registration_token,
                secret_env: &secret_env,
                docker_socket_enabled,
            },
        )? {
            return Ok(UpdateOutcome::Offline);
        }
        remove_pending_conversion(&marker)?;
        return Ok(UpdateOutcome::Updated);
    }

    if old_image_id == new_image_id && !force_replace {
        return Ok(UpdateOutcome::Current);
    }

    let runners = client.list_runners(repo)?;
    let runner = runners.iter().find(|r| r.name == name);
    if let Some(runner) = runner {
        if runner.busy {
            return Ok(UpdateOutcome::Busy);
        }
    }

    // Register and start the replacement before touching the old runner.
    // This preserves the existing runner while the new container is being
    // pulled up and authenticated with GitHub.
    let registration_token = client.registration_token(repo)?;
    let replacement_name = format!("{}-gtuu-{}", sanitize(name, '-'), replacement_suffix());
    let secret_env = (config.secret_env_for_repo)(repo).map_err(GtuuError::Vault)?;
    let docker_socket_enabled = (config.docker_socket_enabled_for_repo)(repo);

    docker::create_runner(&crate::docker::RunnerSpec {
        name: &replacement_name,
        repo,
        permanent: true,
        registration_token: &registration_token,
        image: config.image,
        labels: config.runner_labels,
        no_default_labels: false,
        ephemeral: config.ephemeral || require_single_use,
        disable_update: config.disable_update,
        cpus: config.cpus,
        memory: config.memory,
        pids_limit: config.pids_limit,
        shared_cache_volume: config.shared_cache_volume,
        cache_scope: config.cache_scope,
        network: config.network,
        seccomp_profile: config.seccomp_profile,
        apparmor_profile: config.apparmor_profile,
        docker_socket_gid: config.docker_socket_gid,
        runner_home_size: config.runner_home_size,
        home_backend: config.runner_home_backend,
        rootfs_read_only: config.runner_rootfs_read_only,
        secret_env: &secret_env,
        gsr_policy_env: config.gsr_policy_env,
        is_windows: false,
        workflow_job_name: None,
        workflow_run_id: None,
        workflow_job_id: None,
        workload_routing_id: None,
        prewarm_workload_id: None,
        prewarm_target_epoch: None,
        prewarm_hold_until_epoch: None,
        dock_target: false,
        docker_socket_enabled,
        docker_socket_hardening: config.docker_socket_hardening,
        windows_hyperv_isolation: config.runner_windows_hyperv_isolation,
    })?;

    if !wait_for_online(client, repo, &replacement_name, config.online_wait_timeout)? {
        // Leave the differently-named replacement running for diagnosis and
        // keep the old runner untouched.
        return Ok(UpdateOutcome::Offline);
    }

    #[cfg(target_os = "linux")]
    let _dock_lifecycle_guard =
        crate::api_service::acquire_gitdock_lifecycle_guard(config.state_dir)
            .map_err(GtuuError::DockBinding)?;
    if runner_is_dock_bound(config, repo, name)? {
        return Ok(UpdateOutcome::Busy);
    }
    if docker::container_id(name)?.as_deref() != Some(expected_container_id) {
        return Err(docker::DockerError::Command(format!(
            "GTUU runner {repo}/{name} changed Docker identity before retirement"
        ))
        .into());
    }
    if let Some(runner) = runner {
        client.delete_runner(repo, runner.id)?;
    }

    if let Err(error) = docker::remove_container(expected_container_id) {
        // The replacement has already appeared online and may have accepted a
        // job between the last API poll and this Docker failure. Never remove
        // it as cleanup: preserve the potentially busy, registered runner and
        // surface the incomplete swap. The old container may now be
        // unregistered, but deleting the healthy replacement could interrupt
        // an active workflow and would turn a recoverable partial swap into
        // job loss.
        return Err(error.into());
    }

    if let Err(error) = docker::rename_container(&replacement_name, name) {
        // The replacement is online, but couldn't take the canonical name.
        // Preserve the live replacement rather than destroying a healthy
        // runner; surface the rename failure to the operator.
        return Err(error.into());
    }

    Ok(UpdateOutcome::Updated)
}

#[cfg(not(any(kani, verus)))]
fn replacement_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos:x}-{:x}", std::process::id())
}

#[cfg(not(any(kani, verus)))]
fn wait_for_online(
    client: &GitHubClient,
    repo: &str,
    runner_name: &str,
    timeout: Duration,
) -> Result<bool> {
    let deadline = Instant::now()
        .checked_add(timeout)
        .unwrap_or_else(Instant::now);

    loop {
        if Instant::now() >= deadline {
            return Ok(false);
        }

        match client.list_runners(repo) {
            Ok(runners) => {
                if runners
                    .iter()
                    .any(|r| r.name == runner_name && r.is_online())
                {
                    return Ok(true);
                }
            }
            Err(crate::github::GitHubError::RateLimited { retry_after }) => {
                let delay = retry_after.unwrap_or(Duration::from_secs(60));
                std::thread::sleep(delay.min(deadline.saturating_duration_since(Instant::now())));
                continue;
            }
            Err(crate::github::GitHubError::Network(_)) => {
                // A transient network failure should not tear down the old
                // runner while the replacement is still booting.
            }
            Err(error) => return Err(error.into()),
        }

        std::thread::sleep(
            Duration::from_secs(3).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_conversion_count_is_scoped_to_repository() {
        let dir =
            std::env::temp_dir().join(format!("gitrun-gtuu-pending-count-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let first = persist_pending_conversion(&dir, "owner/one", "runner-one").unwrap();
        let second = persist_pending_conversion(&dir, "owner/two", "runner-two").unwrap();

        assert_eq!(pending_conversion_count(&dir, "owner/one").unwrap(), 1);
        assert_eq!(pending_conversion_count(&dir, "OWNER/TWO").unwrap(), 1);
        assert_eq!(
            pending_conversion_count_excluding_live(
                &dir,
                "owner/one",
                &std::collections::HashSet::from(["runner-one".to_owned()]),
            )
            .unwrap(),
            0,
            "a replacement already present in live inventory must not reserve a second slot"
        );
        assert_eq!(pending_conversion_count(&dir, "owner/three").unwrap(), 0);

        remove_pending_conversion(&first).unwrap();
        remove_pending_conversion(&second).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_conversion_recovery_defers_when_reconciliation_restored_capacity() {
        // Simulate max_runners=1: the original runner was removed during a
        // failed conversion, then reconciliation restored capacity under a
        // fresh name. Recovery must not recreate the original name alongside
        // that replacement, even if the replacement is currently busy.
        let inventory = [
            ("replacement-runner", "Up 12 seconds"),
            ("stopped-runner", "exited"),
        ];
        assert_eq!(
            other_live_runner_count("original-runner", inventory.iter().copied()),
            1
        );
        assert_eq!(
            other_live_runner_count("replacement-runner", inventory.iter().copied()),
            0
        );
        assert_eq!(
            other_live_runner_count("original-runner", inventory.iter().copied()),
            1
        );
        // A single surviving runner fills max=1 but leaves capacity at max=2.
        assert!(
            other_live_runner_count("original-runner", [("replacement", "Up 12 seconds")]) >= 1
        );
        assert!(other_live_runner_count("original-runner", [("replacement", "Up 12 seconds")]) < 2);
        assert_eq!(
            other_live_runner_count("original-runner", [("stopped-runner", "exited")]),
            0
        );
    }

    #[test]
    fn pending_conversion_counts_live_vm_runners_without_double_counting_local_ones() {
        let runners = [
            ("vm-runner", true, false, true),
            ("remote-docker-runner", true, false, true),
            ("local-runner", true, true, true),
            ("offline-vm-runner", false, false, true),
            ("unmanaged-runner", true, false, false),
            ("original-runner", true, false, true),
        ];
        assert_eq!(
            nonlocal_managed_runner_count("original-runner", runners),
            2,
            "live VM/remote runners count, while local, offline, unmanaged and converting runners do not"
        );
    }

    #[test]
    fn pending_conversion_occupancy_matches_planner_for_non_exited_states() {
        for status in [
            "dead",
            "removing",
            "paused",
            "created",
            "status unavailable",
        ] {
            assert_eq!(
                other_live_runner_count("old-runner", [("other-runner", status)]),
                1,
                "{status} must remain occupied like the planner's Starting state"
            );
        }
        assert_eq!(
            other_live_runner_count("old-runner", [("other-runner", "exited")]),
            0
        );
    }

    #[test]
    fn pending_conversion_recovery_fails_closed_on_unknown_container_status() {
        assert_eq!(
            other_live_runner_count(
                "original-runner",
                [("replacement-runner", "status unavailable")]
            ),
            1
        );
    }

    #[test]
    fn lock_prevents_concurrent_acquire() {
        let dir = std::env::temp_dir().join(format!("gitrun-gtuu-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let first = GtuuLock::acquire(&dir).expect("first lock should succeed");
        // Second acquire should be refused: the first lock is fresh (just
        // created, by this same live process), so it's not stale by either
        // the age or the PID-liveness check.
        let second = GtuuLock::acquire(&dir);
        assert!(matches!(second, Err(GtuuError::AlreadyRunning)));
        drop(first);
        // Lock released on drop, so a new acquire should now succeed.
        let third = GtuuLock::acquire(&dir);
        assert!(third.is_ok(), "lock should be reacquirable after drop");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn acquire_wait_retries_until_active_lock_is_released() {
        let dir = std::env::temp_dir().join(format!("gitrun-gtuu-wait-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let first = GtuuLock::acquire(&dir).expect("first lock should succeed");
        let waiter_dir = dir.clone();
        let waiter =
            std::thread::spawn(move || GtuuLock::acquire_wait(&waiter_dir, Duration::from_secs(2)));

        std::thread::sleep(Duration::from_millis(50));
        drop(first);
        assert!(waiter.join().expect("waiter thread should finish").is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn acquire_wait_times_out_while_lock_remains_active() {
        let dir = std::env::temp_dir().join(format!("gitrun-gtuu-timeout-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let first = GtuuLock::acquire(&dir).expect("first lock should succeed");
        let started = Instant::now();
        let second = GtuuLock::acquire_wait(&dir, Duration::from_millis(20));
        assert!(
            started.elapsed() >= Duration::from_millis(15),
            "lock acquisition should wait for the configured timeout"
        );
        assert!(matches!(second, Err(GtuuError::AlreadyRunning)));
        drop(first);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_lock_from_dead_pid_is_reclaimed() {
        let dir =
            std::env::temp_dir().join(format!("gitrun-gtuu-stale-pid-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let lock_path = dir.join("gtuu.lock");
        fs::create_dir(&lock_path).unwrap();
        // A PID astronomically unlikely to be alive right now.
        fs::write(lock_path.join("pid"), "999999").unwrap();
        #[cfg(not(unix))]
        {
            // Non-Unix cannot check process liveness portably, so give the
            // fallback an old directory timestamp to simulate an abandoned
            // lock rather than assuming the PID is definitely dead.
            let old_time = SystemTime::now() - Duration::from_secs(60 * 60 * 2);
            std::fs::set_times(&lock_path, std::fs::FileTimes::new().set_modified(old_time))
                .unwrap();
        }

        // This must succeed by reclaiming the abandoned lock, not error out
        // with AlreadyRunning forever — this is exactly the "SIGKILL left a
        // lock behind" scenario the fix addresses.
        let reclaimed = GtuuLock::acquire(&dir);
        assert!(
            reclaimed.is_ok(),
            "expected stale lock (dead PID) to be reclaimed"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn old_lock_owned_by_live_pid_is_not_reclaimed() {
        let dir =
            std::env::temp_dir().join(format!("gitrun-gtuu-live-old-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let lock_path = dir.join("gtuu.lock");
        fs::create_dir(&lock_path).unwrap();
        fs::write(lock_path.join("pid"), std::process::id().to_string()).unwrap();

        let old_time = SystemTime::now() - Duration::from_secs(60 * 60 * 2);
        std::fs::set_times(&lock_path, std::fs::FileTimes::new().set_modified(old_time)).unwrap();

        let second = GtuuLock::acquire(&dir);
        assert!(
            matches!(second, Err(GtuuError::AlreadyRunning)),
            "a live PID must keep its lock even when the directory mtime is old"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_lock_without_pid_is_reclaimed_after_old_age() {
        let dir =
            std::env::temp_dir().join(format!("gitrun-gtuu-stale-age-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let lock_path = dir.join("gtuu.lock");
        fs::create_dir(&lock_path).unwrap();
        let old_time = SystemTime::now() - Duration::from_secs(60 * 60 * 2);
        let _ = std::fs::set_times(&lock_path, std::fs::FileTimes::new().set_modified(old_time));

        let reclaimed = GtuuLock::acquire(&dir);
        assert!(
            reclaimed.is_ok(),
            "expected an old lock without a usable PID to be reclaimed"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn invalid_pid_values_are_not_treated_as_live_processes() {
        assert!(!process_is_alive(0));
        assert!(!process_is_alive(u32::MAX));
        assert!(!process_is_alive(i32::MAX as u32 + 1));
    }

    #[test]
    fn local_default_runner_reference_is_not_treated_as_a_registry_image() {
        assert!(!is_registry_image_reference("gitrun-runner:latest"));
        assert!(is_registry_image_reference(
            "ghcr.io/vider06/gitrun-runner:latest"
        ));
        assert!(is_registry_image_reference("vider06/gitrun-runner:latest"));
    }

    #[test]
    fn replacement_suffix_contains_pid_and_timestamp() {
        let suffix = replacement_suffix();
        assert!(suffix.contains(&format!("{:x}", std::process::id())));
        assert!(suffix.len() > 8);
    }
}

#[cfg(kani)]
mod kani_verification {
    use super::{is_registry_image_reference, registry_image_separator_byte};

    #[kani::proof]
    fn registry_separator_is_exact_over_all_bytes() {
        let byte: u8 = kani::any();
        assert_eq!(registry_image_separator_byte(byte), byte == b'/');
    }

    #[kani::proof]
    fn image_pull_decision_distinguishes_local_and_registry_references() {
        assert!(!is_registry_image_reference("gitrun-runner:latest"));
        assert!(!is_registry_image_reference("busybox"));
        assert!(is_registry_image_reference("ghcr.io/Vider06/runner:latest"));
        assert!(is_registry_image_reference("owner/runner:latest"));
    }
}

#[cfg(verus)]
mod verus_verification {
    use super::registry_image_separator_byte;
    use vstd::prelude::*;

    verus! {
        proof fn registry_separator_is_exact_over_all_bytes(byte: u8)
            ensures registry_image_separator_byte(byte) == (byte == b'/'),
        {
        }
    }
}

#[cfg(kani)]
fn main() {}

#[cfg(verus)]
fn main() {}
