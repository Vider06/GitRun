//! Thin wrapper around the `docker` CLI for the pieces the autoscaler needs:
//! listing/inspecting managed containers, creating runner containers, and the
//! shared cache volume. Mirrors `gitrun_manager.py`'s `docker()`/`managed_containers()`/
//! `container_status()`/`create_runner()`/`ensure_shared_cache_volume()`.
//!
//! Every function here does real I/O (spawns `docker`); nothing in this module
//! makes scheduling decisions — that's `reconcile.rs`, which is pure and takes
//! a `DockerRunner`-shaped snapshot as plain data instead of calling this module
//! directly, so it stays testable without Docker installed.

#[cfg(verus)]
use vstd::prelude::{verus_spec, verus_verify};
#[cfg(verus)]
use vstd::string::View;

#[cfg(not(any(kani, verus)))]
use serde::{Deserialize, Serialize};
#[cfg(not(any(kani, verus)))]
use serde_json::Value;
#[cfg(not(any(kani, verus)))]
use std::collections::{HashMap, HashSet};
#[cfg(not(any(kani, verus)))]
use std::io::Read;
#[cfg(not(any(kani, verus)))]
use std::path::{Component, Path, PathBuf};
#[cfg(not(any(kani, verus)))]
use std::process::{Child, Command, Output, Stdio};
#[cfg(not(any(kani, verus)))]
use std::thread;
#[cfg(not(any(kani, verus)))]
use std::time::{Duration, Instant};
#[cfg(not(any(kani, verus)))]
use thiserror::Error;

#[derive(Debug, Error)]
#[cfg(not(any(kani, verus)))]
pub enum DockerError {
    #[error("failed to invoke docker: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("docker command failed: {0}")]
    Command(String),
    #[error("unable to parse docker output: {0}")]
    Decode(#[from] serde_json::Error),
}

#[cfg(not(any(kani, verus)))]
pub type Result<T> = std::result::Result<T, DockerError>;

#[cfg(not(any(kani, verus)))]
const SHARED_CACHE_VOLUME_DEFAULT: &str = "gitrun-runner-shared";
#[cfg(not(any(kani, verus)))]
const DOCKER_COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
#[cfg(not(any(kani, verus)))]
const MAX_DOCKER_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
#[cfg(not(any(kani, verus)))]
const DOCKER_OUTPUT_TRUNCATION_MARKER: &[u8] = b"\n[Docker output truncated at 8 MiB]";
// Runner containers retain bootstrap credentials in their configured environment.
// A restart must always create a fresh container and obtain a fresh registration token.
const RUNNER_RESTART_POLICY: &str = "no";

#[cfg(not(any(kani, verus)))]
fn append_runner_restart_policy(args: &mut Vec<String>) {
    args.extend(["--restart".into(), RUNNER_RESTART_POLICY.into()]);
}

// Docker export archive members are normally root-relative (for example
// `proc/mounts`), but tar implementations and archive producers can also
// emit a leading `./`. Keep both spellings excluded: using only `./proc`
// silently fails to match root-relative members and can merge runtime/runner
// state into the destination container.
// Writable Docker mount destinations must be covered by these archived-path
// exclusions before MELT is allowed to extract a source image into the target.
// Otherwise tar could write through a mount into a host bind or persistent volume.
#[cfg(not(any(kani, verus)))]
const MELT_TAR_EXCLUDE_ROOTS: &[&str] = &[
    "proc",
    "sys",
    "dev",
    "run",
    "var/run",
    "etc/hosts",
    "etc/hostname",
    "etc/resolv.conf",
    "tmp",
    "var/tmp",
    "var/lib/gitrun/shared",
    "home/runner/actions-runner",
];

#[cfg(not(any(kani, verus)))]
const MELT_TAR_EXCLUDE_ARGS: &[&str] = &[
    "--exclude=./proc",
    "--exclude=./proc/*",
    "--exclude=proc",
    "--exclude=proc/*",
    "--exclude=./sys",
    "--exclude=./sys/*",
    "--exclude=sys",
    "--exclude=sys/*",
    "--exclude=./dev",
    "--exclude=./dev/*",
    "--exclude=dev",
    "--exclude=dev/*",
    "--exclude=./run",
    "--exclude=./run/*",
    "--exclude=run",
    "--exclude=run/*",
    "--exclude=./var/run",
    "--exclude=./var/run/*",
    "--exclude=var/run",
    "--exclude=var/run/*",
    "--exclude=./etc/hosts",
    "--exclude=./etc/hostname",
    "--exclude=./etc/resolv.conf",
    "--exclude=etc/hosts",
    "--exclude=etc/hostname",
    "--exclude=etc/resolv.conf",
    "--exclude=./tmp",
    "--exclude=./tmp/*",
    "--exclude=tmp",
    "--exclude=tmp/*",
    "--exclude=./var/tmp",
    "--exclude=./var/tmp/*",
    "--exclude=var/tmp",
    "--exclude=var/tmp/*",
    "--exclude=./var/lib/gitrun/shared",
    "--exclude=./var/lib/gitrun/shared/*",
    "--exclude=var/lib/gitrun/shared",
    "--exclude=var/lib/gitrun/shared/*",
    "--exclude=./home/runner/actions-runner",
    "--exclude=./home/runner/actions-runner/*",
    "--exclude=home/runner/actions-runner",
    "--exclude=home/runner/actions-runner/*",
];
#[cfg(not(any(kani, verus)))]
const GITRUN_API_SOCKET_GID: &str = "10000";

/// Where a Docker command actually runs. `Local` is the existing behavior
/// (talks to the host's own Docker socket via the CLI's default). `Remote`
/// targets a Docker daemon exposed over TCP — the shape Logic Containers
/// needs for a Windows-container host running inside a VirtualBox VM: same
/// `docker run`/`docker ps`/etc. commands, just pointed at a different
/// daemon via `DOCKER_HOST`, rather than a different code path per OS.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg(not(any(kani, verus)))]
pub enum DockerHost {
    #[default]
    Local,
    /// `tcp://host:port`, e.g. `tcp://192.168.56.10:2376`. TLS is assumed
    /// configured on the daemon side (Docker's default posture for any
    /// TCP-exposed daemon that isn't purely for trusted-localhost use) —
    /// this struct doesn't currently carry cert paths; add them here before
    /// pointing at anything outside a trusted, isolated network.
    Remote(String),
    /// Remote Docker daemon using Docker client TLS/mTLS credentials.
    RemoteTls { endpoint: String, cert_dir: String },
}

#[cfg(not(any(kani, verus)))]
fn read_bounded_output(mut reader: impl Read) -> std::io::Result<Vec<u8>> {
    let mut retained = Vec::with_capacity(MAX_DOCKER_OUTPUT_BYTES.min(64 * 1024));
    let mut chunk = [0u8; 16 * 1024];
    let mut truncated = false;
    loop {
        let count = reader.read(&mut chunk)?;
        if count == 0 {
            break;
        }
        let remaining = MAX_DOCKER_OUTPUT_BYTES.saturating_sub(retained.len());
        let keep = remaining.min(count);
        retained.extend_from_slice(&chunk[..keep]);
        truncated |= keep < count;
        // Continue draining after the cap so the child cannot deadlock on a
        // full pipe, while retained memory stays bounded.
    }
    if truncated {
        retained.extend_from_slice(DOCKER_OUTPUT_TRUNCATION_MARKER);
    }
    Ok(retained)
}

#[cfg(not(any(kani, verus)))]
fn output_was_truncated(output: &[u8]) -> bool {
    output.ends_with(DOCKER_OUTPUT_TRUNCATION_MARKER)
}

#[cfg(unix)]
#[cfg(not(any(kani, verus)))]
unsafe extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

#[cfg(unix)]
#[cfg(not(any(kani, verus)))]
fn kill_command_group(pid: u32) {
    // run_on places each CLI in its own process group, so kill descendants
    // that inherited stdout/stderr as well as the direct child.
    let _ = unsafe { kill(-(pid as i32), 9) };
}

#[cfg(not(unix))]
#[cfg(not(any(kani, verus)))]
fn kill_command_group(_pid: u32) {}

#[cfg(not(any(kani, verus)))]
fn terminate_child(child: &mut Child) {
    kill_command_group(child.id());
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(not(any(kani, verus)))]
fn run_on(host: &DockerHost, args: &[&str]) -> Result<Output> {
    run_on_with_env(host, args, &[])
}

#[cfg(not(any(kani, verus)))]
fn apply_docker_host_environment(command: &mut Command, host: &DockerHost) {
    // A Docker context inherited from the scheduler environment must never
    // override the host selected explicitly by GitRun.
    command.env_remove("DOCKER_CONTEXT");

    match host {
        DockerHost::Local => {
            // Local means the host Docker socket, not whichever context the
            // service environment happened to inherit.
            command
                .env_remove("DOCKER_TLS")
                .env_remove("DOCKER_TLS_VERIFY")
                .env_remove("DOCKER_CERT_PATH")
                .env("DOCKER_HOST", "unix:///var/run/docker.sock");
        }
        DockerHost::Remote(addr) => {
            // A plain remote endpoint must not inherit TLS settings from the
            // scheduler's environment. TLS is enabled only by RemoteTls,
            // whose endpoint and certificate directory are explicit.
            command
                .env_remove("DOCKER_TLS")
                .env_remove("DOCKER_TLS_VERIFY")
                .env_remove("DOCKER_CERT_PATH")
                .env("DOCKER_HOST", addr);
        }
        DockerHost::RemoteTls { endpoint, cert_dir } => {
            command
                .env("DOCKER_HOST", endpoint)
                .env("DOCKER_TLS", "1")
                .env("DOCKER_TLS_VERIFY", "1")
                .env("DOCKER_CERT_PATH", cert_dir);
        }
    }
}

#[cfg(not(any(kani, verus)))]
fn run_on_with_env(
    host: &DockerHost,
    args: &[&str],
    env_overrides: &[(String, String)],
) -> Result<Output> {
    let mut command = Command::new("/usr/bin/docker");

    // Secret values travel in the Docker CLI process environment, not its
    // argv. Linux exposes argv through /proc/<pid>/cmdline to local observers
    // authorized to inspect the process; "-e NAME" forwards by name only.
    for (name, value) in env_overrides {
        command.env(name, value);
    }

    // Apply trusted endpoint and TLS configuration last. GitVault values must
    // never be able to redirect or reconfigure the privileged Docker client.
    apply_docker_host_environment(&mut command, host);

    let command_name = args.first().copied().unwrap_or("command");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args(args)
        .spawn()?;
    let Some(stdout) = child.stdout.take() else {
        terminate_child(&mut child);
        return Err(DockerError::Command(format!(
            "docker {command_name} did not provide stdout"
        )));
    };
    let Some(stderr) = child.stderr.take() else {
        terminate_child(&mut child);
        return Err(DockerError::Command(format!(
            "docker {command_name} did not provide stderr"
        )));
    };

    // Drain both pipes concurrently with bounded retained output. A child
    // process must never be able to exhaust scheduler memory by flooding logs.
    let stdout_thread = thread::spawn(move || read_bounded_output(stdout));
    let stderr_thread = thread::spawn(move || read_bounded_output(stderr));

    let deadline = Instant::now() + DOCKER_COMMAND_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // A CLI that exits while leaving a descendant holding a pipe
                // open would otherwise make the reader joins hang forever.
                kill_command_group(child.id());
                let stdout = stdout_thread
                    .join()
                    .map_err(|_| DockerError::Command("docker stdout reader panicked".into()))??;
                let stderr = stderr_thread
                    .join()
                    .map_err(|_| DockerError::Command("docker stderr reader panicked".into()))??;
                if output_was_truncated(&stdout) || output_was_truncated(&stderr) {
                    return Err(DockerError::Command(format!(
                        "docker {command_name} output exceeded the 8 MiB safety limit"
                    )));
                }
                return Ok(Output {
                    status,
                    stdout,
                    stderr,
                });
            }
            Ok(None) if Instant::now() >= deadline => {
                terminate_child(&mut child);
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return Err(DockerError::Command(format!(
                    "docker {command_name} timed out after {}s",
                    DOCKER_COMMAND_TIMEOUT.as_secs()
                )));
            }
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(error) => {
                terminate_child(&mut child);
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return Err(DockerError::Spawn(error));
            }
        }
    }
}

#[cfg(not(any(kani, verus)))]
fn run_checked_on(host: &DockerHost, args: &[&str]) -> Result<String> {
    run_checked_on_with_env(host, args, &[])
}

#[cfg(not(any(kani, verus)))]
fn runner_container_is_absent(host: &DockerHost, name: &str) -> Result<bool> {
    let filter = format!("name=^/{name}$");
    let containers = run_checked_on(host, &["ps", "--all", "--quiet", "--filter", &filter])?;
    Ok(containers.lines().all(|line| line.trim().is_empty()))
}

#[cfg(not(any(kani, verus)))]
fn run_checked_on_with_env(
    host: &DockerHost,
    args: &[&str],
    env_overrides: &[(String, String)],
) -> Result<String> {
    let output = run_on_with_env(host, args, env_overrides)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let command_name = args.first().copied().unwrap_or("command");
        return Err(DockerError::Command(if stderr.is_empty() {
            format!("docker {command_name} failed with status {}", output.status)
        } else {
            stderr
        }));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(not(any(kani, verus)))]
fn run_checked(args: &[&str]) -> Result<String> {
    run_checked_on(&DockerHost::Local, args)
}

/// Sanitizes a string for use as part of a Docker container/volume name or
/// label value: keeps alphanumerics, `_`, `.`, `-`, replaces everything else
/// with the given placeholder character.
#[cfg(not(any(kani, verus)))]
pub fn sanitize(value: &str, replacement: char) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                replacement
            }
        })
        .collect()
}

/// Collision-resistant, URL-safe repository prefix for runner container names.
/// The short readable prefix is cosmetic; the full unpadded Base64URL encoding
/// makes distinct repository identifiers map to distinct prefixes.
#[cfg_attr(verus, verus_verify(dual_spec, closed))]
#[cfg_attr(
    verus,
    verus_spec(returns matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
)]
pub(crate) fn valid_workload_routing_byte(byte: u8) -> bool {
    matches!(byte, b'0'..=b'9' | b'a'..=b'f')
}

// The executable function keeps ordinary Rust slice indexing. Its return
// contract points to a separate Seq-based spec function; avoiding dual_spec
// here prevents Verus from reinterpreting exec indexing as ghost indexing.
#[allow(clippy::get_first, clippy::unnecessary_map_or)]
#[cfg_attr(
    verus,
    verus_spec(returns
        verus_verification::valid_workload_routing_id_bytes_spec(bytes@)
    )
)]
fn valid_workload_routing_id_bytes(bytes: &[u8]) -> bool {
    bytes.len() == 19
        && bytes[0] == b'w'
        && bytes[1] == b'k'
        && bytes[2] == b'-'
        && valid_workload_routing_byte(bytes[3])
        && valid_workload_routing_byte(bytes[4])
        && valid_workload_routing_byte(bytes[5])
        && valid_workload_routing_byte(bytes[6])
        && valid_workload_routing_byte(bytes[7])
        && valid_workload_routing_byte(bytes[8])
        && valid_workload_routing_byte(bytes[9])
        && valid_workload_routing_byte(bytes[10])
        && valid_workload_routing_byte(bytes[11])
        && valid_workload_routing_byte(bytes[12])
        && valid_workload_routing_byte(bytes[13])
        && valid_workload_routing_byte(bytes[14])
        && valid_workload_routing_byte(bytes[15])
        && valid_workload_routing_byte(bytes[16])
        && valid_workload_routing_byte(bytes[17])
        && valid_workload_routing_byte(bytes[18])
}

#[cfg(not(verus))]
fn valid_workload_routing_id(code: &str) -> bool {
    valid_workload_routing_id_bytes(code.as_bytes())
}

#[cfg(not(verus))]
fn valid_prewarm_workload_id(code: &str) -> bool {
    valid_workload_routing_id(code)
}

#[cfg(not(any(kani, verus)))]
fn validate_workload_routing_contract(
    labels: &str,
    workload_routing_id: Option<&str>,
    prewarm_workload_id: Option<&str>,
    no_default_labels: bool,
    permanent: bool,
    dock_target: bool,
    is_windows: bool,
) -> std::result::Result<(), String> {
    match (workload_routing_id, prewarm_workload_id) {
        (None, None) => {}
        (Some(workload_id), None) if valid_workload_routing_id(workload_id) => {}
        (Some(workload_id), Some(prewarm_id))
            if valid_workload_routing_id(workload_id) && workload_id == prewarm_id => {}
        _ => {
            return Err(
                "workload routing identity and prewarm metadata must agree and use a canonical family ID"
                    .into(),
            );
        }
    }

    match workload_routing_id {
        None if no_default_labels => {
            Err("default labels may be removed only for a validated workload family".into())
        }
        None => Ok(()),
        Some(workload_id) => {
            if !no_default_labels {
                return Err(
                    "workload-family runners must disable default labels to avoid unrelated jobs claiming them"
                        .into(),
                );
            }
            if permanent || dock_target {
                return Err(
                    "exclusive workload-family routing is only valid for ordinary dynamic runners"
                        .into(),
                );
            }
            if is_windows {
                return Err(
                    "exclusive workload-family routing requires the managed Linux runner bootstrap"
                        .into(),
                );
            }
            let route_labels: Vec<String> = labels
                .split(',')
                .map(str::trim)
                .filter(|label| !label.is_empty())
                .map(str::to_owned)
                .collect();
            if gitrun_smart_scheduler::workload_id_from_routing_labels(&route_labels).as_deref()
                != Some(workload_id)
            {
                return Err(
                    "exclusive runner must expose exactly its matching gitrun-job workload label"
                        .into(),
                );
            }
            let family_label = format!("gitrun-job-{workload_id}");
            let family_count = route_labels
                .iter()
                .filter(|label| label.eq_ignore_ascii_case(&family_label))
                .count();
            let has_route = gitrun_smart_scheduler::has_dispatch_routing_marker(&route_labels);
            let route_count = route_labels
                .iter()
                .filter(|label| label.to_ascii_lowercase().starts_with("gitrun-route-"))
                .count();
            let valid_route = gitrun_smart_scheduler::dispatch_route_id_from_labels(&route_labels);
            if family_count != 1
                || route_labels.len() != if has_route { 2 } else { 1 }
                || route_count != if has_route { 1 } else { 0 }
                || (has_route && valid_route.is_none())
            {
                return Err(
                    "exclusive runner labels must contain one workload-family label and at most one canonical per-occurrence route label".into(),
                );
            }
            Ok(())
        }
    }
}

#[cfg(not(any(kani, verus)))]
pub fn runner_name_prefix(repo: &str) -> String {
    // GitHub Actions runner names have a 64-character limit. Keep the prefix
    // short enough for the unique per-container suffix (up to 36 characters),
    // while retaining a stable repository-specific identity.
    let mut hash = 0xcbf29ce484222325u64;
    for byte in repo.trim().to_ascii_lowercase().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("gitrun-{hash:016x}-")
}

/// Current usage snapshot for a managed runner container. CPU is expressed in
/// cores consumed (100% is one core), memory in bytes.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg(not(any(kani, verus)))]
pub struct ContainerResourceUsage {
    pub cpu_cores: f64,
    pub memory_bytes: u64,
}

#[cfg(not(any(kani, verus)))]
fn parse_docker_percent(raw: &str) -> Option<f64> {
    let value = raw.trim().strip_suffix('%')?.trim().parse::<f64>().ok()?;
    let cores = value / 100.0;
    (cores.is_finite() && (0.0..=256.0).contains(&cores)).then_some(cores)
}

#[cfg(not(any(kani, verus)))]
pub fn parse_docker_bytes(raw: &str) -> Option<u64> {
    let raw = raw.trim();
    let split = raw.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let number = raw[..split].trim().parse::<f64>().ok()?;
    let unit = raw[split..].trim().to_ascii_lowercase();
    if !number.is_finite() || number < 0.0 {
        return None;
    }
    let multiplier = match unit.as_str() {
        "b" => 1.0,
        "k" | "kb" | "kib" => 1024.0,
        "m" | "mb" | "mib" => 1024.0_f64.powi(2),
        "g" | "gb" | "gib" => 1024.0_f64.powi(3),
        "t" | "tb" | "tib" => 1024.0_f64.powi(4),
        _ => return None,
    };
    let bytes = number * multiplier;
    (bytes.is_finite() && bytes >= 0.0 && bytes <= u64::MAX as f64).then_some(bytes.ceil() as u64)
}

#[cfg(not(any(kani, verus)))]
fn cgroup_v2_relative_path(raw: &str) -> Result<PathBuf> {
    let relative = raw.trim().trim_start_matches('/');
    if relative.is_empty() {
        return Err(DockerError::Command(
            "container cgroup path does not identify a container-specific group".into(),
        ));
    }
    let path = Path::new(relative);
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(DockerError::Command(
            "container cgroup path contains unsafe components".into(),
        ));
    }
    Ok(path.to_path_buf())
}

/// Verify that a PID's cgroup still identifies the immutable Docker container
/// whose resource limits were inspected, before attributing memory to it.
#[cfg(not(any(kani, verus)))]
fn ensure_cgroup_matches_container_id(
    cgroup_path: &str,
    expected_container_id: &str,
) -> Result<()> {
    if !is_full_container_id(expected_container_id) {
        return Err(DockerError::Command(
            "resource sampling requires an immutable full Docker container ID".into(),
        ));
    }
    let actual_container_id = container_id_from_cgroup(cgroup_path).ok_or_else(|| {
        DockerError::Command(
            "host PID cgroup does not identify a Docker container; refusing to attribute memory usage"
                .into(),
        )
    })?;
    if !actual_container_id.eq_ignore_ascii_case(expected_container_id) {
        return Err(DockerError::Command(
            "host PID cgroup identity changed during resource sampling; refusing to attribute memory usage to a different container"
                .into(),
        ));
    }
    Ok(())
}

/// Read total memory charged to the cgroup for the exact immutable Docker ID,
/// including page cache. A PID can exit or be reused between Docker inspection
/// and this read, so the cgroup identity must match before memory is attributed.
#[cfg(not(any(kani, verus)))]
fn container_cgroup_memory_usage_bytes_from_pid(
    pid: u32,
    expected_container_id: &str,
) -> Result<u64> {
    const MAX_MEMORY_BYTES: u64 = 1u64 << 60;
    if pid == 0 {
        return Err(DockerError::Command(
            "container has no running host PID for cgroup memory measurement".into(),
        ));
    }

    let cgroup_file = std::fs::read_to_string(format!("/proc/{pid}/cgroup"))?;
    let relative = cgroup_file
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
        .ok_or_else(|| {
            DockerError::Command(
                "accurate resource learning requires a visible cgroup-v2 memory controller".into(),
            )
        })?;
    ensure_cgroup_matches_container_id(relative, expected_container_id)?;
    let root = std::fs::canonicalize("/sys/fs/cgroup")?;
    let relative = cgroup_v2_relative_path(relative)?;
    let cgroup = std::fs::canonicalize(root.join(relative))?;
    if !cgroup.starts_with(&root) {
        return Err(DockerError::Command(
            "container cgroup resolved outside the cgroup mount".into(),
        ));
    }
    let raw = std::fs::read_to_string(cgroup.join("memory.current"))?;
    let memory_bytes = raw.trim().parse::<u64>().map_err(|_| {
        DockerError::Command("container cgroup returned invalid memory.current".into())
    })?;
    if memory_bytes == 0 || memory_bytes > MAX_MEMORY_BYTES {
        return Err(DockerError::Command(
            "container cgroup returned zero or unbounded memory usage".into(),
        ));
    }
    Ok(memory_bytes)
}

/// Batch CPU/PID queries to keep telemetry process-spawning bounded even on hosts
/// with many runner containers. Memory comes from cgroup-v2 memory.current, which
/// includes page cache unlike Docker CLI displayed MemUsage on Linux. If host
/// PID/cgroup visibility is missing, sampling fails instead of guessing.
#[cfg(not(any(kani, verus)))]
pub fn container_resource_usages(
    container_ids: &[String],
) -> Result<HashMap<String, ContainerResourceUsage>> {
    const MAX_CONTAINERS_PER_SAMPLE: usize = 256;
    if container_ids.is_empty() {
        return Ok(HashMap::new());
    }
    if container_ids.len() > MAX_CONTAINERS_PER_SAMPLE {
        return Err(DockerError::Command(
            "too many containers in one bounded resource telemetry query".into(),
        ));
    }

    let mut expected_ids = HashSet::new();
    for id in container_ids {
        if id.len() != 64
            || !id.bytes().all(|byte| byte.is_ascii_hexdigit())
            || !expected_ids.insert(id.clone())
        {
            return Err(DockerError::Command(
                "refusing resource query for malformed or duplicate immutable Docker IDs".into(),
            ));
        }
    }

    let mut inspect_args = vec![
        "inspect".to_owned(),
        "--format".to_owned(),
        "{{.Id}}|{{.State.Pid}}".to_owned(),
    ];
    inspect_args.extend(container_ids.iter().cloned());
    let inspect_refs: Vec<&str> = inspect_args.iter().map(String::as_str).collect();
    let inspect_output = run_checked(&inspect_refs)?;
    let mut pids = HashMap::<String, u32>::new();
    for line in inspect_output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let (id, raw_pid) = line.split_once('|').ok_or_else(|| {
            DockerError::Command("docker inspect returned malformed ID/PID data".into())
        })?;
        let id = id.trim().to_owned();
        if !expected_ids.contains(&id) {
            return Err(DockerError::Command(
                "docker inspect returned an unexpected container identity".into(),
            ));
        }
        let pid = raw_pid.trim().parse::<u32>().map_err(|_| {
            DockerError::Command("docker inspect returned an invalid container PID".into())
        })?;
        if pid == 0 || pids.insert(id, pid).is_some() {
            return Err(DockerError::Command(
                "docker inspect returned a stopped or duplicated container PID".into(),
            ));
        }
    }
    if pids.len() != expected_ids.len() {
        return Err(DockerError::Command(
            "could not verify the host PID for every sampled container".into(),
        ));
    }

    let mut stats_args = vec![
        "stats".to_owned(),
        "--no-stream".to_owned(),
        "--format".to_owned(),
        "{{.ID}}|{{.CPUPerc}}".to_owned(),
    ];
    stats_args.extend(container_ids.iter().cloned());
    let stats_refs: Vec<&str> = stats_args.iter().map(String::as_str).collect();
    let stats_output = run_checked(&stats_refs)?;
    let mut cpu_usage = HashMap::<String, f64>::new();
    for line in stats_output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let (short_id, raw_cpu) = line.split_once('|').ok_or_else(|| {
            DockerError::Command("docker stats returned malformed CPU usage".into())
        })?;
        let short_id = short_id.trim();
        if short_id.len() < 12 || !short_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(DockerError::Command(
                "docker stats returned an invalid container ID".into(),
            ));
        }
        let mut matches = container_ids.iter().filter(|id| id.starts_with(short_id));
        let Some(full_id) = matches.next() else {
            return Err(DockerError::Command(
                "docker stats returned an unknown container ID".into(),
            ));
        };
        if matches.next().is_some() {
            return Err(DockerError::Command(
                "docker stats returned an ambiguous container ID".into(),
            ));
        }
        let usage = parse_docker_percent(raw_cpu).ok_or_else(|| {
            DockerError::Command("docker stats returned an invalid CPU percentage".into())
        })?;
        if cpu_usage.insert(full_id.clone(), usage).is_some() {
            return Err(DockerError::Command(
                "docker stats returned duplicate container usage".into(),
            ));
        }
    }
    if cpu_usage.len() != expected_ids.len() {
        return Err(DockerError::Command(
            "could not measure CPU usage for every sampled container".into(),
        ));
    }

    let mut result = HashMap::with_capacity(container_ids.len());
    for id in container_ids {
        let pid = *pids.get(id).ok_or_else(|| {
            DockerError::Command("verified container PID disappeared from sample".into())
        })?;
        let cpu_cores = *cpu_usage.get(id).ok_or_else(|| {
            DockerError::Command("verified container CPU usage disappeared from sample".into())
        })?;
        let memory_bytes = container_cgroup_memory_usage_bytes_from_pid(pid, id)?;
        result.insert(
            id.clone(),
            ContainerResourceUsage {
                cpu_cores,
                memory_bytes,
            },
        );
    }
    Ok(result)
}

/// Query usage by immutable full Docker ID, never by a mutable name or prefix.
#[cfg(not(any(kani, verus)))]
pub fn container_resource_usage(container_id: &str) -> Result<ContainerResourceUsage> {
    let mut usages = container_resource_usages(&[container_id.to_owned()])?;
    usages.remove(container_id).ok_or_else(|| {
        DockerError::Command(
            "Docker resource sample did not contain the requested container".into(),
        )
    })
}

/// Remaining CPU and RAM headroom already committed to a running runner.
/// Docker's Linux CLI stats subtract page cache from displayed memory, so RAM
/// is measured from the container's cgroup-v2 memory.current counter.
#[derive(Debug, Clone, PartialEq)]
#[cfg(not(any(kani, verus)))]
pub struct ManagedContainerResourceReservation {
    pub name: String,
    pub cpu_headroom_cores: f64,
    pub memory_headroom_bytes: u64,
}

/// Return uncommitted CPU/RAM headroom for running GitRun-managed runners.
/// Missing limits, ambiguous identities, or failed measurements are errors so
/// Adaptive Resource Management defers creation instead of guessing capacity.
#[cfg(not(any(kani, verus)))]
pub fn running_managed_container_resource_reservations(
) -> Result<Vec<ManagedContainerResourceReservation>> {
    const MAX_CONTAINERS: usize = 512;
    const NANO_CPUS_PER_CORE: f64 = 1_000_000_000.0;
    const MAX_MEMORY_BYTES: u64 = 1u64 << 60;

    let listing = run_checked(&[
        "ps",
        "--no-trunc",
        "--filter",
        "label=gitrun.runner=true",
        "--filter",
        "status=running",
        "--format",
        "{{.ID}}|{{.Names}}",
    ])?;
    let mut identities = Vec::<(String, String)>::new();
    let mut expected_names = HashMap::<String, String>::new();
    for line in listing
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let (id, name) = line.split_once('|').ok_or_else(|| {
            DockerError::Command("docker ps returned an invalid managed-runner identity".into())
        })?;
        let id = id.trim().to_owned();
        let name = name.trim().to_owned();
        if id.len() != 64
            || !id.bytes().all(|byte| byte.is_ascii_hexdigit())
            || name.is_empty()
            || name.contains('|')
            || expected_names.insert(id.clone(), name.clone()).is_some()
        {
            return Err(DockerError::Command(
                "docker ps returned an invalid or duplicated managed-runner identity".into(),
            ));
        }
        identities.push((id, name));
        if identities.len() > MAX_CONTAINERS {
            return Err(DockerError::Command(
                "too many running managed containers to verify an adaptive resource budget".into(),
            ));
        }
    }
    if identities.is_empty() {
        return Ok(Vec::new());
    }

    // Inspect by immutable ID, not by mutable names. Zero/unset Docker limits
    // mean unbounded resources and therefore make a safe adaptive budget unknowable.
    let mut inspect_args = vec![
        "inspect".to_owned(),
        "--format".to_owned(),
        "{{.Id}}|{{.Name}}|{{.HostConfig.NanoCpus}}|{{.HostConfig.Memory}}|{{.State.Pid}}"
            .to_owned(),
    ];
    inspect_args.extend(identities.iter().map(|(id, _)| id.clone()));
    let inspect_refs: Vec<&str> = inspect_args.iter().map(String::as_str).collect();
    let inspected = run_checked(&inspect_refs)?;
    let mut limits = HashMap::<String, (f64, u64)>::new();
    let mut pids = HashMap::<String, u32>::new();
    for line in inspected
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let fields: Vec<_> = line.splitn(5, '|').collect();
        if fields.len() != 5 {
            return Err(DockerError::Command(
                "docker inspect returned malformed runner resource limits/PID".into(),
            ));
        }
        let id = fields[0].trim().to_owned();
        let name = fields[1].trim().trim_start_matches('/').to_owned();
        if expected_names.get(&id) != Some(&name) {
            return Err(DockerError::Command(
                "managed runner identity changed while reading resource limits".into(),
            ));
        }
        let nano_cpus = fields[2]
            .trim()
            .parse::<u64>()
            .map_err(|_| DockerError::Command("docker inspect returned invalid NanoCpus".into()))?;
        let memory_bytes = fields[3].trim().parse::<u64>().map_err(|_| {
            DockerError::Command("docker inspect returned invalid Memory limit".into())
        })?;
        let pid = fields[4].trim().parse::<u32>().map_err(|_| {
            DockerError::Command("docker inspect returned invalid container PID".into())
        })?;
        if pid == 0 || pids.insert(id.clone(), pid).is_some() {
            return Err(DockerError::Command(format!(
                "running managed runner {name} has no unique host PID"
            )));
        }
        let cores = nano_cpus as f64 / NANO_CPUS_PER_CORE;
        if nano_cpus == 0
            || !cores.is_finite()
            || cores <= 0.0
            || cores > 256.0
            || memory_bytes == 0
            || memory_bytes > MAX_MEMORY_BYTES
            || limits.insert(id, (cores, memory_bytes)).is_some()
        {
            return Err(DockerError::Command(format!(
                "running managed runner {name} has missing, unbounded or invalid CPU/RAM limits"
            )));
        }
    }
    if limits.len() != identities.len() || pids.len() != identities.len() {
        return Err(DockerError::Command(
            "could not verify resource limits/PIDs for every running GitRun runner".into(),
        ));
    }

    let mut stats_args = vec![
        "stats".to_owned(),
        "--no-stream".to_owned(),
        "--format".to_owned(),
        "{{.ID}}|{{.CPUPerc}}".to_owned(),
    ];
    stats_args.extend(identities.iter().map(|(id, _)| id.clone()));
    let stats_refs: Vec<&str> = stats_args.iter().map(String::as_str).collect();
    let stats_output = run_checked(&stats_refs)?;
    let mut usages = HashMap::<String, f64>::new();
    for line in stats_output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let fields: Vec<_> = line.splitn(2, '|').collect();
        if fields.len() != 2 {
            return Err(DockerError::Command(
                "docker stats returned malformed runner CPU usage".into(),
            ));
        }
        let short_id = fields[0].trim();
        if short_id.len() < 12 || !short_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(DockerError::Command(
                "docker stats returned an invalid container ID".into(),
            ));
        }
        let mut matches = identities.iter().filter(|(id, _)| id.starts_with(short_id));
        let Some((full_id, _)) = matches.next() else {
            return Err(DockerError::Command(
                "docker stats returned an unknown managed-runner ID".into(),
            ));
        };
        if matches.next().is_some() {
            return Err(DockerError::Command(
                "docker stats returned an ambiguous managed-runner ID".into(),
            ));
        }
        let cpu_cores = parse_docker_percent(fields[1]).ok_or_else(|| {
            DockerError::Command("docker stats returned an invalid CPU percentage".into())
        })?;
        if usages.insert(full_id.clone(), cpu_cores).is_some() {
            return Err(DockerError::Command(
                "docker stats returned duplicate managed-runner usage".into(),
            ));
        }
    }
    if usages.len() != identities.len() {
        return Err(DockerError::Command(
            "could not measure every running GitRun runner before adaptive allocation".into(),
        ));
    }

    let mut reservations = Vec::with_capacity(identities.len());
    for (id, name) in identities {
        let (cpu_limit, memory_limit) = *limits.get(&id).ok_or_else(|| {
            DockerError::Command("verified runner limit disappeared from snapshot".into())
        })?;
        let cpu_usage = usages.get(&id).ok_or_else(|| {
            DockerError::Command("verified runner usage disappeared from snapshot".into())
        })?;
        let pid = *pids.get(&id).ok_or_else(|| {
            DockerError::Command("verified runner PID disappeared from snapshot".into())
        })?;
        // MemAvailable already accounts for the RAM currently used by containers.
        // Subtract only the remaining part of each hard limit to avoid counting
        // current container RAM a second time in the shared host budget.
        let memory_in_use = container_cgroup_memory_usage_bytes_from_pid(pid, &id)?;
        reservations.push(ManagedContainerResourceReservation {
            name,
            cpu_headroom_cores: (cpu_limit - cpu_usage).max(0.0),
            memory_headroom_bytes: memory_limit.saturating_sub(memory_in_use),
        });
    }
    Ok(reservations)
}

#[derive(Debug, Clone)]
#[cfg(not(any(kani, verus)))]
pub struct ManagedContainer {
    pub name: String,
    /// Stable scheduler identity of the Docker backend (`local` or `vm:<name>`).
    pub backend_id: String,
    /// Exact Docker daemon used for every lifecycle operation on this runner.
    pub host: DockerHost,
    /// Full immutable Docker identity captured with the inventory snapshot.
    /// Destructive reconciliation actions must use this ID, never re-resolve
    /// a mutable name after the plan has been computed.
    pub id: String,
    pub status: String,
    pub permanent: bool,
    pub dock_target: bool,
    pub workflow_job: Option<String>,
    pub workflow_run_id: Option<u64>,
    pub workflow_job_id: Option<u64>,
    /// Stable workload family for routing both prewarmed and queued-job runners.
    pub workload_routing_id: Option<String>,
    /// Predicted recurring workload attached to a time-bounded warmup, if any.
    pub prewarm_workload_id: Option<String>,
    pub prewarm_target_epoch: Option<u64>,
    pub prewarm_hold_until_epoch: Option<u64>,
}

#[cfg(not(any(kani, verus)))]
fn cache_volume_name(base: &str, scope: &str, repo: &str, runner: &str) -> String {
    match scope {
        "global" => base.to_owned(),
        "repository" => format!("{}-repo-{}", base, cache_path_key(repo)),
        "runner" => format!("{}-runner-{}", base, sanitize(runner, '-')),
        _ => format!("{}-repo-{}", base, cache_path_key(repo)),
    }
}

#[cfg(not(any(kani, verus)))]
pub fn shared_cache_volume(configured: Option<&str>) -> String {
    configured
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(SHARED_CACHE_VOLUME_DEFAULT)
        .to_owned()
}

#[cfg(not(any(kani, verus)))]
pub fn ensure_shared_cache_volume(name: &str) -> Result<()> {
    // Docker treats create of an existing volume on the same driver as a
    // successful reuse, so this single operation avoids an inspect/create
    // time-of-check/time-of-use race between scheduler threads.
    run_checked(&["volume", "create", "--label", "gitrun.shared=true", name])?;
    Ok(())
}

/// Lists the full command line of every process currently running inside
/// `container_name`, via `docker top <name> -eo args`. This is Layer 2's
/// (external, host-side) window into what's executing - see
/// `gitrun_gsr::agent`'s module docs for why a second, independent
/// observation point exists at all (catching a job that bypassed or
/// removed the internal shell-wrapper agent). `-eo args` asks the
/// container's own `ps` for just the full argument list per process (no
/// PID/user/etc columns to parse out), one per output line, which is all
/// `gitrun_scheduler::gsr_poll` needs to re-evaluate against
/// `CommandPolicy`.
///
/// Returns an empty list (not an error) if the container has already
/// exited or been removed between the caller listing it and this call -
/// a normal race in a poll loop, not a failure worth surfacing.
#[cfg(not(any(kani, verus)))]
pub fn container_command_lines_on(host: &DockerHost, container_name: &str) -> Result<Vec<String>> {
    match run_checked_on(host, &["top", container_name, "-eo", "args"]) {
        Ok(output) => Ok(parse_top_output(&output)),
        Err(DockerError::Command(message)) if is_missing_container_error(&message) => {
            Ok(Vec::new())
        }
        Err(error) => Err(error),
    }
}

/// Parsing half of `container_command_lines_on`, split out so it's
/// testable without a real Docker daemon: `docker top ... -eo args`
/// prints a `COMMAND` header line followed by one full command line per
/// process.
#[cfg(not(any(kani, verus)))]
fn parse_top_output(output: &str) -> Vec<String> {
    let mut lines = output.lines();
    let first = lines.next();
    let lines = if first.map(str::trim) == Some("COMMAND") {
        lines
    } else {
        output.lines()
    };

    lines
        .map(str::to_owned)
        .filter(|line| !line.trim().is_empty())
        .collect()
}
/// Lists every GitRun-managed runner container regardless of repo — what
/// `gsr_poll`'s loop needs (it watches all runners at once, not one repo
/// at a time). Same `gitrun.runner=true` label filter as
/// `managed_containers_on`, just without the additional per-repo filter.
#[cfg(not(any(kani, verus)))]
pub fn all_managed_container_names_on(host: &DockerHost) -> Result<Vec<String>> {
    let output = run_checked_on(
        host,
        &[
            "ps",
            "--filter",
            "label=gitrun.runner=true",
            "--format",
            "{{.Names}}",
        ],
    )?;
    Ok(output
        .lines()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Lists containers managed by GitRun for a given repo, with their raw
/// docker `Status` string and whether they carry the "permanent" label.
#[cfg(not(any(kani, verus)))]
pub fn managed_containers(repo: &str) -> Result<Vec<ManagedContainer>> {
    managed_containers_on_backend(&DockerHost::Local, "local", repo)
}

#[cfg(not(any(kani, verus)))]
pub fn managed_containers_on(host: &DockerHost, repo: &str) -> Result<Vec<ManagedContainer>> {
    managed_containers_on_backend(host, "remote", repo)
}

/// Inventory managed runners on one named backend. The backend ID is stable
/// across VM address changes and is retained with the immutable container ID.
#[cfg(not(any(kani, verus)))]
pub fn managed_containers_on_backend(
    host: &DockerHost,
    backend_id: &str,
    repo: &str,
) -> Result<Vec<ManagedContainer>> {
    if backend_id.trim().is_empty() || backend_id.chars().any(char::is_control) {
        return Err(DockerError::Command(
            "invalid managed Docker backend identity".into(),
        ));
    }
    let output = run_checked_on(
        host,
        &[
            "ps",
            "-a",
            "--filter",
            "label=gitrun.runner=true",
            "--filter",
            &format!("label=gitrun.repo={repo}"),
            "--format",
            "{{.Names}}",
        ],
    )?;

    let mut containers = Vec::new();
    for name in output.lines().map(str::trim).filter(|n| !n.is_empty()) {
        let Some(id) = container_id_on(host, name)? else {
            // The container disappeared between "docker ps" and "inspect".
            continue;
        };
        let Some(status) = container_status_string(host, &id)? else {
            // The container disappeared between "docker ps" and "inspect" —
            // a normal reconciliation race. It must not turn into an empty
            // status that downstream code could interpret as a dead container.
            continue;
        };
        let permanent = container_is_permanent_on(host, &id).unwrap_or(true); // fail-safe: assume permanent, matching gitrun_updater_utility.py's upgrade-safety default
                                                                              // These labels affect security-sensitive scheduling and preservation.
                                                                              // Do not turn Docker inspect failures into "label absent": that could
                                                                              // make a GitDockRun target eligible for ordinary cleanup or lose its
                                                                              // job binding. A missing container is represented as None by the
                                                                              // helper; other Docker errors abort the snapshot and trigger a retry.
        let dock_target = container_label_on(host, &id, "gitrun.dock_target")?
            .is_some_and(|value| value.eq_ignore_ascii_case("true"));
        let workflow_job = container_label_on(host, &id, "gitrun.workflow_job")?;
        let workflow_run_id = container_label_on(host, &id, "gitrun.workflow_run")?
            .and_then(|value| value.parse::<u64>().ok());
        let workflow_job_id = match container_label_on(host, &id, "gitrun.workflow_job_id")? {
            None => None,
            Some(value) => Some(value.parse::<u64>().ok().filter(|id| *id > 0).ok_or_else(
                || {
                    DockerError::Command(format!(
                        "managed runner {name} has an invalid authoritative workflow job ID label"
                    ))
                },
            )?),
        };
        if workflow_job_id.is_some() && (workflow_run_id.is_none() || workflow_job.is_none()) {
            return Err(DockerError::Command(format!(
                "managed runner {name} has incomplete authoritative workflow job binding labels"
            )));
        }
        let raw_workload_id = container_label_on(host, &id, "gitrun.workload_id")?;
        let raw_prewarm_code = container_label_on(host, &id, "gitrun.prewarm_workload_code")?;
        let raw_prewarm_target = container_label_on(host, &id, "gitrun.prewarm_target_epoch")?;
        let raw_prewarm_hold = container_label_on(host, &id, "gitrun.prewarm_hold_until_epoch")?;
        let (prewarm_workload_id, prewarm_target_epoch, prewarm_hold_until_epoch) = match (
            raw_prewarm_code.clone(),
            raw_prewarm_target,
            raw_prewarm_hold,
        ) {
            (None, None, None) => (None, None, None),
            (Some(code), Some(target), Some(hold)) => {
                let target = target.parse::<u64>().map_err(|_| {
                    DockerError::Command(format!(
                        "managed runner {name} has an invalid Kitty prewarm target label"
                    ))
                })?;
                let hold = hold.parse::<u64>().map_err(|_| {
                    DockerError::Command(format!(
                        "managed runner {name} has an invalid Kitty prewarm hold label"
                    ))
                })?;
                if !valid_prewarm_workload_id(&code)
                    || target == 0
                    || !target.is_multiple_of(3_600)
                    || hold < target
                {
                    return Err(DockerError::Command(format!(
                        "managed runner {name} has inconsistent Kitty prewarm labels"
                    )));
                }
                (Some(code), Some(target), Some(hold))
            }
            _ => {
                return Err(DockerError::Command(format!(
                    "managed runner {name} has incomplete Kitty prewarm metadata"
                )));
            }
        };
        let workload_routing_id = match (raw_workload_id, raw_prewarm_code.as_deref()) {
            (Some(workload_id), Some(prewarm_id)) if workload_id != prewarm_id => {
                return Err(DockerError::Command(format!(
                    "managed runner {name} has inconsistent workload and prewarm identity labels"
                )));
            }
            (Some(workload_id), _) => {
                if !valid_workload_routing_id(&workload_id) {
                    return Err(DockerError::Command(format!(
                        "managed runner {name} has an invalid workload routing identity label"
                    )));
                }
                Some(workload_id)
            }
            (None, Some(prewarm_id)) => Some(prewarm_id.to_owned()),
            (None, None) => None,
        };
        // Labels/status above are looked up by name. Refuse to publish a
        // mixed snapshot if that name was rebound to a different container
        // while inventory metadata was being read.
        if container_id_on(host, name)?.as_deref() != Some(id.as_str()) {
            return Err(DockerError::Command(format!(
                "managed container {name} changed identity during inventory; retry reconciliation"
            )));
        }
        containers.push(ManagedContainer {
            name: name.to_owned(),
            backend_id: backend_id.to_owned(),
            host: host.clone(),
            id,
            status,
            permanent,
            dock_target,
            workflow_job,
            workflow_run_id,
            workflow_job_id,
            workload_routing_id,
            prewarm_workload_id,
            prewarm_target_epoch,
            prewarm_hold_until_epoch,
        });
    }
    Ok(containers)
}

/// Raw `.State.Status` string (e.g. "running", "exited"). Returns `None`
/// when the container disappears during a normal reconciliation race; real
/// Docker/JSON errors are returned to the caller.
/// Reads the `gitrun.repo` label off a running/existing container — the
/// same label `create_runner_on` sets at creation (see `RunnerSpec.repo`).
/// Used by `gsr_poll` to know which repo to (optionally) ban after a
/// policy violation, without needing to separately track container->repo
/// associations outside of what Docker itself already records.
#[cfg(not(any(kani, verus)))]
pub fn container_repo_label_on(host: &DockerHost, container_name: &str) -> Result<Option<String>> {
    let output = run_on(
        host,
        &[
            "inspect",
            "-f",
            "{{index .Config.Labels \"gitrun.repo\"}}",
            container_name,
        ],
    )?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if is_missing_container_error(&stderr) {
            return Ok(None);
        }
        return Err(DockerError::Command(if stderr.is_empty() {
            format!("docker inspect {container_name} failed")
        } else {
            stderr
        }));
    }
    let label = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    Ok(if label.is_empty() { None } else { Some(label) })
}

#[cfg(not(any(kani, verus)))]
fn container_label_format(label: &str) -> String {
    // format! requires doubled braces to emit Docker's double-brace Go template.
    format!("{{{{index .Config.Labels \"{label}\"}}}}")
}

#[cfg(not(any(kani, verus)))]
pub fn container_image_on(host: &DockerHost, container_id: &str) -> Result<String> {
    // Use the immutable local image ID, not Config.Image's potentially mutable
    // tag, so recovery cannot silently pull a different image under the same tag.
    let image = run_checked_on(host, &["inspect", "-f", "{{.Image}}", container_id])?;
    let image = image.trim();
    if !image.starts_with("sha256:")
        || image.len() != 71
        || !image[7..].bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(DockerError::Command(
            "managed runner has an invalid immutable image ID".into(),
        ));
    }
    Ok(image.to_owned())
}

#[cfg(not(any(kani, verus)))]
pub fn container_label_on(host: &DockerHost, name: &str, label: &str) -> Result<Option<String>> {
    let format = container_label_format(label);
    let output = run_on(host, &["inspect", "-f", &format, name])?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if is_missing_container_error(&stderr) {
            return Ok(None);
        }
        return Err(DockerError::Command(if stderr.is_empty() {
            format!("docker inspect {name} failed")
        } else {
            stderr
        }));
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    Ok((!value.is_empty()).then_some(value))
}

#[cfg(not(any(kani, verus)))]
pub fn container_is_ephemeral(name: &str) -> Result<bool> {
    container_is_ephemeral_on(&DockerHost::Local, name)
}

#[cfg(not(any(kani, verus)))]
pub fn container_is_ephemeral_on(host: &DockerHost, name: &str) -> Result<bool> {
    Ok(container_label_on(host, name, "gitrun.ephemeral")?
        .is_some_and(|value| value.eq_ignore_ascii_case("true")))
}
#[cfg(not(any(kani, verus)))]
fn container_status_string(host: &DockerHost, name: &str) -> Result<Option<String>> {
    let output = run_on(host, &["inspect", "-f", "{{json .State}}", name])?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if is_missing_container_error(&stderr) {
            return Ok(None);
        }
        return Err(DockerError::Command(if stderr.is_empty() {
            format!("docker inspect {name} failed")
        } else {
            stderr
        }));
    }

    let raw = String::from_utf8_lossy(&output.stdout);
    let value: Value = serde_json::from_str(raw.trim())?;
    let status = value.get("Status").and_then(Value::as_str).ok_or_else(|| {
        DockerError::Command(format!(
            "docker inspect {name} returned no container status"
        ))
    })?;
    Ok(Some(status.to_owned()))
}

#[cfg(not(any(kani, verus)))]
fn is_missing_container_error(message: &str) -> bool {
    let normalized = message.to_ascii_lowercase();
    normalized.contains("no such container")
        || normalized.contains("no such object")
        || normalized.contains("is not running")
}
#[cfg(not(any(kani, verus)))]
pub fn container_is_permanent(name: &str) -> Result<bool> {
    container_is_permanent_on(&DockerHost::Local, name)
}

#[cfg(not(any(kani, verus)))]
pub fn container_is_permanent_on(host: &DockerHost, name: &str) -> Result<bool> {
    let output = run_on(
        host,
        &[
            "inspect",
            "-f",
            "{{index .Config.Labels \"gitrun.dynamic\"}}",
            name,
        ],
    )?;
    if !output.status.success() {
        return Ok(true);
    }
    let dynamic = String::from_utf8_lossy(&output.stdout)
        .trim()
        .to_ascii_lowercase();
    Ok(dynamic != "true")
}

/// Produces a collision-free path component from a repository name.
/// Hex-encoding the original bytes is injective, unlike `sanitize`, which
/// intentionally replaces different punctuation with the same character.
#[cfg(not(any(kani, verus)))]
fn cache_path_key(repo: &str) -> String {
    let mut key = String::with_capacity(repo.len() * 2);
    for byte in repo.bytes() {
        use std::fmt::Write;
        write!(&mut key, "{byte:02x}").expect("writing to String cannot fail");
    }
    key
}
/// Deterministic per-container volume name for `RunnerHomeBackend::Volume`,
/// so `remove_container_on` can clean it up without having to remember it
/// separately (the scheduler doesn't persist per-container metadata beyond
/// what Docker labels already carry).
#[cfg(not(any(kani, verus)))]
fn home_volume_name(container_name: &str) -> String {
    format!("{container_name}-home")
}

/// Persistent, root-only lifecycle metadata. Unlike the runner-home volume,
/// workflow code must not be able to forge or remove the dock-only marker.
#[cfg(not(any(kani, verus)))]
fn control_volume_name(container_name: &str) -> String {
    format!("{container_name}-control")
}

#[cfg(not(any(kani, verus)))]
fn control_volume_mount_argument(container_name: &str) -> String {
    format!(
        "type=volume,source={},target=/var/lib/gitrun/control,readonly",
        control_volume_name(container_name)
    )
}

/// Create and secure the dedicated control volume before the runner is started.
/// Docker's default empty-volume mode is not the private mode required by the
/// runner entrypoint, so relying on Docker's implicit volume creation causes
/// the container to fail closed during bootstrap.
#[cfg(target_os = "linux")]
#[cfg(not(any(kani, verus)))]
fn prepare_control_volume(host: &DockerHost, container_name: &str) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let volume = control_volume_name(container_name);
    run_checked_on(
        host,
        &[
            "volume",
            "create",
            "--label",
            "gitrun.managed=true",
            volume.as_str(),
        ],
    )?;
    let raw_mountpoint = run_checked_on(
        host,
        &[
            "volume",
            "inspect",
            "--format",
            "{{.Mountpoint}}",
            volume.as_str(),
        ],
    )?;
    let mountpoint = PathBuf::from(raw_mountpoint.trim());
    if !mountpoint.is_absolute()
        || mountpoint.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::CurDir | Component::Prefix(_)
            )
        })
    {
        return Err(DockerError::Command(
            "Docker returned an unsafe control-volume mountpoint".into(),
        ));
    }

    // The volume path must be within a trusted root-owned directory chain
    // before the scheduler changes permissions on the volume's final entry.
    let mut prefix = PathBuf::from("/");
    for component in mountpoint.components() {
        match component {
            Component::RootDir => continue,
            Component::Normal(part) => prefix.push(part),
            _ => {
                return Err(DockerError::Command(
                    "control-volume mountpoint contains unsupported path components".into(),
                ))
            }
        }
        let metadata = std::fs::symlink_metadata(&prefix)?;
        if metadata.file_type().is_symlink()
            || !metadata.is_dir()
            || metadata.uid() != 0
            || metadata.permissions().mode() & 0o022 != 0
        {
            return Err(DockerError::Command(format!(
                "control-volume path component {} is not a trusted root-owned directory",
                prefix.display()
            )));
        }
    }

    secure_control_volume_directory(&mountpoint, 0)
}

#[cfg(target_os = "linux")]
#[cfg(not(any(kani, verus)))]
fn secure_control_volume_directory(control_dir: &Path, expected_uid: u32) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let directory = std::fs::symlink_metadata(control_dir)?;
    if directory.file_type().is_symlink()
        || !directory.is_dir()
        || directory.uid() != expected_uid
        || directory.permissions().mode() & 0o022 != 0
    {
        return Err(DockerError::Command(
            "control volume must be a real directory owned by the expected identity and not writable by group or others"
                .into(),
        ));
    }

    // The control volume only supports the optional dock-only marker. Refuse
    // unknown entries or malformed markers instead of silently trusting old
    // or tampered volume contents.
    for entry in std::fs::read_dir(control_dir)? {
        let entry = entry?;
        if entry.file_name() != std::ffi::OsStr::new("dock-only") {
            return Err(DockerError::Command(format!(
                "unexpected entry in GitRun control volume: {}",
                entry.file_name().to_string_lossy()
            )));
        }
        let marker = entry.path();
        let metadata = std::fs::symlink_metadata(&marker)?;
        if metadata.file_type().is_symlink()
            || !metadata.is_file()
            || metadata.nlink() != 1
            || metadata.uid() != expected_uid
            || metadata.permissions().mode() & 0o777 != 0o600
        {
            return Err(DockerError::Command(
                "dock-only marker must be a private, single-link regular file owned by the expected identity"
                    .into(),
            ));
        }
        if std::fs::read(&marker)? != b"GitRun dock-only v1\n" {
            return Err(DockerError::Command(
                "dock-only marker contents are invalid".into(),
            ));
        }
    }

    std::fs::set_permissions(control_dir, std::fs::Permissions::from_mode(0o700))?;
    let secured = std::fs::symlink_metadata(control_dir)?;
    if secured.file_type().is_symlink()
        || !secured.is_dir()
        || secured.uid() != expected_uid
        || secured.permissions().mode() & 0o777 != 0o700
    {
        return Err(DockerError::Command(
            "control volume could not be secured to owner-only mode 0700".into(),
        ));
    }
    Ok(())
}

/// Set or clear the dock-only marker from the host side. The control volume is
/// mounted read-only inside the runner container because even a root process
/// created by an explicitly enabled install API must not be able to forge
/// lifecycle state. Only the privileged scheduler writes the volume contents.
#[cfg(target_os = "linux")]
#[cfg(not(any(kani, verus)))]
pub fn set_dock_only_marker(container: &str, enabled: bool) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let resolved_name = run_checked(&["inspect", "--format", "{{.Name}}", container])?;
    let name = resolved_name.trim().trim_start_matches('/');
    if name.is_empty()
        || name.contains('/')
        || name.chars().any(char::is_control)
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    {
        return Err(DockerError::Command(
            "Docker returned an unsafe name for the dock-only control volume".into(),
        ));
    }

    let volume = control_volume_name(name);
    let mount_inventory = run_checked(&[
        "inspect",
        "--format",
        "{{range .Mounts}}{{if eq .Destination \"/var/lib/gitrun/control\"}}{{.Name}}|{{.RW}}{{end}}{{end}}",
        container,
    ])?;
    validate_control_volume_attachment(&volume, &mount_inventory).map_err(DockerError::Command)?;

    let raw_mountpoint =
        run_checked(&["volume", "inspect", "--format", "{{.Mountpoint}}", &volume])?;
    let mountpoint = PathBuf::from(raw_mountpoint.trim());
    if !mountpoint.is_absolute()
        || mountpoint.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::CurDir | Component::Prefix(_)
            )
        })
    {
        return Err(DockerError::Command(
            "Docker returned an unsafe control-volume mountpoint".into(),
        ));
    }

    // Validate the entire host path chain before touching the Docker volume.
    // A malicious symlink or non-root-writable ancestor must not redirect a
    // privileged host write into another location.
    let mut prefix = PathBuf::from("/");
    for component in mountpoint.components() {
        match component {
            Component::RootDir => continue,
            Component::Normal(part) => prefix.push(part),
            _ => {
                return Err(DockerError::Command(
                    "control-volume mountpoint contains unsupported path components".into(),
                ))
            }
        }
        let metadata = std::fs::symlink_metadata(&prefix)?;
        if metadata.file_type().is_symlink()
            || !metadata.is_dir()
            || metadata.uid() != 0
            || metadata.permissions().mode() & 0o022 != 0
        {
            return Err(DockerError::Command(format!(
                "control-volume path component {} is not a trusted root-owned directory",
                prefix.display()
            )));
        }
    }

    set_dock_only_marker_in_volume(&mountpoint, enabled, 0)
}

#[cfg(not(any(kani, verus)))]
fn validate_control_volume_attachment(
    expected_volume: &str,
    mount_inventory: &str,
) -> std::result::Result<(), String> {
    let Some((actual_volume, read_write)) = mount_inventory.trim().split_once('|') else {
        return Err(
            "container is missing the dedicated GitRun dock-only control-volume mount".into(),
        );
    };
    if actual_volume != expected_volume {
        return Err(
            "container control-volume mount does not match its deterministic runner identity"
                .into(),
        );
    }
    if read_write != "false" {
        return Err(
            "container control-volume mount must be read-only so container-root code cannot forge lifecycle state".into(),
        );
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
#[cfg(not(any(kani, verus)))]
pub fn set_dock_only_marker(_container: &str, _enabled: bool) -> Result<()> {
    Err(DockerError::Command(
        "host-managed dock-only markers are supported only for local Linux Docker containers"
            .into(),
    ))
}

#[cfg(unix)]
#[cfg(not(any(kani, verus)))]
fn set_dock_only_marker_in_volume(
    control_dir: &Path,
    enabled: bool,
    expected_uid: u32,
) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

    let directory = std::fs::symlink_metadata(control_dir)?;
    if directory.file_type().is_symlink()
        || !directory.is_dir()
        || directory.uid() != expected_uid
        || directory.permissions().mode() & 0o077 != 0
    {
        return Err(DockerError::Command(
            "dock-only control directory must be a private, real directory owned by the expected identity"
                .into(),
        ));
    }

    let marker = control_dir.join("dock-only");
    let existing = match std::fs::symlink_metadata(&marker) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || metadata.nlink() != 1
                || metadata.uid() != expected_uid
            {
                return Err(DockerError::Command(
                    "existing dock-only marker is not a trusted regular file".into(),
                ));
            }
            Some(metadata)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };

    if !enabled {
        if existing.is_some() {
            std::fs::remove_file(&marker)?;
            std::fs::File::open(control_dir)?.sync_all()?;
        }
        return Ok(());
    }

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| DockerError::Command(error.to_string()))?
        .as_nanos();
    let temporary = control_dir.join(format!(".dock-only.tmp.{}.{}", std::process::id(), nonce));
    let result = (|| -> Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(b"GitRun dock-only v1\n")?;
        file.sync_all()?;
        std::fs::rename(&temporary, &marker)?;
        std::fs::File::open(control_dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[cfg(not(any(kani, verus)))]
pub fn remove_container(name: &str) -> Result<()> {
    remove_container_on(&DockerHost::Local, name)
}
#[cfg(not(any(kani, verus)))]
pub fn pull_image(image: &str) -> Result<()> {
    run_checked(&["pull", image])?;
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn is_immutable_image_id(reference: &str) -> bool {
    reference.strip_prefix("sha256:").unwrap_or(reference).len() == 64
        && reference
            .strip_prefix("sha256:")
            .unwrap_or(reference)
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(not(any(kani, verus)))]
pub fn image_id(image_or_container: &str) -> Result<String> {
    let output = run_checked(&["inspect", "-f", "{{.Id}}", image_or_container])?;
    let id = output.trim();
    if id.is_empty() {
        return Err(DockerError::Command(format!(
            "docker inspect returned an empty image ID for {image_or_container}"
        )));
    }
    Ok(id.to_owned())
}

/// Returns the image ID for an existing container. A container that
/// disappeared during reconciliation is reported as `None`; real Docker
/// failures still propagate.
#[cfg(not(any(kani, verus)))]
pub fn container_image_id(name: &str) -> Result<Option<String>> {
    let output = run_on(&DockerHost::Local, &["inspect", "-f", "{{.Image}}", name])?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if is_missing_container_error(&stderr) {
            return Ok(None);
        }
        return Err(DockerError::Command(if stderr.is_empty() {
            format!("docker inspect {name} failed")
        } else {
            stderr
        }));
    }
    let id = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if id.is_empty() {
        return Err(DockerError::Command(format!(
            "docker inspect returned an empty image ID for container {name}"
        )));
    }
    Ok(Some(id))
}

#[cfg(not(any(kani, verus)))]
pub fn rename_container(from: &str, to: &str) -> Result<()> {
    run_checked(&["rename", from, to])?;
    Ok(())
}

#[cfg(not(any(kani, verus)))]
pub fn remove_container_on(host: &DockerHost, name_or_id: &str) -> Result<()> {
    let resolved_runner_name = match run_on(host, &["inspect", "-f", "{{.Name}}", name_or_id]) {
        Ok(output) if output.status.success() => Some(
            String::from_utf8_lossy(&output.stdout)
                .trim()
                .trim_start_matches('/')
                .to_owned(),
        ),
        _ => Some(name_or_id.trim_start_matches('/').to_owned()),
    };
    // A GTUU replacement can keep a home provisioned under its temporary
    // name after Docker renames the container to the canonical runner name.
    // Resolve the bind source before removing the container so normal removal
    // cleans the storage identity actually mounted by that container.
    let runner_home_storage_name = if matches!(host, DockerHost::Local) {
        match run_on(
            host,
            &[
                "inspect",
                "--format",
                "{{range .Mounts}}{{if and (eq .Type \"bind\") (eq .Destination \"/home/runner/actions-runner\")}}{{println .Source}}{{end}}{{end}}",
                name_or_id,
            ],
        ) {
            Ok(output) if output.status.success() => {
                let source = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                if source.is_empty() {
                    None
                } else {
                    let source_path = Path::new(&source);
                    let expected_root = Path::new("/var/lib/gitrun/runner-homes");
                    if source_path.parent() != Some(expected_root) {
                        return Err(DockerError::Command(format!(
                            "runner home bind source is outside the managed storage root: {source}"
                        )));
                    }
                    source_path.file_name().and_then(|value| value.to_str()).map(str::to_owned)
                }
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                if is_missing_container_error(&stderr) {
                    None
                } else {
                    return Err(DockerError::Command(if stderr.is_empty() {
                        format!("unable to resolve runner-home bind source for {name_or_id}")
                    } else {
                        format!("unable to resolve runner-home bind source for {name_or_id}: {stderr}")
                    }));
                }
            }
            Err(error) => {
                return Err(DockerError::Command(format!(
                    "unable to resolve runner-home bind source for {name_or_id}: {error}"
                )));
            }
        }
    } else {
        None
    };
    // Resolve deterministic home/control volume names before removing the container.
    // Callers may pass an immutable container ID, so deriving volume names
    // from that ID would leak per-runner state.
    let (home_volume, control_volume, home_volume_resolution_error) =
        match run_on(host, &["inspect", "-f", "{{.Name}}", name_or_id]) {
            Ok(output) if output.status.success() => {
                let resolved = String::from_utf8_lossy(&output.stdout)
                    .trim()
                    .trim_start_matches('/')
                    .to_owned();
                if resolved.is_empty() {
                    (
                        None,
                        None,
                        Some(format!(
                            "docker inspect returned an empty name for {name_or_id}"
                        )),
                    )
                } else {
                    // Resolve volume names while the container still exists;
                    // cleanup callers may have supplied an immutable container ID.
                    (
                        Some(home_volume_name(&resolved)),
                        Some(control_volume_name(&resolved)),
                        None,
                    )
                }
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                if is_missing_container_error(&stderr) {
                    // Another cleanup worker may already have removed it.
                    (None, None, None)
                } else {
                    (
                        None,
                        None,
                        Some(if stderr.is_empty() {
                            format!("unable to resolve runner/control volumes for {name_or_id}")
                        } else {
                            format!(
                            "unable to resolve runner/control volumes for {name_or_id}: {stderr}"
                        )
                        }),
                    )
                }
            }
            Err(error) => (
                None,
                None,
                Some(format!(
                    "unable to resolve runner/control volumes for {name_or_id}: {error}"
                )),
            ),
        };

    let output = run_on(host, &["rm", "-f", "-v", name_or_id])?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if !is_missing_container_error(&stderr) {
            return Err(DockerError::Command(if stderr.is_empty() {
                format!("docker rm -f {name_or_id} failed")
            } else {
                stderr
            }));
        }
    }

    if matches!(host, DockerHost::Local) {
        if let Some(name) = resolved_runner_name
            .as_deref()
            .filter(|name| !name.is_empty())
        {
            crate::runner_home_storage::cleanup_registered(
                Path::new("/var/lib/gitrun/runner-homes"),
                runner_home_storage_name.as_deref().unwrap_or(name),
            )
            .map_err(|error| {
                DockerError::Command(format!(
                    "container removed but quota-backed runner-home cleanup failed: {error}"
                ))
            })?;
        }
    }

    // Remove legacy named home volumes left by older runner configurations.
    if let Some(volume) = home_volume {
        let output = run_on(host, &["volume", "rm", "-f", &volume])?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            let normalized = stderr.to_ascii_lowercase();
            // Cleanup is idempotent: a volume already removed by another
            // reconciliation worker is not a failure, but any other error
            // must be surfaced because the volume may retain runner credentials.
            if !(normalized.contains("no such volume") || normalized.contains("volume not found")) {
                return Err(DockerError::Command(if stderr.is_empty() {
                    format!("container removed but runner home volume cleanup failed for {volume}")
                } else {
                    format!("container removed but runner home volume cleanup failed for {volume}: {stderr}")
                }));
            }
        }
    }

    // The dock-only marker lives on its own root-only persistent volume, not
    // in the read-only container rootfs or the runner-owned home volume.
    // Remove it with the container's home volume so marker state can't leak
    // into a later container that reuses the deterministic name.
    if let Some(volume) = control_volume {
        let output = run_on(host, &["volume", "rm", "-f", &volume])?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            let normalized = stderr.to_ascii_lowercase();
            if !(normalized.contains("no such volume") || normalized.contains("volume not found")) {
                return Err(DockerError::Command(if stderr.is_empty() {
                    format!("container removed but control volume cleanup failed for {volume}")
                } else {
                    format!("container removed but control volume cleanup failed for {volume}: {stderr}")
                }));
            }
        }
    }
    if let Some(error) = home_volume_resolution_error {
        return Err(DockerError::Command(format!(
            "container removal completed but runner home volume cleanup could not be verified: {error}"
        )));
    }
    Ok(())
}
/// Parameters needed to create a runner container. Kept as a plain struct
/// (rather than a long argument list) so `reconcile.rs` can describe "create
/// this runner" as data without depending on this module's function signature.
#[cfg(not(any(kani, verus)))]
pub struct RunnerSpec<'a> {
    pub name: &'a str,
    pub repo: &'a str,
    pub permanent: bool,
    pub registration_token: &'a str,
    pub image: &'a str,
    pub labels: &'a str,
    /// Stable workload family that this runner is allowed to accept.
    pub workload_routing_id: Option<&'a str>,
    /// Remove GitHub's default self-hosted/OS labels for exclusive workload
    /// family routing. Only GitRun job-family labels may remain on such runners.
    pub no_default_labels: bool,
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
    /// Size string (e.g. "8g") enforced by the runner-home tmpfs mount.
    pub runner_home_size: &'a str,
    /// Runner-home storage backend. `Tmpfs` is currently the only accepted
    /// backend and is bounded by the container memory limit. XFS and Btrfs
    /// remain disabled until their runtime enforcement is independently
    /// protected against changes from inside the runner container.
    /// Unbounded Docker named volumes are rejected.
    pub home_backend: RunnerHomeBackend,
    /// Whether the Linux container root filesystem is mounted read-only.
    /// Writable state must come through the explicit runner-home/cache/runtime
    /// mounts below. This is the default sandbox posture.
    pub rootfs_read_only: bool,
    /// Decrypted GitVault secrets to inject as environment variables, as
    /// (name, value) pairs. Decryption happens just before this call and the
    /// plaintext lives only long enough to build the `docker run` argument
    /// list — see `main.rs::vault_env_for_repo`. Names are validated to be
    /// safe environment variable identifiers before reaching here.
    pub secret_env: &'a [(String, String)],
    /// Security-policy values passed to the container bootstrap. The
    /// bootstrap snapshots them into a root-owned file before the Actions
    /// runner starts; the GSR agent never trusts the workflow environment.
    pub gsr_policy_env: &'a [(String, String)],
    /// Workflow job name this runner is reserved for, when created from a
    /// queued job that GitDockRun statically marked as a target.
    pub workflow_job_name: Option<&'a str>,
    /// Workflow run ID paired with workflow_job_name.
    pub workflow_run_id: Option<u64>,
    /// GitHub's unique workflow job ID paired with the run ID.
    pub workflow_job_id: Option<u64>,
    /// Metadata for one recurring-workload prewarm. These labels are for
    /// deduplication/retention only; GitHub dispatch still uses runner labels.
    pub prewarm_workload_id: Option<&'a str>,
    pub prewarm_target_epoch: Option<u64>,
    pub prewarm_hold_until_epoch: Option<u64>,
    /// Whether this container is a GitDockRun target that must survive the
    /// normal Dynamic-runner cleanup until the dock binding is released.
    pub dock_target: bool,
    /// Legacy flag retained for configuration compatibility. GitRun does not
    /// support Windows runner workloads; `create_runner_on` rejects true.
    pub is_windows: bool,
    /// Whether this runner is explicitly allowed to expose the host Docker
    /// socket to workflow code. This is a repository policy decision and is
    /// false unless the repository settings explicitly enable the compatibility
    /// opt-out. GSR/GitDockRun do not depend on this flag.
    pub docker_socket_enabled: bool,
    /// GSR's "danger gate" (see `gitrun_core::Config::gsr_docker_socket_hardening`).
    /// When true (the default), extra Docker-level restrictions are applied
    /// to Linux runner containers to reduce what a process that escapes
    /// the job itself (not the container — see `apply_docker_socket_hardening`'s
    /// doc comment for exactly what this does and does not cover) can do
    /// with the mounted `/var/run/docker.sock`. Has no effect on Windows
    /// containers, which don't support these flags. Ignored (treated as
    /// hardening-on behavior regardless) unless `Config::validate` has
    /// already confirmed `gsr_allow_unsafe_runner` was explicitly set when
    /// this is false — this struct trusts its caller to have gone through
    /// that gate rather than re-checking it here.
    pub docker_socket_hardening: bool,
    /// Legacy configuration flag retained for deserialization compatibility.
    /// Windows runner workloads are unsupported by GitRun.
    pub windows_hyperv_isolation: bool,
}

/// Where a runner container's home directory is backed. See
/// `RunnerSpec::home_backend`; only bounded tmpfs is currently accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub enum RunnerHomeBackend {
    Tmpfs,
    Xfs,
    Btrfs,
    Volume,
}

#[cfg(not(any(kani, verus)))]
impl RunnerHomeBackend {
    /// Parses `Config::runner_home_backend`. Falls back to `Tmpfs` for
    /// unknown values; `create_runner_on` rejects unsupported or unconfined
    /// storage backends before creating any runner resources.
    pub fn from_config_str(value: &str) -> Self {
        match value {
            "xfs" => Self::Xfs,
            "btrfs" => Self::Btrfs,
            "volume" => Self::Volume,
            _ => Self::Tmpfs,
        }
    }
}

#[cfg(not(any(kani, verus)))]
fn ensure_runner_home_backend_supported(backend: RunnerHomeBackend) -> Result<()> {
    match backend {
        RunnerHomeBackend::Tmpfs => Ok(()),
        RunnerHomeBackend::Xfs => Err(DockerError::Command(
            "XFS project-quota runner homes are disabled until Docker runtime enforcement blocks project-ID and inheritance changes independently of the image entrypoint; use tmpfs".into(),
        )),
        RunnerHomeBackend::Btrfs => Err(DockerError::Command(
            "Btrfs quota-backed runner homes are temporarily disabled: runner containers need a seccomp rule blocking Btrfs subvolume-create ioctls before qgroup limits can be trusted; use tmpfs".into(),
        )),
        RunnerHomeBackend::Volume => Err(DockerError::Command(
            "disk-backed runner-home volumes are disabled: Docker local volumes do not enforce GITRUN_RUNNER_HOME_SIZE per runner; use bounded tmpfs".into(),
        )),
    }
}

#[cfg(not(any(kani, verus)))]
fn runner_home_tmpfs_mount_argument(size: &str) -> String {
    format!("/home/runner/actions-runner:rw,nosuid,nodev,exec,size={size}")
}

#[cfg(not(any(kani, verus)))]
pub fn create_runner(spec: &RunnerSpec) -> Result<()> {
    create_runner_on(&DockerHost::Local, spec)
}

/// Insert only environment variable names into Docker argv and keep values
/// for the spawned CLI's private environment. This avoids putting runner
/// registration tokens or GitVault plaintext in /proc/<pid>/cmdline.
#[cfg(not(any(kani, verus)))]
fn append_env_passthrough_args(
    args: &mut Vec<String>,
    env_values: &[(String, String)],
    forwarded_env: &mut Vec<(String, String)>,
) {
    let mut image_index = args.len().saturating_sub(1);
    for (name, value) in env_values {
        args.insert(image_index, "-e".into());
        args.insert(image_index + 1, name.clone());
        forwarded_env.push((name.clone(), value.clone()));
        image_index += 2;
    }
}

#[cfg(not(any(kani, verus)))]
fn validate_secret_env(secret_env: &[(String, String)]) -> Result<()> {
    const RESERVED_EXACT: &[&str] = &[
        "HOME",
        "PATH",
        "DOCKER_CONFIG",
        "XDG_CONFIG_HOME",
        "NPM_CONFIG_CACHE",
        "BASH_ENV",
        "ENV",
        "IFS",
        "PYTHONPATH",
        "PYTHONHOME",
        "PYTHONSTARTUP",
        "PYTHONUSERBASE",
        "NODE_OPTIONS",
        "NODE_PATH",
        "RUBYOPT",
        "RUBYLIB",
        "PERL5OPT",
        "PERL5LIB",
        "PHPRC",
        "PHP_INI_SCAN_DIR",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_NOSYSTEM",
        "GIT_SSH",
        "GIT_SSH_COMMAND",
        "SHELLOPTS",
        "BASHOPTS",
        "GLIBC_TUNABLES",
        "GCONV_PATH",
        "LOCPATH",
        "NLSPATH",
        "MALLOC_TRACE",
    ];
    for (name, value) in secret_env {
        let mut chars = name.chars();
        let valid_name = matches!(chars.next(), Some(c) if c.is_ascii_uppercase() || c == '_')
            && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        if !valid_name {
            return Err(DockerError::Command(format!(
                "refusing GitVault secret with invalid environment variable name: {name:?}"
            )));
        }
        if name.starts_with("RUNNER_")
            // Treat GitRun/GitHub/ACTIONS and Git config namespaces as runtime
            // control variables, not user-defined secrets. The Docker CLI
            // injects Vault values before the entrypoint's privilege drop, and
            // later runner startup consumes these namespaces for identity,
            // API routing, hooks, configuration and action runtime credentials.
            || name.starts_with("GITRUN_")
            || name.starts_with("GITHUB_")
            || name.starts_with("ACTIONS_")
            || name.starts_with("GIT_CONFIG_")
            || name.starts_with("GITRUN_GSR_")
            // These names configure the host-side Docker client itself, not
            // the runner workload. Never accept them from repository Vault.
            || name.starts_with("DOCKER_")
            || name.starts_with("BUILDKIT_")
            // GitVault values are passed to Docker before the entrypoint starts.
            // The dynamic loader processes LD_* variables before the root
            // entrypoint can unset them; LD_AUDIT can load a shared object into
            // root-run startup commands before the privilege drop.
            || name.starts_with("LD_")
            || RESERVED_EXACT.contains(&name.as_str())
        {
            return Err(DockerError::Command(format!(
                "refusing GitVault secret that overrides a protected runner variable: {name}"
            )));
        }
        if value.contains('\0') {
            return Err(DockerError::Command(format!(
                "refusing GitVault secret {name}: environment values cannot contain NUL"
            )));
        }
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn validate_runner_network_metadata(
    network: &str,
    metadata: &str,
    require_inter_container_isolation: bool,
) -> std::result::Result<(), String> {
    let mut fields = metadata.trim().split('|');
    let driver = fields.next().unwrap_or("");
    let managed = fields.next().unwrap_or("");
    let icc = fields.next();

    if driver != "bridge" || managed != "true" {
        return Err(format!(
            "refusing runner network {network}: expected a GitRun-managed bridge (driver={driver}, gitrun.managed={managed})"
        ));
    }
    if require_inter_container_isolation && icc != Some("false") {
        return Err(format!(
            "refusing runner network {network}: Linux runner bridges must set com.docker.network.bridge.enable_icc=false; drain connected runners and recreate the network before retrying"
        ));
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn missing_network_error(detail: &str, network: &str) -> bool {
    let detail = detail.to_ascii_lowercase();
    let network = network.to_ascii_lowercase();
    detail.contains(&format!("network {network} not found"))
        || detail.contains(&format!("network {network} does not exist"))
}

#[cfg(not(any(kani, verus)))]
fn missing_network_inspect_error(detail: &str, network: &str) -> bool {
    let detail = detail.to_ascii_lowercase();
    detail.contains("no such network")
        || detail.contains("network not found")
        || missing_network_error(&detail, network)
}

#[cfg(not(any(kani, verus)))]
fn ensure_runner_network(
    host: &DockerHost,
    network: &str,
    require_inter_container_isolation: bool,
) -> Result<()> {
    let inspect_format = if require_inter_container_isolation {
        "{{.Driver}}|{{index .Labels \"gitrun.managed\"}}|{{index .Options \"com.docker.network.bridge.enable_icc\"}}"
    } else {
        "{{.Driver}}|{{index .Labels \"gitrun.managed\"}}"
    };
    let output = run_on(
        host,
        &["network", "inspect", "--format", inspect_format, network],
    )?;
    if output.status.success() {
        let metadata = String::from_utf8_lossy(&output.stdout);
        validate_runner_network_metadata(network, &metadata, require_inter_container_isolation)
            .map_err(DockerError::Command)?;
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr)
        .trim()
        .to_ascii_lowercase();
    // Docker emits version-dependent wording here. In particular, the common
    // daemon response "network <name> not found" is not a match for the generic
    // substring "network not found"; treat the configured network as absent so
    // the secure create path below can bootstrap it.
    if !missing_network_inspect_error(&stderr, network) {
        return Err(DockerError::Command(if stderr.is_empty() {
            format!("docker network inspect {network} failed")
        } else {
            stderr
        }));
    }

    // Linux runner containers share this stable, GitRun-owned bridge so
    // operators can attach one host firewall/proxy policy. Disable bridge ICC:
    // a custom bridge alone still allows every attached runner to reach every
    // other runner's listening ports and Docker DNS names. Existing bridges
    // without ICC=false are rejected above rather than silently trusted.
    let mut create_args = vec!["network", "create", "--driver", "bridge"];
    if require_inter_container_isolation {
        create_args.extend(["--opt", "com.docker.network.bridge.enable_icc=false"]);
    }
    create_args.extend(["--label", "gitrun.managed=true", network]);
    let create_output = run_on(host, &create_args)?;
    if create_output.status.success() {
        return Ok(());
    }

    // Reconciliation can race when several repositories scale at once: another
    // worker may create the named network after our inspect but before our create.
    // Accept that race only after re-inspecting and validating the full security
    // contract; never trust a same-named unmanaged or non-isolated bridge.
    let raced_inspect = run_on(
        host,
        &["network", "inspect", "--format", inspect_format, network],
    )?;
    if raced_inspect.status.success() {
        let metadata = String::from_utf8_lossy(&raced_inspect.stdout);
        validate_runner_network_metadata(network, &metadata, require_inter_container_isolation)
            .map_err(DockerError::Command)?;
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&create_output.stderr)
        .trim()
        .to_owned();
    Err(DockerError::Command(if stderr.is_empty() {
        format!(
            "docker network create {network} failed with status {}",
            create_output.status
        )
    } else {
        stderr
    }))
}

#[cfg(not(any(kani, verus)))]
fn validate_runner_platform(host: &DockerHost, is_windows: bool) -> Result<()> {
    if is_windows {
        return Err(DockerError::Command(
            "Windows runner workloads are unsupported by GitRun".into(),
        ));
    }
    if !matches!(host, DockerHost::Local) {
        return Err(DockerError::Command(
            "runner containers on remote Docker hosts are unsupported until the GitRun API socket is securely forwarded"
                .into(),
        ));
    }
    Ok(())
}

/// Append a custom seccomp profile only when one is explicitly selected.
/// Docker's built-in default profile is already applied when the option is
/// omitted; `seccomp=default` is interpreted as a path named `default`.
#[cfg(not(any(kani, verus)))]
fn append_seccomp_profile_args(args: &mut Vec<String>, profile: &str) {
    let profile = profile.trim();
    if profile.eq_ignore_ascii_case("default") {
        return;
    }
    args.extend(["--security-opt".to_owned(), format!("seccomp={profile}")]);
}

#[cfg(target_os = "linux")]
#[cfg(not(any(kani, verus)))]
fn validate_seeded_runner_home(root: &Path, current: &Path) -> Result<()> {
    let metadata = std::fs::symlink_metadata(current).map_err(|error| {
        DockerError::Command(format!(
            "inspect seeded runner-home entry {}: {error}",
            current.display()
        ))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode();
        if metadata.is_dir() && (mode & 0o700 != 0o700 || mode & 0o022 != 0) {
            return Err(DockerError::Command(format!(
                "seeded runner-home directory is not owner-accessible and private: {}",
                current.display()
            )));
        }
        if metadata.is_file() && (mode & 0o600 != 0o600 || mode & 0o022 != 0) {
            return Err(DockerError::Command(format!(
                "seeded runner-home file is not owner-readable/writable and private: {}",
                current.display()
            )));
        }
    }
    if metadata.file_type().is_symlink() {
        let target = current.canonicalize().map_err(|error| {
            DockerError::Command(format!(
                "resolve seeded runner-home symlink {}: {error}",
                current.display()
            ))
        })?;
        if !target.starts_with(root) {
            return Err(DockerError::Command(
                "runner image contains a symlink escaping its seeded home".into(),
            ));
        }
    } else if metadata.is_dir() {
        for entry in std::fs::read_dir(current).map_err(|error| {
            DockerError::Command(format!(
                "read seeded runner-home directory {}: {error}",
                current.display()
            ))
        })? {
            let entry = entry.map_err(|error| DockerError::Command(error.to_string()))?;
            validate_seeded_runner_home(root, &entry.path())?;
        }
    } else if !metadata.is_file() {
        return Err(DockerError::Command(format!(
            "runner image contains an unsupported filesystem entry in its home: {}",
            current.display()
        )));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[cfg(not(any(kani, verus)))]
fn restore_runner_home_owner_write(destination: &Path) -> Result<()> {
    let output = std::process::Command::new("chmod")
        .args(["-R", "u+rwX"])
        .arg(destination)
        .output()
        .map_err(|error| {
            DockerError::Command(format!(
                "restore runner-home owner write permission: {error}"
            ))
        })?;
    if !output.status.success() {
        return Err(DockerError::Command(format!(
            "restore runner-home owner write permission failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[cfg(not(any(kani, verus)))]
fn seed_quota_runner_home(host: &DockerHost, image_id: &str, destination: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;

    let metadata = std::fs::symlink_metadata(destination).map_err(|error| {
        DockerError::Command(format!("inspect new quota-backed runner home: {error}"))
    })?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != 1000
        || metadata.mode() & 0o077 != 0
    {
        return Err(DockerError::Command(
            "new quota-backed runner home is not a private runner-owned directory".into(),
        ));
    }
    if std::fs::read_dir(destination)
        .map_err(|error| DockerError::Command(error.to_string()))?
        .next()
        .is_some()
    {
        return Err(DockerError::Command(
            "refusing to seed a non-empty quota-backed runner home".into(),
        ));
    }

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seed_container = format!("gitrun-home-seed-{}-{nonce:x}", std::process::id());
    run_checked_on(
        host,
        &[
            "create",
            "--name",
            &seed_container,
            "--entrypoint",
            "/bin/true",
            image_id,
        ],
    )?;

    let destination_text = destination
        .to_str()
        .ok_or_else(|| DockerError::Command("runner-home path is not valid UTF-8".into()))?;
    let source = format!("{seed_container}:/home/runner/actions-runner/.");
    let copy_result = run_checked_on(host, &["cp", "-a", &source, destination_text]);
    let remove_result = run_checked_on(host, &["rm", &seed_container]);
    if let Err(copy_error) = copy_result {
        return match remove_result {
            Ok(_) => Err(copy_error),
            Err(cleanup_error) => Err(DockerError::Command(format!(
                "seed runner home from image failed: {copy_error}; remove temporary seed container failed: {cleanup_error}"
            ))),
        };
    }
    remove_result?;

    // docker cp must not be trusted to preserve the source runner UID/GID
    // across daemon/filesystem combinations. The quota-backed home is a
    // private directory created for UID 1000, so restore that ownership
    // throughout the copied tree without following symlinks.
    let ownership = std::process::Command::new("chown")
        .args(["-R", "--no-dereference", "1000:1000", "--"])
        .arg(destination)
        .status()
        .map_err(|error| DockerError::Command(format!("restore runner-home ownership: {error}")))?;
    if !ownership.success() {
        return Err(DockerError::Command(format!(
            "restore runner-home ownership failed with status {ownership}"
        )));
    }
    // chown may clear owner-write on files copied from a read-only seed image.
    // Restore owner write access before validating or starting the runner.
    restore_runner_home_owner_write(destination)?;

    let canonical_root = destination.canonicalize().map_err(|error| {
        DockerError::Command(format!("canonicalize seeded runner home: {error}"))
    })?;
    validate_seeded_runner_home(&canonical_root, &canonical_root)?;

    for required in ["config.sh", "run.sh", "bin/Runner.Listener"] {
        let entry = canonical_root.join(required);
        let metadata = std::fs::symlink_metadata(&entry).map_err(|error| {
            DockerError::Command(format!(
                "runner image is missing required runner-home entry {required}: {error}"
            ))
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(DockerError::Command(format!(
                "runner image has an invalid required runner-home entry: {required}"
            )));
        }
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
pub fn create_runner_on(host: &DockerHost, spec: &RunnerSpec) -> Result<()> {
    // Do this before network/volume preparation so an unsupported backend
    // cannot leave partially-created Docker resources behind.
    ensure_runner_home_backend_supported(spec.home_backend)?;

    // Runner workloads are Linux-only and require the local host API socket.
    // Reject unsupported platforms/backends before creating networks or volumes.
    validate_runner_platform(host, spec.is_windows)?;

    match (
        spec.prewarm_workload_id,
        spec.prewarm_target_epoch,
        spec.prewarm_hold_until_epoch,
    ) {
        (None, None, None) => {}
        (Some(code), Some(target), Some(hold))
            if valid_prewarm_workload_id(code)
                && target > 0
                && target.is_multiple_of(3_600)
                && hold >= target => {}
        _ => {
            return Err(DockerError::Command(
                "Kitty prewarm runner metadata is incomplete or outside supported bounds".into(),
            ));
        }
    }

    validate_workload_routing_contract(
        spec.labels,
        spec.workload_routing_id,
        spec.prewarm_workload_id,
        spec.no_default_labels,
        spec.permanent,
        spec.dock_target,
        spec.is_windows,
    )
    .map_err(DockerError::Command)?;

    validate_secret_env(spec.secret_env)?;
    ensure_runner_network(host, spec.network, !spec.is_windows)?;

    #[cfg(target_os = "linux")]
    if !spec.is_windows {
        prepare_control_volume(host, spec.name)?;
    }
    #[cfg(not(target_os = "linux"))]
    if !spec.is_windows {
        return Err(DockerError::Command(
            "Linux runner control-volume initialization requires a Linux Docker host".into(),
        ));
    }
    if spec.is_windows && spec.docker_socket_enabled {
        return Err(DockerError::Command(
            "Windows runner cannot enable the Linux Docker socket compatibility option".into(),
        ));
    }

    let cache_key = cache_path_key(spec.repo);
    let cache_volume = cache_volume_name(
        spec.shared_cache_volume,
        spec.cache_scope,
        spec.repo,
        spec.name,
    );
    let labels = if spec.no_default_labels {
        spec.labels.trim().to_owned()
    } else {
        ensure_label(spec.labels, "gitrun-ci")
    };

    let mut runner_home_path: Option<PathBuf> = None;
    let mut runner_image_reference = spec.image.to_owned();
    if !spec.is_windows
        && matches!(
            spec.home_backend,
            RunnerHomeBackend::Xfs | RunnerHomeBackend::Btrfs
        )
    {
        if !matches!(host, DockerHost::Local) {
            return Err(DockerError::Command(
                "XFS/Btrfs quotas require the Docker daemon and quota filesystem on the same local host"
                    .into(),
            ));
        }
        #[cfg(target_os = "linux")]
        {
            let backend = match spec.home_backend {
                RunnerHomeBackend::Xfs => crate::runner_home_storage::Backend::Xfs,
                RunnerHomeBackend::Btrfs => crate::runner_home_storage::Backend::Btrfs,
                _ => unreachable!("quota provisioning is guarded by the backend match"),
            };
            let home = crate::runner_home_storage::provision(
                backend,
                Path::new("/var/lib/gitrun/runner-homes"),
                spec.name,
                spec.runner_home_size,
            )
            .map_err(DockerError::Command)?;
            let seed_result = (|| {
                // Resolve local images first. GTUU may pass an immutable
                // image ID, and setup builds gitrun-runner:latest locally; neither
                // is a pullable registry reference. Pull only a missing mutable
                // reference, then pin the exact ID for both seeding and creation.
                let immutable_image = match image_id(spec.image) {
                    Ok(id) => id,
                    Err(local_error)
                        if !is_immutable_image_id(spec.image)
                            && spec.image != "gitrun-runner:latest" =>
                    {
                        pull_image(spec.image).map_err(|pull_error| {
                            DockerError::Command(format!(
                                "image {:?} is not available locally ({local_error}); pull failed: {pull_error}",
                                spec.image
                            ))
                        })?;
                        image_id(spec.image)?
                    }
                    Err(error) => return Err(error),
                };
                seed_quota_runner_home(host, &immutable_image, &home)?;
                Ok::<String, DockerError>(immutable_image)
            })();
            match seed_result {
                Ok(immutable_image) => runner_image_reference = immutable_image,
                Err(error) => {
                    let rollback = crate::runner_home_storage::cleanup(backend, &home);
                    return Err(match rollback {
                        Ok(()) => error,
                        Err(cleanup_error) => DockerError::Command(format!(
                            "prepare quota-backed runner home: {error}; rollback failed: {cleanup_error}"
                        )),
                    });
                }
            }
            runner_home_path = Some(home);
        }
        #[cfg(not(target_os = "linux"))]
        return Err(DockerError::Command(
            "XFS/Btrfs runner-home quotas require Linux".into(),
        ));
    }
    let mut args: Vec<String> = vec!["run".into(), "-d".into(), "--name".into(), spec.name.into()];
    args.extend(["--network".into(), spec.network.into()]);
    args.extend([
        "--label".into(),
        "gitrun.runner=true".into(),
        "--label".into(),
        format!("gitrun.repo={}", spec.repo),
        "--label".into(),
        format!("gitrun.runner_labels={labels}"),
        "--label".into(),
        "gitrun.managed=true".into(),
        "--label".into(),
        format!("gitrun.ephemeral={}", spec.ephemeral),
        "--label".into(),
        format!(
            "gitrun.runner_home_backend={}",
            match spec.home_backend {
                RunnerHomeBackend::Tmpfs => "tmpfs",
                RunnerHomeBackend::Xfs => "xfs",
                RunnerHomeBackend::Btrfs => "btrfs",
                RunnerHomeBackend::Volume => "volume",
            }
        ),
        "--label".into(),
        format!("gitrun.permanent={}", spec.permanent),
        "--label".into(),
        format!("gitrun.dynamic={}", !spec.permanent),
        "--label".into(),
        format!("gitrun.dock_target={}", spec.dock_target),
        "--cpus".into(),
        spec.cpus.into(),
        "--memory".into(),
        spec.memory.into(),
    ]);
    // Runner home contains workload-writable registration scripts and state.
    // Never let Docker replay PID 1 with the original bootstrap credential.
    append_runner_restart_policy(&mut args);

    if let Some(job_name) = spec.workflow_job_name {
        args.extend(["--label".into(), format!("gitrun.workflow_job={job_name}")]);
    }
    if let Some(run_id) = spec.workflow_run_id {
        args.extend(["--label".into(), format!("gitrun.workflow_run={run_id}")]);
    }
    if let Some(job_id) = spec.workflow_job_id {
        args.extend(["--label".into(), format!("gitrun.workflow_job_id={job_id}")]);
    }
    if let Some(workload_id) = spec.workload_routing_id {
        args.extend([
            "--label".into(),
            format!("gitrun.workload_id={workload_id}"),
        ]);
    }
    if let (Some(code), Some(target), Some(hold)) = (
        spec.prewarm_workload_id,
        spec.prewarm_target_epoch,
        spec.prewarm_hold_until_epoch,
    ) {
        args.extend([
            "--label".into(),
            format!("gitrun.prewarm_workload_code={code}"),
            "--label".into(),
            format!("gitrun.prewarm_target_epoch={target}"),
            "--label".into(),
            format!("gitrun.prewarm_hold_until_epoch={hold}"),
        ]);
    }

    if spec.is_windows {
        // Windows containers use the Windows container isolation primitive
        // instead of Linux namespaces/capabilities. GitRun routes these
        // runners only to configured VM-backed Windows Docker daemons; when
        // requested, Hyper-V container isolation adds another kernel boundary.
        if spec.windows_hyperv_isolation {
            args.extend(["--isolation".into(), "hyperv".into()]);
        }
        // Windows containers do not expose Linux filesystem/capability
        // primitives. Their VM is the primary guest boundary and Hyper-V
        // container isolation is requested by default, while the common
        // CPU/memory/network/cache policy remains enforced here.
        args.push("-e".into());
        args.push("GITRUN_SHARED_CACHE_DIR=C:\\gitrun\\shared".into());
    } else {
        args.extend(["--pids-limit".into(), spec.pids_limit.into()]);
        if spec.rootfs_read_only {
            args.push("--read-only".into());
        }
        match spec.home_backend {
            RunnerHomeBackend::Tmpfs => {
                args.extend([
                    "--tmpfs".into(),
                    runner_home_tmpfs_mount_argument(spec.runner_home_size),
                ]);
            }
            RunnerHomeBackend::Xfs | RunnerHomeBackend::Btrfs => {
                let path = runner_home_path
                    .as_ref()
                    .expect("quota storage provisioned above");
                args.extend([
                    "--mount".into(),
                    format!(
                        "type=bind,source={},target=/home/runner/actions-runner",
                        path.display()
                    ),
                ]);
            }
            RunnerHomeBackend::Volume => {
                return Err(DockerError::Command(
                    "unbounded Docker named-volume runner homes are disabled; choose tmpfs, xfs or btrfs"
                        .into(),
                ));
            }
        }
        args.extend([
            "--tmpfs".into(),
            "/tmp:rw,nosuid,nodev,exec,size=256m".into(),
            "--tmpfs".into(),
            "/var/tmp:rw,nosuid,nodev,exec,size=64m".into(),
        ]);
        if spec.docker_socket_enabled && !spec.is_windows {
            args.extend([
                "--volume".into(),
                "/var/run/docker.sock:/var/run/docker.sock".into(),
                "--group-add".into(),
                spec.docker_socket_gid.into(),
            ]);
        }
        args.extend([
            "--group-add".into(),
            GITRUN_API_SOCKET_GID.into(),
            "--mount".into(),
            format!(
                "type=volume,source={},target=/var/lib/gitrun/shared",
                cache_volume
            ),
            // A dedicated volume persists root-owned lifecycle markers across
            // stop/start while the container rootfs remains read-only. The
            // runner cannot access its 0700 directory or forge dock-only state.
            "--mount".into(),
            control_volume_mount_argument(spec.name),
            // The API service lives on the host. The runner gets only this
            // Unix socket file, never the host API process or a workflow token.
            // Authentication happens from SO_PEERCRED + the container cgroup
            // on the host side before GSR authorizes the request.
            "--volume".into(),
            "/run/gitrun/api.sock:/run/gitrun/api.sock".into(),
            "-e".into(),
            "GITRUN_SHARED_CACHE_DIR=/var/lib/gitrun/shared".into(),
            "-e".into(),
            "CARGO_HOME=/var/lib/gitrun/shared/cargo".into(),
            "-e".into(),
            format!("CARGO_TARGET_DIR=/var/lib/gitrun/shared/cargo-target/{cache_key}"),
            "-e".into(),
            "PIP_CACHE_DIR=/var/lib/gitrun/shared/pip".into(),
            "-e".into(),
            "NPM_CONFIG_CACHE=/var/lib/gitrun/shared/npm".into(),
            "-e".into(),
            "HOME=/home/runner/actions-runner/home".into(),
            "-e".into(),
            "XDG_CONFIG_HOME=/home/runner/actions-runner/home/.config".into(),
            "-e".into(),
            "DOCKER_CONFIG=/tmp/docker-config".into(),
            "--tmpfs".into(),
            "/run/gitrun:rw,nosuid,nodev,noexec,size=16m,mode=0755".into(),
            "--tmpfs".into(),
            "/run/sudo:rw,nosuid,nodev,noexec,size=1m,mode=0755".into(),
        ]);
        if spec.docker_socket_hardening {
            args.extend(docker_socket_hardening_args());
        } else {
            // The kernel GSR supervisor still needs ptrace even when the
            // operator explicitly allows the broader unsafe-runner posture.
            // This does not claim the rest of Docker hardening is enabled.
            args.extend(gsr_supervisor_capability_args());
        }
        append_runner_home_capability_args(&mut args, spec.home_backend);
    }

    if !spec.is_windows {
        append_seccomp_profile_args(&mut args, spec.seccomp_profile);
        if !spec.apparmor_profile.trim().is_empty() {
            args.extend([
                "--security-opt".into(),
                format!("apparmor={}", spec.apparmor_profile),
            ]);
        }
    }

    // Forward policy values through the child environment too; argv carries
    // only names. Although these are configuration rather than Vault secrets,
    // they may be lengthy or sensitive operator-controlled policy strings.
    let mut forwarded_env: Vec<(String, String)> = spec
        .gsr_policy_env
        .iter()
        .map(|(name, value)| ((*name).clone(), value.clone()))
        .collect();
    for (name, _) in spec.gsr_policy_env {
        args.push("-e".into());
        args.push((*name).clone());
    }

    forwarded_env.push((
        "RUNNER_TOKEN".to_owned(),
        spec.registration_token.to_owned(),
    ));
    args.extend([
        "-e".into(),
        format!("RUNNER_URL=https://github.com/{}", spec.repo),
        "-e".into(),
        "RUNNER_TOKEN".into(),
        "-e".into(),
        format!("RUNNER_NAME={}", spec.name),
        "-e".into(),
        format!("RUNNER_LABELS={labels}"),
        "-e".into(),
        format!("RUNNER_EPHEMERAL={}", spec.ephemeral),
        "-e".into(),
        format!("RUNNER_DISABLE_UPDATE={}", spec.disable_update),
        "-e".into(),
        "GITRUN_API_SOCKET=/run/gitrun/api.sock".into(),
    ]);
    if spec.no_default_labels {
        args.extend(["-e".into(), "GITRUN_RUNNER_NO_DEFAULT_LABELS=true".into()]);
    }

    // Docker requires the image to be the final option boundary; arguments
    // after it become the container command, not Docker environment flags.
    args.push(runner_image_reference);
    // Docker accepts "-e NAME" and reads NAME from the CLI process
    // environment. Keep registration tokens and Vault plaintext out of argv;
    // only variable names are visible in the process listing.
    append_env_passthrough_args(&mut args, spec.secret_env, &mut forwarded_env);
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let docker_result = match run_checked_on_with_env(host, &arg_refs, &forwarded_env) {
        Ok(_) => Ok(()),
        Err(DockerError::Command(detail)) if missing_network_error(&detail, spec.network) => {
            match ensure_runner_network(host, spec.network, !spec.is_windows) {
                Ok(()) => run_checked_on_with_env(host, &arg_refs, &forwarded_env).map(|_| ()),
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    };
    if let Err(error) = docker_result {
        if let Some(path) = runner_home_path.as_ref() {
            match runner_container_is_absent(host, spec.name) {
                Ok(true) => {}
                Ok(false) => {
                    return Err(DockerError::Command(format!(
                        "{error}; a container with the requested runner name exists, so its quota-backed home was retained for reconciliation"
                    )));
                }
                Err(absence_error) => {
                    return Err(DockerError::Command(format!(
                        "{error}; could not prove the runner container is absent ({absence_error}); runner-home storage was retained"
                    )));
                }
            }
            let backend = match spec.home_backend {
                RunnerHomeBackend::Xfs => crate::runner_home_storage::Backend::Xfs,
                RunnerHomeBackend::Btrfs => crate::runner_home_storage::Backend::Btrfs,
                _ => unreachable!("runner-home path exists only for quota backends"),
            };
            if let Err(cleanup_error) = crate::runner_home_storage::cleanup(backend, path) {
                return Err(DockerError::Command(format!(
                    "{error}; runner-home rollback failed: {cleanup_error}"
                )));
            }
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn add_mounted_runner_home_names(
    root: &Path,
    mount_sources: &str,
    live_names: &mut HashSet<String>,
) {
    for source in mount_sources
        .lines()
        .map(str::trim)
        .filter(|source| !source.is_empty())
    {
        let path = Path::new(source);
        if path.parent() == Some(root) {
            if let Some(home_name) = path.file_name().and_then(|value| value.to_str()) {
                live_names.insert(home_name.to_owned());
            }
        }
    }
}

/// Remove quota-backed runner-home directories whose managed containers no longer exist.
/// This runs once at scheduler startup, before reconciliation can create new runners.
#[cfg(not(any(kani, verus)))]
pub fn cleanup_orphaned_runner_homes_on(host: &DockerHost) -> Result<usize> {
    if !matches!(host, DockerHost::Local) {
        return Ok(0);
    }
    const RUNNER_HOME_ROOT: &str = "/var/lib/gitrun/runner-homes";
    // Inventory all containers, not only those still carrying the runner
    // label. A label change or partial backend-aware inventory must never make
    // a live bind-mounted runner home look orphaned.
    let names = run_checked_on(host, &["ps", "-a", "--format", "{{.Names}}"])?;
    let mut live_names: HashSet<String> = names
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();

    // GTUU may rename a replacement container after provisioning its quota
    // home. The home directory keeps the original name, so container names
    // alone are not a stable storage identity. Preserve every managed home
    // referenced by a live container's actual bind mounts.
    let ids = run_checked_on(host, &["ps", "-a", "--format", "{{.ID}}"])?;
    let root = Path::new(RUNNER_HOME_ROOT);
    for id in ids.lines().map(str::trim).filter(|id| !id.is_empty()) {
        let sources = run_checked_on(
            host,
            &[
                "inspect",
                "--format",
                "{{range .Mounts}}{{println .Source}}{{end}}",
                id,
            ],
        )?;
        add_mounted_runner_home_names(root, &sources, &mut live_names);
    }

    crate::runner_home_storage::cleanup_orphans(root, &live_names).map_err(DockerError::Command)
}

/// Verifies that a Docker daemon is reachable and reports a minimal
/// server-version/API attestation before a VM becomes routable.
#[cfg(not(any(kani, verus)))]
pub fn verify_docker_endpoint_health(host: &DockerHost) -> Result<String> {
    let output = run_checked_on(
        host,
        &[
            "version",
            "--format",
            "{{.Server.Version}}|{{.Server.APIVersion}}",
        ],
    )?;
    let value = output.trim();
    if value.is_empty() {
        return Err(DockerError::Command(
            "Docker daemon health check returned an empty version/API response".into(),
        ));
    }
    Ok(value.to_owned())
}

#[cfg(not(any(kani, verus)))]
pub fn container_status(name: &str) -> Result<Option<String>> {
    container_status_string(&DockerHost::Local, name)
}

#[cfg(not(any(kani, verus)))]
pub fn container_status_on(host: &DockerHost, name: &str) -> Result<Option<String>> {
    container_status_string(host, name)
}

#[cfg(not(any(kani, verus)))]
pub fn start_container(name: &str) -> Result<()> {
    run_checked(&["start", name])?;
    Ok(())
}

#[cfg(not(any(kani, verus)))]
pub fn stop_container(name: &str) -> Result<()> {
    run_checked(&["stop", "--time", "10", name])?;
    Ok(())
}

#[cfg(not(any(kani, verus)))]
pub fn container_id(name: &str) -> Result<Option<String>> {
    container_id_on(&DockerHost::Local, name)
}

#[cfg(not(any(kani, verus)))]
pub fn container_id_on(host: &DockerHost, name: &str) -> Result<Option<String>> {
    let output = run_on(host, &["inspect", "-f", "{{.Id}}", name])?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if is_missing_container_error(&stderr) {
            return Ok(None);
        }
        return Err(DockerError::Command(if stderr.is_empty() {
            format!("docker inspect {name} failed")
        } else {
            stderr
        }));
    }

    let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    Ok((!value.is_empty()).then_some(value))
}

#[cfg(not(any(kani, verus)))]
pub fn copy_to_container(
    container: &str,
    local_file: &std::path::Path,
    destination: &str,
) -> Result<()> {
    let source = local_file.to_string_lossy();
    run_checked(&["cp", source.as_ref(), &format!("{container}:{destination}")])?;
    Ok(())
}

#[cfg(not(any(kani, verus)))]
pub fn remove_file_in_container(container: &str, path: &str) -> Result<()> {
    let output = exec_container(container, &["rm", "-f", "--", path])?;
    if !output.status.success() {
        return Err(DockerError::Command(if output.stderr.is_empty() {
            format!("unable to remove {path} from container {container}")
        } else {
            String::from_utf8_lossy(&output.stderr).trim().to_owned()
        }));
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
pub fn container_logs(name: &str) -> Result<String> {
    run_checked(&["logs", "--timestamps", name])
}

#[cfg(not(any(kani, verus)))]
fn melt_excludes_mount_destination(destination: &str) -> bool {
    let path = std::path::Path::new(destination);
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return false;
    }
    let Ok(relative) = path.strip_prefix("/") else {
        return false;
    };
    MELT_TAR_EXCLUDE_ROOTS.iter().any(|root| {
        let root = std::path::Path::new(root);
        relative == root || relative.starts_with(root)
    })
}

/// Refuse MELT if Docker reports a writable target mount that the archive
/// exclusion list does not cover. GitDockRun lease checks alone cannot detect
/// ordinary Docker volumes/binds created outside the GitDockRun mount API.
#[cfg(not(any(kani, verus)))]
pub fn validate_melt_target_mounts_on(host: &DockerHost, target_id: &str) -> Result<()> {
    let output = run_on(
        host,
        &["inspect", "--format", "{{json .Mounts}}", target_id],
    )?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(DockerError::Command(if detail.is_empty() {
            format!("cannot inspect target mounts for MELT target {target_id}")
        } else {
            format!("cannot inspect target mounts for MELT target {target_id}: {detail}")
        }));
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let mounts: Value = serde_json::from_str(raw.trim())?;
    validate_melt_target_mount_inventory(target_id, &mounts)
}

#[cfg(not(any(kani, verus)))]
fn validate_melt_target_mount_inventory(target_id: &str, mounts: &Value) -> Result<()> {
    let mounts = mounts.as_array().ok_or_else(|| {
        DockerError::Command(format!(
            "Docker returned a non-array mount inventory for MELT target {target_id}"
        ))
    })?;
    for mount in mounts {
        let destination = mount
            .get("Destination")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                DockerError::Command(format!(
                    "Docker returned a mount without a destination for MELT target {target_id}"
                ))
            })?;
        let read_write = mount.get("RW").and_then(Value::as_bool).ok_or_else(|| {
            DockerError::Command(format!(
                "Docker returned a mount without an RW flag for MELT target {target_id}"
            ))
        })?;
        if read_write && !melt_excludes_mount_destination(destination) {
            return Err(DockerError::Command(format!(
                "GitDockRun MELT refuses target {target_id}: writable Docker mount {destination:?} is not protected by the archive exclusions"
            )));
        }
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
pub fn melt_filesystem(source: &str, target: &str) -> Result<()> {
    // Docker does not provide a literal "merge two container namespaces"
    // primitive. GitDockRun melt merges an exported source filesystem into
    // the target writable filesystem, excluding runtime/runner state.
    let mut export = Command::new("/usr/bin/docker");
    export
        .env_remove("DOCKER_CONTEXT")
        .env_remove("DOCKER_TLS_VERIFY")
        .env_remove("DOCKER_CERT_PATH")
        .env("DOCKER_HOST", "unix:///var/run/docker.sock")
        .args(["export", source])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut extract = Command::new("/usr/bin/docker");
    extract
        .env_remove("DOCKER_CONTEXT")
        .env_remove("DOCKER_TLS_VERIFY")
        .env_remove("DOCKER_CERT_PATH")
        .env("DOCKER_HOST", "unix:///var/run/docker.sock")
        .args([
            "exec",
            "-i",
            target,
            "tar",
            "-xpf",
            "-",
            "-C",
            "/",
            "--no-same-owner",
        ])
        .args(MELT_TAR_EXCLUDE_ARGS)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        export.process_group(0);
        extract.process_group(0);
    }

    let mut export_child = export.spawn()?;
    let mut extract_child = match extract.spawn() {
        Ok(child) => child,
        Err(error) => {
            terminate_child(&mut export_child);
            return Err(DockerError::Spawn(error));
        }
    };

    let export_stdout = match export_child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            terminate_child(&mut export_child);
            terminate_child(&mut extract_child);
            return Err(DockerError::Command(
                "docker export did not expose stdout".into(),
            ));
        }
    };
    let extract_stdin = match extract_child.stdin.take() {
        Some(stdin) => stdin,
        None => {
            terminate_child(&mut export_child);
            terminate_child(&mut extract_child);
            return Err(DockerError::Command(
                "docker exec did not expose stdin".into(),
            ));
        }
    };
    let export_stderr = match export_child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            terminate_child(&mut export_child);
            terminate_child(&mut extract_child);
            return Err(DockerError::Command(
                "docker export did not expose stderr".into(),
            ));
        }
    };
    let extract_stdout = match extract_child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            terminate_child(&mut export_child);
            terminate_child(&mut extract_child);
            return Err(DockerError::Command(
                "docker exec did not expose stdout".into(),
            ));
        }
    };
    let extract_stderr = match extract_child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            terminate_child(&mut export_child);
            terminate_child(&mut extract_child);
            return Err(DockerError::Command(
                "docker exec did not expose stderr".into(),
            ));
        }
    };

    // Drain both stderr pipes and extract stdout while streaming the tar bytes.
    // Otherwise a full stderr pipe can deadlock the export->extract pipeline.
    let export_stderr_thread = thread::spawn(move || read_bounded_output(export_stderr));
    let extract_stdout_thread = thread::spawn(move || read_bounded_output(extract_stdout));
    let extract_stderr_thread = thread::spawn(move || read_bounded_output(extract_stderr));
    let pipe_thread = thread::spawn(move || {
        let mut export_stdout = export_stdout;
        let mut extract_stdin = extract_stdin;
        std::io::copy(&mut export_stdout, &mut extract_stdin)
    });

    let deadline = Instant::now() + DOCKER_COMMAND_TIMEOUT;
    let mut export_status = None;
    let mut extract_status = None;
    while export_status.is_none() || extract_status.is_none() {
        if export_status.is_none() {
            match export_child.try_wait() {
                Ok(status) => {
                    if status.is_some() {
                        kill_command_group(export_child.id());
                    }
                    export_status = status;
                }
                Err(error) => {
                    terminate_child(&mut export_child);
                    terminate_child(&mut extract_child);
                    let _ = pipe_thread.join();
                    let _ = export_stderr_thread.join();
                    let _ = extract_stdout_thread.join();
                    let _ = extract_stderr_thread.join();
                    return Err(DockerError::Spawn(error));
                }
            }
        }
        if extract_status.is_none() {
            match extract_child.try_wait() {
                Ok(status) => {
                    if status.is_some() {
                        kill_command_group(extract_child.id());
                    }
                    extract_status = status;
                }
                Err(error) => {
                    terminate_child(&mut export_child);
                    terminate_child(&mut extract_child);
                    let _ = pipe_thread.join();
                    let _ = export_stderr_thread.join();
                    let _ = extract_stdout_thread.join();
                    let _ = extract_stderr_thread.join();
                    return Err(DockerError::Spawn(error));
                }
            }
        }
        if export_status.is_some() && extract_status.is_some() {
            break;
        }
        if Instant::now() >= deadline {
            terminate_child(&mut export_child);
            terminate_child(&mut extract_child);
            let _ = pipe_thread.join();
            let _ = export_stderr_thread.join();
            let _ = extract_stdout_thread.join();
            let _ = extract_stderr_thread.join();
            return Err(DockerError::Command(format!(
                "filesystem melt timed out after {}s",
                DOCKER_COMMAND_TIMEOUT.as_secs()
            )));
        }
        thread::sleep(Duration::from_millis(50));
    }

    let copied = pipe_thread
        .join()
        .map_err(|_| DockerError::Command("melt pipe thread panicked".into()))?
        .map_err(DockerError::Spawn)?;
    let export_stderr = export_stderr_thread
        .join()
        .map_err(|_| DockerError::Command("docker export stderr reader panicked".into()))??;
    let extract_stdout = extract_stdout_thread
        .join()
        .map_err(|_| DockerError::Command("docker exec stdout reader panicked".into()))??;
    let extract_stderr = extract_stderr_thread
        .join()
        .map_err(|_| DockerError::Command("docker exec stderr reader panicked".into()))??;
    if output_was_truncated(&export_stderr)
        || output_was_truncated(&extract_stdout)
        || output_was_truncated(&extract_stderr)
    {
        return Err(DockerError::Command(
            "filesystem melt diagnostics exceeded the 8 MiB safety limit".into(),
        ));
    }

    let export_status = export_status.expect("loop exits only when export status is available");
    let extract_status = extract_status.expect("loop exits only when extract status is available");
    if !export_status.success() {
        let detail = String::from_utf8_lossy(&export_stderr).trim().to_owned();
        return Err(DockerError::Command(if detail.is_empty() {
            format!("docker export {source} failed")
        } else {
            format!("docker export {source} failed: {detail}")
        }));
    }
    if !extract_status.success() {
        let detail = String::from_utf8_lossy(&extract_stderr).trim().to_owned();
        return Err(DockerError::Command(if detail.is_empty() {
            format!("filesystem melt into {target} failed")
        } else {
            format!("filesystem melt into {target} failed: {detail}")
        }));
    }
    if copied == 0 {
        return Err(DockerError::Command(
            "filesystem melt copied no data from source container".into(),
        ));
    }
    Ok(())
}

/// Identity discovered from a GitRun-managed runner container.
/// The API service derives this identity from the peer process cgroup,
/// rather than a workflow-visible token.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub struct ApiRunnerIdentity {
    pub name: String,
    pub repository: String,
    /// Immutable Docker container ID resolved from the peer cgroup.
    pub container_id: String,
    /// Job/run labels are present on runner containers that were reserved
    /// for a specific workflow job. They are authoritative when present.
    pub workflow_job: Option<String>,
    pub workflow_run_id: Option<u64>,
    pub workflow_job_id: Option<u64>,
}

/// Resolves the GitRun-managed runner container that owns a Unix-socket
/// peer process. On Linux, the connecting PID is taken from SO_PEERCRED and
/// its cgroup identifies the Docker container without exposing a secret to
/// the workflow environment.
#[cfg(target_os = "linux")]
#[cfg(not(any(kani, verus)))]
pub fn runner_for_peer_pid(pid: i32) -> Result<Option<ApiRunnerIdentity>> {
    let cgroup = match std::fs::read_to_string(format!("/proc/{pid}/cgroup")) {
        Ok(value) => value,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let Some(container_id) = container_id_from_cgroup(&cgroup) else {
        return Ok(None);
    };

    // Re-read the cgroup after the Docker lookup. If the peer process exited
    // and the PID was reused, the second lookup must not silently inherit the
    // old process's container identity.
    let cgroup_after = match std::fs::read_to_string(format!("/proc/{pid}/cgroup")) {
        Ok(value) => value,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if container_id_from_cgroup(&cgroup_after).as_deref() != Some(container_id.as_str()) {
        return Ok(None);
    }

    let output = run_on(
        &DockerHost::Local,
        &[
            "inspect",
            "-f",
            "{{.Id}}|{{.Name}}|{{index .Config.Labels \"gitrun.runner\"}}|{{index .Config.Labels \"gitrun.repo\"}}|{{index .Config.Labels \"gitrun.workflow_job\"}}|{{index .Config.Labels \"gitrun.workflow_run\"}}|{{index .Config.Labels \"gitrun.workflow_job_id\"}}",
            &container_id,
        ],
    )?;

    if !output.status.success() {
        return Ok(None);
    }

    // A peer may exit and its PID may be reused while Docker is being
    // queried. Re-check the cgroup after the lookup before trusting its labels.
    let cgroup_final = match std::fs::read_to_string(format!("/proc/{pid}/cgroup")) {
        Ok(value) => value,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if container_id_from_cgroup(&cgroup_final).as_deref() != Some(container_id.as_str()) {
        return Ok(None);
    }

    let raw = String::from_utf8_lossy(&output.stdout);
    let mut parts = raw.trim().splitn(7, '|');
    let resolved_id = parts.next().unwrap_or_default();
    let name = parts.next().unwrap_or_default().trim_start_matches('/');
    let runner_label = parts.next().unwrap_or_default();
    let repository = parts.next().unwrap_or_default();
    let workflow_job = parts.next().unwrap_or_default();
    let workflow_run_id = parts.next().and_then(|value| value.parse::<u64>().ok());
    let workflow_job_id = match parts.next() {
        None | Some("") => None,
        Some(value) => match value.parse::<u64>() {
            Ok(id) if id > 0 => Some(id),
            _ => return Ok(None),
        },
    };

    if runner_label != "true"
        || resolved_id != container_id
        || name.is_empty()
        || repository.is_empty()
        || (workflow_job_id.is_some() && (workflow_job.is_empty() || workflow_run_id.is_none()))
    {
        return Ok(None);
    }

    Ok(Some(ApiRunnerIdentity {
        name: name.to_owned(),
        repository: repository.to_owned(),
        container_id: resolved_id.to_owned(),
        workflow_job: (!workflow_job.is_empty()).then(|| workflow_job.to_owned()),
        workflow_run_id,
        workflow_job_id,
    }))
}

#[cfg(not(target_os = "linux"))]
#[cfg(not(any(kani, verus)))]
pub fn runner_for_peer_pid(_pid: i32) -> Result<Option<ApiRunnerIdentity>> {
    Ok(None)
}

/// Extracts a Docker-style 64-hex container ID from a cgroup path.
#[cfg(not(any(kani, verus)))]
fn container_id_from_cgroup(cgroup: &str) -> Option<String> {
    for component in cgroup.split('/') {
        if is_full_container_id(component) {
            return Some(component.to_owned());
        }
        let scoped_id = component
            .strip_prefix("docker-")
            .and_then(|value| value.strip_suffix(".scope"))
            .or_else(|| {
                component
                    .strip_prefix("cri-containerd-")
                    .and_then(|value| value.strip_suffix(".scope"))
            });
        if let Some(id) = scoped_id.filter(|value| is_full_container_id(value)) {
            return Some(id.to_owned());
        }
    }
    None
}

#[cfg(not(any(kani, verus)))]
fn is_full_container_id(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Executes a command in a managed container after the caller has already
/// passed the relevant GSR authorization gate.
#[cfg(not(any(kani, verus)))]
fn exec_user_arguments(user: Option<&str>) -> Vec<&str> {
    match user {
        Some(user) => vec!["--user", user],
        None => Vec::new(),
    }
}

#[cfg(not(any(kani, verus)))]
pub fn exec_container(container: &str, args: &[&str]) -> Result<Output> {
    exec_container_as(container, None, args)
}

/// Executes workflow-controlled commands as the non-root Actions runner account.
/// Do not rely on the image's configured USER: GitRun's entrypoint intentionally
/// starts as root to initialize protected runtime files before dropping the
/// long-lived runner process to its unprivileged account.
#[cfg(not(any(kani, verus)))]
pub fn exec_container_as_runner(container: &str, args: &[&str]) -> Result<Output> {
    exec_container_as(container, Some("runner"), args)
}

/// Executes a GitDockRun command through the root-owned GSR agent.
#[cfg(not(any(kani, verus)))]
fn supervisor_protocol_label_supported(value: &str) -> bool {
    value.trim() == "1"
}

#[cfg(not(any(kani, verus)))]
fn require_supervisor_protocol(container: &str) -> Result<()> {
    let image_id = container_image_on(&DockerHost::Local, container)?;
    let label = run_checked_on(
        &DockerHost::Local,
        &[
            "image",
            "inspect",
            "--format",
            "{{ index .Config.Labels \"org.gitrun.gsr-supervisor-protocol\" }}",
            &image_id,
        ],
    )?;
    if !supervisor_protocol_label_supported(&label) {
        return Err(DockerError::Command(format!(
            "container {container} uses an image without GitRun GSR one-shot supervisor protocol v1; update/recreate the Logic Container before using GitDockRun Execute"
        )));
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
pub fn exec_container_supervised_as_runner(container: &str, args: &[&str]) -> Result<Output> {
    require_supervisor_protocol(container)?;
    let mut supervised = vec!["/usr/local/bin/gitrun-gsr-agent", "--supervise-exec", "--"];
    supervised.extend_from_slice(args);
    exec_container_as(container, Some("0:0"), &supervised)
}

#[cfg(not(any(kani, verus)))]
fn exec_container_as(container: &str, user: Option<&str>, args: &[&str]) -> Result<Output> {
    // Reuse the bounded-output/timeout runner instead of Command::output(),
    // which would buffer arbitrary workflow-controlled output in scheduler RAM.
    let mut command_args = vec!["exec"];
    command_args.extend(exec_user_arguments(user));
    command_args.push(container);
    command_args.extend_from_slice(args);
    run_on(&DockerHost::Local, &command_args)
}

/// Executes a command in a managed container and writes a bounded payload to
/// its stdin. Used by controlled GitWriteRun operations.
#[cfg(not(any(kani, verus)))]
pub fn exec_container_with_stdin(container: &str, args: &[&str], input: &[u8]) -> Result<Output> {
    exec_container_with_stdin_as(container, None, args, input)
}

/// Writes a bounded payload into a container as the unprivileged Actions runner
/// account. User-controlled paths must never gain container-root access simply
/// because the host scheduler performs the Docker API call.
#[cfg(not(any(kani, verus)))]
pub fn exec_container_with_stdin_as_runner(
    container: &str,
    args: &[&str],
    input: &[u8],
) -> Result<Output> {
    exec_container_with_stdin_as(container, Some("runner"), args, input)
}

#[cfg(not(any(kani, verus)))]
fn exec_container_with_stdin_as(
    container: &str,
    user: Option<&str>,
    args: &[&str],
    input: &[u8],
) -> Result<Output> {
    if input.len() > 16 * 1024 * 1024 {
        return Err(DockerError::Command(
            "container stdin payload exceeds the 16 MiB safety limit".into(),
        ));
    }

    let mut command = Command::new("/usr/bin/docker");
    command
        .env_remove("DOCKER_CONTEXT")
        .env_remove("DOCKER_TLS_VERIFY")
        .env_remove("DOCKER_CERT_PATH")
        .env("DOCKER_HOST", "unix:///var/run/docker.sock")
        .arg("exec")
        .arg("-i")
        .args(exec_user_arguments(user))
        .arg(container)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }

    let mut child = command.spawn()?;
    let stdin = match child.stdin.take() {
        Some(stdin) => stdin,
        None => {
            terminate_child(&mut child);
            return Err(DockerError::Command(
                "docker exec did not expose stdin".into(),
            ));
        }
    };
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            terminate_child(&mut child);
            return Err(DockerError::Command(
                "docker exec did not expose stdout".into(),
            ));
        }
    };
    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            terminate_child(&mut child);
            return Err(DockerError::Command(
                "docker exec did not expose stderr".into(),
            ));
        }
    };

    // Writing input and draining both output streams must happen concurrently;
    // otherwise a child that fills stdout/stderr before consuming stdin can deadlock.
    let input = input.to_vec();
    let stdin_thread = thread::spawn(move || {
        use std::io::Write as _;
        let mut stdin = stdin;
        stdin.write_all(&input)
    });
    let stdout_thread = thread::spawn(move || read_bounded_output(stdout));
    let stderr_thread = thread::spawn(move || read_bounded_output(stderr));
    let deadline = Instant::now() + DOCKER_COMMAND_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                kill_command_group(child.id());
                break status;
            }
            Ok(None) if Instant::now() >= deadline => {
                terminate_child(&mut child);
                let _ = stdin_thread.join();
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return Err(DockerError::Command(format!(
                    "docker exec timed out after {}s",
                    DOCKER_COMMAND_TIMEOUT.as_secs()
                )));
            }
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(error) => {
                terminate_child(&mut child);
                let _ = stdin_thread.join();
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return Err(DockerError::Spawn(error));
            }
        }
    };

    let stdin_result = stdin_thread
        .join()
        .map_err(|_| DockerError::Command("docker stdin writer thread panicked".into()))?;
    let stdout = stdout_thread
        .join()
        .map_err(|_| DockerError::Command("stdout reader thread panicked".into()))??;
    let stderr = stderr_thread
        .join()
        .map_err(|_| DockerError::Command("stderr reader thread panicked".into()))??;
    if output_was_truncated(&stdout) || output_was_truncated(&stderr) {
        return Err(DockerError::Command(
            "docker exec output exceeded the 8 MiB safety limit".into(),
        ));
    }
    if let Err(error) = stdin_result {
        // A command that exited before consuming its bounded input is a failed
        // operation; do not silently report success after a partial write.
        return Err(DockerError::Spawn(error));
    }
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// Executes a command in one managed container and forwards bounded stdout/stderr
/// output to the caller. Each stream retains at most `MAX_DOCKER_OUTPUT_BYTES`;
/// output beyond that cap is drained but not retained. The Docker CLI is killed
/// after the shared command timeout, including descendants holding its pipes.
#[cfg(not(any(kani, verus)))]
pub fn exec_container_stream<F>(container: &str, args: &[&str], on_output: F) -> Result<i32>
where
    F: FnMut(bool, &[u8]),
{
    exec_container_stream_as(container, None, args, on_output)
}

/// Streams a workflow-controlled command as the unprivileged Actions runner
/// account. This is separate from the long-lived ptrace-supervised runner tree:
/// Docker exec starts a daemon-created process, so explicitly drop its UID.
#[cfg(not(any(kani, verus)))]
pub fn exec_container_stream_as_runner<F>(
    container: &str,
    args: &[&str],
    on_output: F,
) -> Result<i32>
where
    F: FnMut(bool, &[u8]),
{
    exec_container_stream_as(container, Some("runner"), args, on_output)
}

/// Streaming counterpart of exec_container_supervised_as_runner.
#[cfg(not(any(kani, verus)))]
pub fn exec_container_stream_supervised_as_runner<F>(
    container: &str,
    args: &[&str],
    on_output: F,
) -> Result<i32>
where
    F: FnMut(bool, &[u8]),
{
    require_supervisor_protocol(container)?;
    let mut supervised = vec!["/usr/local/bin/gitrun-gsr-agent", "--supervise-exec", "--"];
    supervised.extend_from_slice(args);
    exec_container_stream_as(container, Some("0:0"), &supervised, on_output)
}

#[cfg(not(any(kani, verus)))]
fn exec_container_stream_as<F>(
    container: &str,
    user: Option<&str>,
    args: &[&str],
    mut on_output: F,
) -> Result<i32>
where
    F: FnMut(bool, &[u8]),
{
    let mut command = Command::new("/usr/bin/docker");
    command
        .env_remove("DOCKER_CONTEXT")
        .env_remove("DOCKER_TLS_VERIFY")
        .env_remove("DOCKER_CERT_PATH")
        .env("DOCKER_HOST", "unix:///var/run/docker.sock")
        .arg("exec")
        .args(exec_user_arguments(user))
        .arg(container)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }

    let mut child = command.spawn()?;
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            terminate_child(&mut child);
            return Err(DockerError::Command(
                "docker exec did not expose stdout".into(),
            ));
        }
    };
    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            terminate_child(&mut child);
            return Err(DockerError::Command(
                "docker exec did not expose stderr".into(),
            ));
        }
    };

    // Drain both pipes concurrently, but never accumulate one Vec per chunk:
    // retained memory stays bounded even if a workflow emits unbounded output.
    let stdout_thread = thread::spawn(move || read_bounded_output(stdout));
    let stderr_thread = thread::spawn(move || read_bounded_output(stderr));
    let deadline = Instant::now() + DOCKER_COMMAND_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                kill_command_group(child.id());
                break status;
            }
            Ok(None) if Instant::now() >= deadline => {
                terminate_child(&mut child);
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return Err(DockerError::Command(format!(
                    "docker exec timed out after {}s",
                    DOCKER_COMMAND_TIMEOUT.as_secs()
                )));
            }
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(error) => {
                terminate_child(&mut child);
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return Err(DockerError::Spawn(error));
            }
        }
    };

    let stdout = stdout_thread
        .join()
        .map_err(|_| DockerError::Command("stdout reader thread panicked".into()))??;
    let stderr = stderr_thread
        .join()
        .map_err(|_| DockerError::Command("stderr reader thread panicked".into()))??;
    if output_was_truncated(&stdout) || output_was_truncated(&stderr) {
        return Err(DockerError::Command(
            "docker exec output exceeded the 8 MiB safety limit".into(),
        ));
    }
    for chunk in stdout.chunks(8192) {
        on_output(false, chunk);
    }
    for chunk in stderr.chunks(8192) {
        on_output(true, chunk);
    }

    Ok(status.code().unwrap_or(1))
}

/// Extra `docker run` flags applied to a Linux runner container when
/// `RunnerSpec::docker_socket_hardening` is true (the default).
///
/// The runner container deliberately retains `CAP_SYS_PTRACE` because the
/// GSR PID-1 supervisor needs it to trace the unprivileged Actions runner and
/// inspect exec arguments after the kernel's seccomp TRACE stop. The
/// supervisor is the only long-lived root process in that container; it
/// permanently drops the runner child to the dedicated `runner` uid/gid
/// without retaining capabilities before the Actions workload starts.
///
/// The mounted `/var/run/docker.sock` remains a separate, intentional trust
/// boundary: anything that can successfully use the socket can control the
/// Docker daemon. These flags reduce the container's kernel attack surface
/// around that boundary without pretending the socket itself is a sandbox.
///
/// Dangerous capabilities stay removed: `SYS_ADMIN`, `NET_RAW`,
/// `SYS_MODULE`, and every capability other than the small bootstrap set
/// plus `SYS_PTRACE` are absent. `no-new-privileges` remains enabled.
#[cfg(not(any(kani, verus)))]
fn docker_socket_hardening_args() -> Vec<String> {
    [
        "--cap-drop",
        "ALL",
        "--cap-add",
        "CHOWN",
        "--cap-add",
        "SETUID",
        "--cap-add",
        "SETGID",
        "--cap-add",
        "DAC_OVERRIDE",
        "--cap-add",
        "SYS_PTRACE",
        "--security-opt",
        "no-new-privileges",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

#[cfg(not(any(kani, verus)))]
fn gsr_supervisor_capability_args() -> Vec<String> {
    ["--cap-add", "SYS_PTRACE"]
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[cfg(not(any(kani, verus)))]
fn append_runner_home_capability_args(args: &mut Vec<String>, backend: RunnerHomeBackend) {
    if backend == RunnerHomeBackend::Btrfs {
        // Defense in depth only. This capability drop is not a substitute
        // for ioctl filtering; Btrfs runner homes are rejected before launch.
        args.extend(["--cap-drop".into(), "SYS_ADMIN".into()]);
    }
}

/// Appends `extra` to a comma-separated label list if not already present.
#[cfg(not(any(kani, verus)))]
fn ensure_label(labels: &str, extra: &str) -> String {
    if labels.split(',').map(str::trim).any(|part| part == extra) {
        labels.to_owned()
    } else {
        format!("{labels},{extra}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_runner_home_tmpfs_mount_is_executable_and_bounded() {
        let config = gitrun_core::Config::default();
        assert_eq!(config.runner_home_backend, "tmpfs");
        assert_eq!(
            runner_home_tmpfs_mount_argument(&config.runner_home_size),
            "/home/runner/actions-runner:rw,nosuid,nodev,exec,size=8g"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn quota_seed_restores_owner_write_without_following_symlinks() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let root = std::env::temp_dir().join(format!(
            "gitrun-quota-home-mode-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let nested = root.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        let file = nested.join("config.sh");
        std::fs::write(&file, b"runner config").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
        std::fs::set_permissions(&nested, std::fs::Permissions::from_mode(0o555)).unwrap();

        let outside = root.with_extension("outside");
        std::fs::write(&outside, b"outside").unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o444)).unwrap();
        symlink(&outside, root.join("outside-link")).unwrap();

        restore_runner_home_owner_write(&root).unwrap();
        assert_ne!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o200,
            0
        );
        assert_eq!(
            std::fs::metadata(&nested).unwrap().permissions().mode() & 0o700,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&outside).unwrap().permissions().mode() & 0o200,
            0,
            "chmod -R must not follow symlinks out of the runner home"
        );

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_file(outside);
    }

    #[test]
    fn runner_entrypoint_restores_seed_write_permissions_before_chown() {
        let script = include_str!("../../../docker/runner/entrypoint.sh");
        let copy = script
            .find("cp -a /opt/gitrun/runner-home-seed/. .")
            .expect("seed copy");
        let chmod = script.find("chmod -R u+rwX .").expect("owner chmod");
        let chown = script
            .find("chown -R runner:runner .")
            .expect("runner chown");
        assert!(copy < chmod && chmod < chown);
    }

    #[test]
    fn orphan_cleanup_inventory_is_not_limited_to_runner_labels() {
        let source = include_str!("docker.rs");
        let cleanup = source
            .split("pub fn cleanup_orphaned_runner_homes_on")
            .nth(1)
            .expect("orphan cleanup function");
        assert!(!cleanup.contains("label=gitrun.runner=true"));
        assert!(cleanup.contains("{{.Names}}"));
        assert!(cleanup.contains("{{.ID}}"));
    }

    #[test]
    fn renamed_runner_keeps_its_original_quota_home_live() {
        let root = Path::new("/var/lib/gitrun/runner-homes");
        let mut live_names = HashSet::from(["old".to_owned()]);
        add_mounted_runner_home_names(
            root,
            "/var/lib/gitrun/runner-homes/old-gtuu-123\n/var/lib/gitrun/runner-homes/nested/home\n/var/lib/gitrun/runner-homes-backup/other\n",
            &mut live_names,
        );

        assert!(live_names.contains("old"));
        assert!(live_names.contains("old-gtuu-123"));
        assert!(!live_names.contains("home"));
        assert!(!live_names.contains("other"));
    }

    #[test]
    fn immutable_image_ids_are_never_treated_as_pullable_references() {
        assert!(is_immutable_image_id(&format!("sha256:{}", "a".repeat(64))));
        assert!(is_immutable_image_id(&"b".repeat(64)));
        assert!(!is_immutable_image_id("gitrun-runner:latest"));
        assert!(!is_immutable_image_id("ghcr.io/example/runner:latest"));
    }

    #[test]
    fn supervisor_protocol_requires_the_exact_supported_image_label() {
        assert!(supervisor_protocol_label_supported("1\n"));
        assert!(!supervisor_protocol_label_supported(""));
        assert!(!supervisor_protocol_label_supported("2"));
        assert!(!supervisor_protocol_label_supported("1-extra"));
    }

    #[test]
    fn quota_backends_fail_closed_until_runtime_confinement_exists() {
        assert!(ensure_runner_home_backend_supported(RunnerHomeBackend::Tmpfs).is_ok());
        let xfs_error = ensure_runner_home_backend_supported(RunnerHomeBackend::Xfs).expect_err(
            "XFS must remain disabled without entrypoint-independent ioctl confinement",
        );
        assert!(xfs_error
            .to_string()
            .contains("independently of the image entrypoint"));
        let error = ensure_runner_home_backend_supported(RunnerHomeBackend::Btrfs)
            .expect_err("Btrfs qgroup cannot be trusted without subvolume ioctl confinement");
        assert!(error
            .to_string()
            .contains("seccomp rule blocking Btrfs subvolume-create ioctls"));

        let mut args = Vec::new();
        append_runner_home_capability_args(&mut args, RunnerHomeBackend::Btrfs);
        assert_eq!(args, ["--cap-drop", "SYS_ADMIN"]);

        let mut tmpfs_args = Vec::new();
        append_runner_home_capability_args(&mut tmpfs_args, RunnerHomeBackend::Tmpfs);
        assert!(tmpfs_args.is_empty());
    }

    #[test]
    fn runner_restart_policy_is_always_disabled_for_persistent_and_ephemeral_runners() {
        // Assert the exact arguments consumed by create_runner_on.
        let mut args = Vec::new();
        append_runner_restart_policy(&mut args);
        assert_eq!(args, ["--restart", "no"]);
    }

    #[test]
    fn workload_family_runner_must_have_one_exclusive_matching_label() {
        let id = "wk-0123456789abcdef";
        let label = format!("gitrun-job-{id}");
        assert!(validate_workload_routing_contract(
            &label,
            Some(id),
            None,
            true,
            false,
            false,
            false,
        )
        .is_ok());

        assert!(validate_workload_routing_contract(
            "self-hosted,linux",
            Some(id),
            None,
            true,
            false,
            false,
            false,
        )
        .is_err());
        assert!(validate_workload_routing_contract(
            &label,
            Some(id),
            Some("wk-fedcba9876543210"),
            true,
            false,
            false,
            false,
        )
        .is_err());
        assert!(validate_workload_routing_contract(
            &label,
            Some(id),
            None,
            false,
            false,
            false,
            false,
        )
        .is_err());
    }

    #[test]
    fn dispatch_runner_accepts_only_one_valid_occurrence_route() {
        let id = "wk-0123456789abcdef";
        let family = format!("gitrun-job-{id}");
        let route_id = concat!("0123456789abcdef", "0123456789abcdef");
        let routed = format!("{family},gitrun-route-{route_id}");
        assert!(validate_workload_routing_contract(
            &routed,
            Some(id),
            None,
            true,
            false,
            false,
            false
        )
        .is_ok());

        let duplicate_route = format!("{routed},gitrun-route-{route_id}");
        assert!(validate_workload_routing_contract(
            &duplicate_route,
            Some(id),
            None,
            true,
            false,
            false,
            false
        )
        .is_err());

        let malformed_route = format!("{family},gitrun-route-short");
        assert!(validate_workload_routing_contract(
            &malformed_route,
            Some(id),
            None,
            true,
            false,
            false,
            false
        )
        .is_err());

        let generic_label = format!("{routed},self-hosted");
        assert!(validate_workload_routing_contract(
            &generic_label,
            Some(id),
            None,
            true,
            false,
            false,
            false
        )
        .is_err());
    }

    #[test]
    fn workload_family_routing_rejects_unsupported_backend_and_lifecycle_owners() {
        let id = "wk-0123456789abcdef";
        let label = format!("gitrun-job-{id}");
        assert!(validate_workload_routing_contract(
            &label,
            Some(id),
            None,
            true,
            false,
            false,
            true
        )
        .is_err());
        assert!(validate_workload_routing_contract(
            &label,
            Some(id),
            None,
            true,
            true,
            false,
            false
        )
        .is_err());
        assert!(validate_workload_routing_contract(
            &label,
            Some(id),
            None,
            true,
            false,
            true,
            false
        )
        .is_err());
        assert!(validate_workload_routing_contract(
            "self-hosted",
            None,
            None,
            true,
            false,
            false,
            false
        )
        .is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn melt_exclusions_cover_root_relative_and_dot_prefixed_tar_members() {
        use std::process::Command;

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock must be after Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "gitrun-melt-exclusion-test-{}-{nonce}",
            std::process::id()
        ));
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();

        for directory in [
            "proc",
            "sys",
            "dev",
            "run",
            "etc",
            "var/run",
            "tmp",
            "var/tmp",
            "var/lib/gitrun/shared",
            "home/runner/actions-runner",
            "workspace",
        ] {
            std::fs::create_dir_all(source.join(directory)).unwrap();
        }
        for (relative, contents) in [
            ("proc/process-info", "proc"),
            ("sys/kernel-info", "sys"),
            ("dev/console", "dev"),
            ("run/daemon.pid", "run"),
            ("etc/hosts", "host-config"),
            ("etc/hostname", "host-name"),
            ("etc/resolv.conf", "resolver-config"),
            ("var/run/daemon.pid", "var-run"),
            ("tmp/transient", "tmp"),
            ("var/tmp/transient", "var-tmp"),
            ("var/lib/gitrun/shared/cache-key", "shared-cache"),
            ("home/runner/actions-runner/run.sh", "runner"),
            ("workspace/artifact.txt", "must-transfer"),
        ] {
            std::fs::write(source.join(relative), contents).unwrap();
        }

        for (index, dot_prefix) in [false, true].into_iter().enumerate() {
            let archive = root.join(format!("source-{index}.tar"));
            let mut create = Command::new("tar");
            create.current_dir(&source).arg("-cf").arg(&archive);
            if dot_prefix {
                create.arg(".");
            } else {
                create.args([
                    "proc",
                    "sys",
                    "dev",
                    "run",
                    "etc",
                    "tmp",
                    "var",
                    "home",
                    "workspace",
                ]);
            }
            let created = create
                .output()
                .expect("tar must be installed for this test");
            assert!(
                created.status.success(),
                "creating test archive failed: {}",
                String::from_utf8_lossy(&created.stderr)
            );

            let destination = root.join(format!("destination-{index}"));
            std::fs::create_dir_all(&destination).unwrap();
            let extracted = Command::new("tar")
                .arg("-xpf")
                .arg(&archive)
                .arg("-C")
                .arg(&destination)
                .arg("--no-same-owner")
                .args(MELT_TAR_EXCLUDE_ARGS)
                .output()
                .expect("tar must be installed for this test");
            assert!(
                extracted.status.success(),
                "extracting test archive failed: {}",
                String::from_utf8_lossy(&extracted.stderr)
            );

            assert_eq!(
                std::fs::read_to_string(destination.join("workspace/artifact.txt")).unwrap(),
                "must-transfer"
            );
            for excluded in [
                "proc/process-info",
                "sys/kernel-info",
                "dev/console",
                "run/daemon.pid",
                "etc/hosts",
                "etc/hostname",
                "etc/resolv.conf",
                "var/run/daemon.pid",
                "tmp/transient",
                "var/tmp/transient",
                "var/lib/gitrun/shared/cache-key",
                "home/runner/actions-runner/run.sh",
            ] {
                assert!(
                    !destination.join(excluded).exists(),
                    "protected path {excluded} was extracted (dot_prefix={dot_prefix})"
                );
            }
        }

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn melt_rejects_unprotected_writable_docker_mounts() {
        let safe = serde_json::json!([
            {"Destination": "/tmp", "RW": true},
            {"Destination": "/var/lib/gitrun/shared/cache", "RW": true},
            {"Destination": "/etc/hosts", "RW": false},
        ]);
        assert!(validate_melt_target_mount_inventory("target-id", &safe).is_ok());

        let unsafe_mount = serde_json::json!([
            {"Destination": "/tmp", "RW": true},
            {"Destination": "/workspace/host-data", "RW": true},
        ]);
        let error = validate_melt_target_mount_inventory("target-id", &unsafe_mount)
            .expect_err("unprotected writable mounts must block MELT");
        assert!(error.to_string().contains("/workspace/host-data"));

        let incomplete = serde_json::json!([{"Destination": "/workspace", "Type": "bind"}]);
        assert!(validate_melt_target_mount_inventory("target-id", &incomplete).is_err());
        assert!(validate_melt_target_mount_inventory("target-id", &serde_json::json!({})).is_err());
    }

    #[test]
    #[ignore = "requires a Docker fixture started by scripts/ci/ci-workflow.py"]
    fn supervised_docker_execute_wrappers_enforce_descendant_policy() {
        let container = std::env::var("GITRUN_DOCKER_EXEC_E2E_CONTAINER")
            .expect("CI must provide the Docker E2E container name");
        let seccomp_probe = [
            "/usr/bin/python3",
            "-c",
            concat!(
                "import ctypes, errno, sys\n",
                "libc = ctypes.CDLL(None, use_errno=True)\n",
                "ctypes.set_errno(0); p = libc.prctl(22, 2, 0, 0, 0); pe = ctypes.get_errno()\n",
                "ctypes.set_errno(0); s = libc.syscall(317, 1, 0, 0); se = ctypes.get_errno()\n",
                "sys.exit(0 if (p, pe, s, se) == (-1, errno.EPERM, -1, errno.EPERM) else 1)\n",
            ),
        ];
        let seccomp_output = exec_container_supervised_as_runner(&container, &seccomp_probe)
            .expect("non-streaming seccomp installation probe must run");
        assert!(
            seccomp_output.status.success(),
            "non-streaming Execute allowed seccomp filter installation: {}",
            String::from_utf8_lossy(&seccomp_output.stderr)
        );
        let mut seccomp_stream = Vec::new();
        let seccomp_stream_status = exec_container_stream_supervised_as_runner(
            &container,
            &seccomp_probe,
            |is_stderr, bytes| {
                if is_stderr {
                    seccomp_stream.extend_from_slice(bytes);
                }
            },
        )
        .expect("streaming seccomp installation probe must run");
        assert_eq!(
            seccomp_stream_status,
            0,
            "streaming Execute allowed seccomp filter installation: {}",
            String::from_utf8_lossy(&seccomp_stream)
        );

        let allowed = ["/bin/echo", "gitrun-docker-supervised-ok"];
        let output = exec_container_supervised_as_runner(&container, &allowed)
            .expect("non-streaming supervised Docker Execute must start");
        assert!(
            output.status.success(),
            "non-streaming supervised Execute failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("gitrun-docker-supervised-ok"));

        let mut streamed = Vec::new();
        let stream_status =
            exec_container_stream_supervised_as_runner(&container, &allowed, |is_stderr, bytes| {
                if !is_stderr {
                    streamed.extend_from_slice(bytes);
                }
            })
            .expect("streaming supervised Docker Execute must start");
        assert_eq!(stream_status, 0, "streaming allowed command must succeed");
        assert!(String::from_utf8_lossy(&streamed).contains("gitrun-docker-supervised-ok"));

        let blocked = [
            "/bin/sh",
            "-c",
            "child=/tmp/gitrun-; child=${child}blocked-child; \"$child\"",
        ];
        let blocked_output = exec_container_supervised_as_runner(&container, &blocked)
            .expect("non-streaming blocked Docker Execute must return an exit status");
        assert!(
            !blocked_output.status.success(),
            "non-streaming Execute allowed a blacklisted descendant"
        );
        let marker_check = exec_container_as_runner(
            &container,
            &["/usr/bin/test", "!", "-e", "/tmp/gitrun-blocked-child-ran"],
        )
        .expect("marker check must execute");
        assert!(
            marker_check.status.success(),
            "blacklisted descendant ran during non-streaming Execute"
        );

        let mut blocked_stream = Vec::new();
        let blocked_stream_status =
            exec_container_stream_supervised_as_runner(&container, &blocked, |is_stderr, bytes| {
                if is_stderr {
                    blocked_stream.extend_from_slice(bytes);
                }
            })
            .expect("streaming blocked Docker Execute must return an exit status");
        assert_ne!(
            blocked_stream_status, 0,
            "streaming Execute allowed a blacklisted descendant"
        );
        let marker_check = exec_container_as_runner(
            &container,
            &["/usr/bin/test", "!", "-e", "/tmp/gitrun-blocked-child-ran"],
        )
        .expect("streaming marker check must execute");
        assert!(
            marker_check.status.success(),
            "blacklisted descendant ran during streaming Execute"
        );
    }

    #[test]
    fn workflow_exec_user_is_explicitly_unprivileged() {
        assert_eq!(exec_user_arguments(Some("runner")), ["--user", "runner"]);
        assert!(exec_user_arguments(None).is_empty());
    }

    #[test]
    fn melt_writable_mount_gate_only_allows_excluded_roots() {
        for destination in [
            "/proc",
            "/proc/1",
            "/sys",
            "/dev",
            "/run",
            "/run/gitrun/api.sock",
            "/var/run/docker.sock",
            "/etc/hosts",
            "/etc/hostname",
            "/etc/resolv.conf",
            "/tmp",
            "/tmp/work",
            "/var/tmp",
            "/var/tmp/staging",
            "/var/lib/gitrun/shared",
            "/var/lib/gitrun/shared/cache",
            "/home/runner/actions-runner",
            "/home/runner/actions-runner/_work",
        ] {
            assert!(
                melt_excludes_mount_destination(destination),
                "{destination} should be excluded from MELT archives"
            );
        }
        for destination in [
            "/",
            "/workspace",
            "/workspace/data",
            "/etc",
            "/var/lib/gitrun",
            "/var/lib/gitrun/shared-escape",
            "/tmpish",
            "/home/runner",
            "relative/path",
            "/workspace/../etc",
        ] {
            assert!(
                !melt_excludes_mount_destination(destination),
                "{destination} must not be treated as an excluded mount root"
            );
        }
    }

    #[test]
    fn runner_platform_validation_rejects_windows_and_all_remote_docker_hosts() {
        assert!(validate_runner_platform(&DockerHost::Local, false).is_ok());
        assert!(validate_runner_platform(
            &DockerHost::Remote("tcp://192.168.56.10:2376".into()),
            false
        )
        .is_err());
        assert!(validate_runner_platform(
            &DockerHost::RemoteTls {
                endpoint: "tcp://192.168.56.10:2376".into(),
                cert_dir: "/etc/gitrun/vm-certs".into(),
            },
            false
        )
        .is_err());
        assert!(validate_runner_platform(&DockerHost::Local, true).is_err());
        assert!(validate_runner_platform(
            &DockerHost::RemoteTls {
                endpoint: "tcp://192.168.56.10:2376".into(),
                cert_dir: "/etc/gitrun/vm-certs".into(),
            },
            true
        )
        .is_err());
    }

    #[test]
    fn runner_name_prefix_is_collision_resistant_and_within_github_limit() {
        let first = "foo-bar/baz";
        let second = "foo/bar-baz";
        assert_eq!(sanitize(first, '-'), sanitize(second, '-'));
        assert_ne!(runner_name_prefix(first), runner_name_prefix(second));
        assert_eq!(
            runner_name_prefix("Vider06/Eridania_Site"),
            runner_name_prefix("vider06/eridania_site")
        );

        let maximum_repo = format!("{}/{}", "a".repeat(39), "b".repeat(100));
        // GitHub permits runner names up to 64 characters; uuid_like_suffix
        // is at most 36 ASCII characters, so the prefix must fit in 28.
        assert!(runner_name_prefix(&maximum_repo).len() + 36 <= 64);
        assert!(format!("{}{}", runner_name_prefix(&maximum_repo), "a".repeat(36)).len() <= 64);
    }

    #[test]
    fn disk_backed_runner_home_is_rejected_without_quota_support() {
        assert!(ensure_runner_home_backend_supported(RunnerHomeBackend::Tmpfs).is_ok());
        let error = ensure_runner_home_backend_supported(RunnerHomeBackend::Volume)
            .expect_err("unbounded disk-backed home must fail closed");
        assert!(
            error
                .to_string()
                .contains("do not enforce GITRUN_RUNNER_HOME_SIZE"),
            "{error}"
        );
    }

    #[test]
    fn docker_env_passthrough_keeps_secret_values_out_of_argv() {
        let mut args = vec![
            "run".to_owned(),
            "-e".to_owned(),
            "RUNNER_TOKEN".to_owned(),
            "gitrun-runner:latest".to_owned(),
        ];
        let secrets = vec![
            ("API_TOKEN".to_owned(), "plain-secret".to_owned()),
            (
                "MULTILINE_KEY".to_owned(),
                "first line\nsecond line".to_owned(),
            ),
        ];
        let mut env = vec![("RUNNER_TOKEN".to_owned(), "registration-secret".to_owned())];

        append_env_passthrough_args(&mut args, &secrets, &mut env);

        assert!(args.iter().any(|arg| arg == "API_TOKEN"));
        assert!(args.iter().any(|arg| arg == "MULTILINE_KEY"));
        assert!(!args.iter().any(|arg| arg.contains("plain-secret")));
        assert!(!args.iter().any(|arg| arg.contains("registration-secret")));
        assert!(!args.iter().any(|arg| arg.contains("first line")));
        assert_eq!(
            env[0],
            ("RUNNER_TOKEN".to_owned(), "registration-secret".to_owned())
        );
        assert_eq!(env[1], ("API_TOKEN".to_owned(), "plain-secret".to_owned()));
        assert_eq!(
            env[2],
            (
                "MULTILINE_KEY".to_owned(),
                "first line\nsecond line".to_owned()
            )
        );
    }

    #[test]
    fn secret_environment_rejects_protected_runner_variables() {
        for name in [
            "RUNNER_TOKEN",
            "RUNNER_URL",
            "GITRUN_GSR_COMMAND_POLICY_ENABLED",
            "GITRUN_GSR_ALLOW_UNSAFE_RUNNER",
            "GITRUN_API_SOCKET",
            "GITHUB_TOKEN",
            "GITHUB_WORKSPACE",
            "ACTIONS_RUNTIME_TOKEN",
            "ACTIONS_ID_TOKEN_REQUEST_TOKEN",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_SSH_COMMAND",
            "DOCKER_HOST",
            "DOCKER_CONTEXT",
            "DOCKER_TLS",
            "DOCKER_TLS_VERIFY",
            "DOCKER_CERT_PATH",
            "DOCKER_API_VERSION",
            "DOCKER_DEFAULT_PLATFORM",
            "BUILDKIT_HOST",
            "PYTHONPATH",
            "PYTHONHOME",
            "NODE_OPTIONS",
            "RUBYOPT",
            "PERL5OPT",
            "LD_PRELOAD",
            "LD_AUDIT",
            "LD_DEBUG",
            "LD_ORIGIN_PATH",
            "SHELLOPTS",
            "BASHOPTS",
            "GLIBC_TUNABLES",
            "GCONV_PATH",
            "LOCPATH",
            "NLSPATH",
            "MALLOC_TRACE",
        ] {
            assert!(
                validate_secret_env(&[(name.into(), "value".into())]).is_err(),
                "{name} must not be overridden by a vault secret"
            );
        }
        assert!(validate_secret_env(&[("DEPLOY_KEY".into(), "secret".into())]).is_ok());
        assert!(validate_secret_env(&[("DEPLOY_KEY".into(), "bad\0value".into())]).is_err());
    }

    #[test]
    fn trusted_docker_endpoint_overrides_untrusted_process_environment() {
        let mut command = Command::new("/usr/bin/docker");
        command
            .env("DOCKER_HOST", "tcp://attacker.invalid:2375")
            .env("DOCKER_CONTEXT", "attacker-context")
            .env("DOCKER_TLS", "0")
            .env("DOCKER_TLS_VERIFY", "0")
            .env("DOCKER_CERT_PATH", "/tmp/attacker-certs");

        apply_docker_host_environment(&mut command, &DockerHost::Local);
        let env: HashMap<_, _> = command
            .get_envs()
            .map(|(name, value)| {
                (
                    name.to_string_lossy().into_owned(),
                    value.map(|value| value.to_string_lossy().into_owned()),
                )
            })
            .collect();

        assert_eq!(
            env.get("DOCKER_HOST").and_then(Option::as_deref),
            Some("unix:///var/run/docker.sock")
        );
        for name in [
            "DOCKER_CONTEXT",
            "DOCKER_TLS",
            "DOCKER_TLS_VERIFY",
            "DOCKER_CERT_PATH",
        ] {
            assert_eq!(env.get(name), Some(&None), "{name} must be removed");
        }

        let mut remote_tls = Command::new("/usr/bin/docker");
        remote_tls.env("DOCKER_HOST", "tcp://attacker.invalid:2375");
        apply_docker_host_environment(
            &mut remote_tls,
            &DockerHost::RemoteTls {
                endpoint: "tcp://trusted.example:2376".into(),
                cert_dir: "/etc/gitrun/docker-certs".into(),
            },
        );
        let env: HashMap<_, _> = remote_tls
            .get_envs()
            .map(|(name, value)| {
                (
                    name.to_string_lossy().into_owned(),
                    value.map(|value| value.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert_eq!(
            env.get("DOCKER_HOST").and_then(Option::as_deref),
            Some("tcp://trusted.example:2376")
        );
        assert_eq!(
            env.get("DOCKER_TLS_VERIFY").and_then(Option::as_deref),
            Some("1")
        );
        assert_eq!(
            env.get("DOCKER_CERT_PATH").and_then(Option::as_deref),
            Some("/etc/gitrun/docker-certs")
        );
    }

    #[test]
    fn docker_output_capture_is_bounded_and_continues_draining() {
        let input = vec![b'x'; MAX_DOCKER_OUTPUT_BYTES + 1024];
        let output = read_bounded_output(std::io::Cursor::new(input)).unwrap();
        assert!(output.len() <= MAX_DOCKER_OUTPUT_BYTES + 64);
        assert!(output.ends_with(b"[Docker output truncated at 8 MiB]"));
        assert!(output_was_truncated(&output));
        assert!(!output_was_truncated(b"complete output"));
    }

    #[test]
    fn sanitize_keeps_safe_characters() {
        assert_eq!(
            sanitize("owner/repo.name_v1-2", '_'),
            "owner_repo.name_v1-2"
        );
    }

    #[test]
    fn shared_cache_volume_falls_back_to_default_on_blank() {
        assert_eq!(
            shared_cache_volume(Some("   ")),
            SHARED_CACHE_VOLUME_DEFAULT
        );
        assert_eq!(shared_cache_volume(None), SHARED_CACHE_VOLUME_DEFAULT);
    }

    #[test]
    fn shared_cache_volume_respects_override() {
        assert_eq!(shared_cache_volume(Some("custom-vol")), "custom-vol");
    }

    #[test]
    fn ensure_label_does_not_duplicate() {
        assert_eq!(
            ensure_label("self-hosted,gitrun-ci", "gitrun-ci"),
            "self-hosted,gitrun-ci"
        );
    }

    #[test]
    fn ensure_label_appends_when_missing() {
        assert_eq!(
            ensure_label("self-hosted,Linux", "gitrun-ci"),
            "self-hosted,Linux,gitrun-ci"
        );
    }

    #[test]
    fn default_seccomp_profile_uses_docker_builtin_without_named_path() {
        let mut args = vec!["run".to_owned()];
        append_seccomp_profile_args(&mut args, "default");
        append_seccomp_profile_args(&mut args, "Default");
        assert_eq!(args, vec!["run"]);
    }

    #[test]
    fn explicit_seccomp_profile_path_is_forwarded_to_docker() {
        let mut args = Vec::new();
        append_seccomp_profile_args(&mut args, "/etc/gitrun/seccomp/runner.json");
        assert_eq!(
            args,
            vec![
                "--security-opt".to_owned(),
                "seccomp=/etc/gitrun/seccomp/runner.json".to_owned()
            ]
        );
    }

    #[test]
    fn docker_socket_hardening_args_drop_all_then_add_back_only_safe_caps() {
        let args = docker_socket_hardening_args();
        assert!(args.windows(2).any(|w| w == ["--cap-drop", "ALL"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["--security-opt", "no-new-privileges"]));
        // The GSR supervisor needs SYS_PTRACE; the unprivileged Actions
        // runner child drops its capability set before any job code runs.
        assert!(args.iter().any(|a| a == "SYS_PTRACE"));
        assert!(!args.iter().any(|a| a == "SYS_ADMIN" || a == "NET_RAW"));
    }

    #[test]
    fn gsr_supervisor_keeps_ptrace_when_optional_hardening_is_disabled() {
        let args = gsr_supervisor_capability_args();
        assert_eq!(args, vec!["--cap-add", "SYS_PTRACE"]);
    }

    #[test]
    fn container_label_format_emits_valid_docker_go_template() {
        assert_eq!(
            container_label_format("gitrun.dock_target"),
            r#"{{index .Config.Labels "gitrun.dock_target"}}"#
        );
    }

    #[test]
    fn docker_cpu_and_memory_parsers_handle_bounded_values() {
        assert_eq!(parse_docker_percent("175.00%"), Some(1.75));
        assert_eq!(parse_docker_percent("0.00%"), Some(0.0));
        assert_eq!(parse_docker_bytes("512MiB"), Some(512 * 1024 * 1024));
        assert_eq!(parse_docker_bytes("1.25GiB"), Some(1_342_177_280));
        assert_eq!(
            cgroup_v2_relative_path("/system.slice/docker-abc.scope").unwrap(),
            PathBuf::from("system.slice/docker-abc.scope")
        );
    }

    #[test]
    fn docker_resource_parsers_reject_malformed_or_unsafe_values() {
        assert_eq!(parse_docker_percent("n/a"), None);
        assert_eq!(parse_docker_percent("30000%"), None);
        assert_eq!(parse_docker_bytes("-1GiB"), None);
        assert_eq!(parse_docker_bytes("NaNGiB"), None);
        assert!(cgroup_v2_relative_path("/../../etc").is_err());
        assert!(cgroup_v2_relative_path("/a/../b").is_err());
        assert!(cgroup_v2_relative_path("/").is_err());
    }

    #[test]
    fn parse_top_output_skips_header_and_blank_lines() {
        let raw = "COMMAND\ncargo build --release\nsh -c echo hi\n\n";
        assert_eq!(
            parse_top_output(raw),
            vec!["cargo build --release", "sh -c echo hi"]
        );
    }

    #[test]
    fn parse_top_output_on_header_only_is_empty() {
        assert_eq!(parse_top_output("COMMAND\n"), Vec::<String>::new());
    }

    #[test]
    fn parse_top_output_without_header_keeps_first_line() {
        let raw = "cargo build --release\nsh -c echo hi\n";
        assert_eq!(
            parse_top_output(raw),
            vec!["cargo build --release", "sh -c echo hi"]
        );
    }

    #[test]
    fn missing_network_error_matches_only_the_configured_network() {
        assert!(missing_network_error(
            "Error response from daemon: network gitrun-runner not found",
            "gitrun-runner"
        ));
        assert!(missing_network_error(
            "network GitRun-Runner does not exist",
            "gitrun-runner"
        ));
        assert!(!missing_network_error(
            "network unrelated not found",
            "gitrun-runner"
        ));
        assert!(!missing_network_error(
            "permission denied while connecting to Docker",
            "gitrun-runner"
        ));
    }

    #[test]
    fn network_inspect_recognizes_the_named_missing_network() {
        assert!(missing_network_inspect_error(
            "Error response from daemon: network gitrun-runner not found",
            "gitrun-runner"
        ));
        assert!(missing_network_inspect_error(
            "network gitrun-runner does not exist",
            "gitrun-runner"
        ));
        assert!(missing_network_inspect_error(
            "network not found",
            "gitrun-runner"
        ));
        assert!(missing_network_inspect_error(
            "Error response from daemon: no such network gitrun-runner",
            "gitrun-runner"
        ));
        assert!(missing_network_inspect_error(
            "Error response from daemon: no such network: gitrun-runner",
            "gitrun-runner"
        ));
        assert!(!missing_network_inspect_error(
            "network unrelated not found",
            "gitrun-runner"
        ));
        assert!(!missing_network_inspect_error(
            "permission denied while connecting to Docker",
            "gitrun-runner"
        ));
    }

    #[test]
    fn runner_network_rejects_bridge_with_inter_container_connectivity() {
        assert!(
            validate_runner_network_metadata("gitrun-runner", "bridge|true|true", true,)
                .unwrap_err()
                .contains("enable_icc=false")
        );
        assert!(
            validate_runner_network_metadata("gitrun-runner", "bridge|true|<no value>", true,)
                .is_err()
        );
    }

    #[test]
    fn runner_network_accepts_managed_bridge_with_icc_disabled() {
        assert!(
            validate_runner_network_metadata("gitrun-runner", "bridge|true|false", true,).is_ok()
        );
        assert!(validate_runner_network_metadata("gitrun-runner", "bridge|true", false,).is_ok());
    }

    #[test]
    fn runner_network_rejects_unmanaged_or_non_bridge_networks() {
        assert!(
            validate_runner_network_metadata("gitrun-runner", "bridge|false|false", true,)
                .unwrap_err()
                .contains("GitRun-managed bridge")
        );
        assert!(
            validate_runner_network_metadata("gitrun-runner", "host|true|false", true,).is_err()
        );
    }

    #[test]
    fn dock_only_control_mount_must_be_exact_and_read_only() {
        assert!(
            validate_control_volume_attachment("runner-control", "runner-control|false").is_ok()
        );
        assert!(validate_control_volume_attachment("runner-control", "").is_err());
        assert!(
            validate_control_volume_attachment("runner-control", "runner-control|true")
                .unwrap_err()
                .contains("read-only")
        );
        assert!(
            validate_control_volume_attachment("runner-control", "other-control|false").is_err()
        );
        assert!(validate_control_volume_attachment("runner-control", "runner-control").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn dock_only_marker_is_atomically_written_and_removed_from_control_volume() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "gitrun-dock-control-test-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        let uid = std::fs::metadata(&directory).unwrap().uid();

        set_dock_only_marker_in_volume(&directory, true, uid).unwrap();
        let marker = directory.join("dock-only");
        assert_eq!(std::fs::read(&marker).unwrap(), b"GitRun dock-only v1\n");
        let metadata = std::fs::symlink_metadata(&marker).unwrap();
        assert!(metadata.is_file());
        assert_eq!(metadata.nlink(), 1);
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);

        set_dock_only_marker_in_volume(&directory, false, uid).unwrap();
        assert!(std::fs::symlink_metadata(&marker).is_err());
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn dock_only_marker_rejects_symlink_and_hardlink_entries() {
        use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "gitrun-dock-control-unsafe-test-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        let uid = std::fs::metadata(&directory).unwrap().uid();
        let outside = directory.with_extension("outside");
        std::fs::write(&outside, b"do not replace").unwrap();
        symlink(&outside, directory.join("dock-only")).unwrap();
        assert!(set_dock_only_marker_in_volume(&directory, true, uid).is_err());
        std::fs::remove_file(directory.join("dock-only")).unwrap();

        std::fs::write(directory.join("dock-only"), b"marker").unwrap();
        let hardlink = directory.with_extension("hardlink");
        std::fs::hard_link(directory.join("dock-only"), &hardlink).unwrap();
        assert!(set_dock_only_marker_in_volume(&directory, false, uid).is_err());
        std::fs::remove_file(hardlink).unwrap();
        std::fs::remove_dir_all(&directory).unwrap();
        std::fs::remove_file(outside).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn runner_control_volume_is_secured_before_mounting() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "gitrun-control-volume-test-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).unwrap();
        let uid = std::fs::metadata(&directory).unwrap().uid();

        secure_control_volume_directory(&directory, uid).unwrap();
        let metadata = std::fs::symlink_metadata(&directory).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
        assert_eq!(metadata.uid(), uid);

        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn control_volume_mount_is_read_only_and_uses_its_own_named_volume() {
        assert_eq!(
            control_volume_mount_argument("runner-abc"),
            "type=volume,source=runner-abc-control,target=/var/lib/gitrun/control,readonly"
        );
    }

    #[test]
    fn control_volume_name_is_deterministic_and_separate_from_runner_home() {
        assert_eq!(control_volume_name("runner-abc"), "runner-abc-control");
        assert_ne!(
            control_volume_name("runner-abc"),
            home_volume_name("runner-abc")
        );
    }

    #[test]
    fn cache_path_key_is_collision_free_for_sanitization_collisions() {
        assert_ne!(cache_path_key("a_b/c"), cache_path_key("a/b_c"));
        assert_eq!(cache_path_key("owner/repo"), "6f776e65722f7265706f");
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn host_process_cgroup_without_container_id_is_not_a_runner_container() {
        assert_eq!(
            container_id_from_cgroup("0::/user.slice/user-1000.slice/session-42.scope"),
            None
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cgroup_parser_rejects_unrelated_hex_text_and_accepts_docker_scope() {
        let id = "0123456789abcdef".repeat(4);
        assert_eq!(
            container_id_from_cgroup(&format!("0::/user.slice/session-{id}-scope")),
            None
        );
        assert_eq!(
            container_id_from_cgroup(&format!("0::/system.slice/docker-{id}.scope")).as_deref(),
            Some(id.as_str())
        );
    }

    #[test]
    fn resource_cgroup_must_match_the_immutable_container_id() {
        let expected = "0123456789abcdef".repeat(4);
        assert!(ensure_cgroup_matches_container_id(
            &format!("0::/system.slice/docker-{expected}.scope"),
            &expected,
        )
        .is_ok());
        assert!(
            ensure_cgroup_matches_container_id(&format!("0::/docker/{expected}"), &expected,)
                .is_ok()
        );
        assert!(ensure_cgroup_matches_container_id(
            &format!("0::/system.slice/cri-containerd-{expected}.scope"),
            &expected,
        )
        .is_ok());

        let other = "fedcba9876543210".repeat(4);
        assert!(ensure_cgroup_matches_container_id(
            &format!("0::/system.slice/docker-{other}.scope"),
            &expected,
        )
        .is_err());
        assert!(ensure_cgroup_matches_container_id(
            "0::/user.slice/user-1000.slice/session-42.scope",
            &expected,
        )
        .is_err());
        assert!(ensure_cgroup_matches_container_id(
            &format!("0::/system.slice/docker-{expected}.scope"),
            "truncated-container-id",
        )
        .is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn docker_cgroup_parser_extracts_only_full_container_id() {
        let id = "0123456789abcdef".repeat(4);
        let cgroup = format!("0::/system.slice/docker-{id}.scope");
        assert_eq!(
            container_id_from_cgroup(&cgroup).as_deref(),
            Some(id.as_str())
        );
    }
}

#[cfg(kani)]
mod kani_verification {
    use super::{
        valid_prewarm_workload_id, valid_workload_routing_byte, valid_workload_routing_id,
    };

    #[kani::proof]
    fn workload_routing_byte_alphabet_is_exact() {
        let byte: u8 = kani::any();
        assert_eq!(
            valid_workload_routing_byte(byte),
            matches!(byte, b'0'..=b'9' | b'a'..=b'f')
        );
    }

    #[kani::proof]
    fn workload_routing_id_requires_canonical_prefix_length_and_hex_case() {
        assert!(valid_workload_routing_id("wk-0123456789abcdef"));
        assert!(valid_prewarm_workload_id("wk-0123456789abcdef"));
        assert!(!valid_workload_routing_id("wk-0123456789abcde"));
        assert!(!valid_workload_routing_id("wk-0123456789abcdef0"));
        assert!(!valid_workload_routing_id("wk-0123456789abcdeG"));
        assert!(!valid_workload_routing_id("WK-0123456789abcdef"));
    }
}

#[cfg(verus)]
mod verus_verification {
    use super::valid_workload_routing_byte;
    use vstd::prelude::*;

    verus! {
        pub(super) open spec fn valid_workload_routing_byte_spec(byte: u8) -> bool {
            (byte >= b'0' && byte <= b'9')
                || (byte >= b'a' && byte <= b'f')
        }

        pub(super) open spec fn valid_workload_routing_id_bytes_spec(bytes: Seq<u8>) -> bool {
            bytes.len() == 19
                && bytes[0] == b'w'
                && bytes[1] == b'k'
                && bytes[2] == b'-'
                && valid_workload_routing_byte_spec(bytes[3])
                && valid_workload_routing_byte_spec(bytes[4])
                && valid_workload_routing_byte_spec(bytes[5])
                && valid_workload_routing_byte_spec(bytes[6])
                && valid_workload_routing_byte_spec(bytes[7])
                && valid_workload_routing_byte_spec(bytes[8])
                && valid_workload_routing_byte_spec(bytes[9])
                && valid_workload_routing_byte_spec(bytes[10])
                && valid_workload_routing_byte_spec(bytes[11])
                && valid_workload_routing_byte_spec(bytes[12])
                && valid_workload_routing_byte_spec(bytes[13])
                && valid_workload_routing_byte_spec(bytes[14])
                && valid_workload_routing_byte_spec(bytes[15])
                && valid_workload_routing_byte_spec(bytes[16])
                && valid_workload_routing_byte_spec(bytes[17])
                && valid_workload_routing_byte_spec(bytes[18])
        }

        proof fn workload_routing_byte_alphabet_is_exact(byte: u8)
            ensures
                valid_workload_routing_byte(byte)
                    == matches!(byte, b'0'..=b'9' | b'a'..=b'f'),
        {
        }

        // Use explicit Seq literals: byte-array views are opaque to the prover,
        // so indexing a byte-string literal does not expose its concrete bytes.
        proof fn workload_routing_id_requires_canonical_prefix_length_and_hex_case() {
            assert(valid_workload_routing_id_bytes_spec(seq![
                b'w', b'k', b'-', b'0', b'1', b'2', b'3', b'4', b'5', b'6',
                b'7', b'8', b'9', b'a', b'b', b'c', b'd', b'e', b'f',
            ]));
            assert(!valid_workload_routing_id_bytes_spec(seq![
                b'w', b'k', b'-', b'0', b'1', b'2', b'3', b'4', b'5', b'6',
                b'7', b'8', b'9', b'a', b'b', b'c', b'd', b'e',
            ]));
            assert(!valid_workload_routing_id_bytes_spec(seq![
                b'w', b'k', b'-', b'0', b'1', b'2', b'3', b'4', b'5', b'6',
                b'7', b'8', b'9', b'a', b'b', b'c', b'd', b'e', b'f', b'0',
            ]));
            assert(!valid_workload_routing_id_bytes_spec(seq![
                b'w', b'k', b'-', b'0', b'1', b'2', b'3', b'4', b'5', b'6',
                b'7', b'8', b'9', b'a', b'b', b'c', b'd', b'e', b'G',
            ]));
            assert(!valid_workload_routing_id_bytes_spec(seq![
                b'W', b'K', b'-', b'0', b'1', b'2', b'3', b'4', b'5', b'6',
                b'7', b'8', b'9', b'a', b'b', b'c', b'd', b'e', b'f',
            ]));
        }
    }
}

#[cfg(kani)]
fn main() {}

#[cfg(verus)]
fn main() {}
