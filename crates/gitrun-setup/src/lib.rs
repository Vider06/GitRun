#[allow(unused_imports)]
use vstd::prelude::*;

#[cfg(not(any(kani, verus)))]
use gitrun_core::{settings::SettingsPolicyLock, Config, GitRunSettings};
#[cfg(not(any(kani, verus)))]
use sha2::{Digest, Sha256};
#[cfg(not(any(kani, verus)))]
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
#[cfg(not(any(kani, verus)))]
use thiserror::Error;

mod resources;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub struct DependencyStatus {
    pub name: &'static str,
    pub available: bool,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub struct SetupReport {
    pub dependencies: Vec<DependencyStatus>,
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
    pub log_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub enum BootstrapAuth {
    Pat(String),
    GitHubApp {
        app_id: String,
        installation_id: String,
        private_key_path: String,
    },
}

/// Secure a user-supplied GitHub App PEM before any privileged setup process
/// receives its path. Open without following symlinks, validate the opened
/// inode, enforce a bounded regular file, and apply mode 0600 through the
/// already-open descriptor to avoid chmod/path substitution races.
#[cfg(not(any(kani, verus)))]
pub fn secure_github_app_private_key(path: &Path) -> Result<(PathBuf, String), SetupError> {
    let effective_uid = unsafe { libc::geteuid() };
    let expected_uid = if effective_uid == 0 {
        std::env::var("PKEXEC_UID")
            .or_else(|_| std::env::var("SUDO_UID"))
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(0)
    } else {
        effective_uid
    };
    secure_github_app_private_key_for_uid(path, expected_uid)
}

#[cfg(not(any(kani, verus)))]
fn trusted_saved_key_owner_uid(path: &Path) -> Result<u32, SetupError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.nlink() != 1 {
        return Err(SetupError::Command(
            "saved GitHub App private key must be a regular, single-link, non-symlink file".into(),
        ));
    }
    let uid = metadata.uid();
    if uid == 0 {
        return Ok(0);
    }

    // The path comes from the root-owned saved GitRun configuration. When a
    // systemd-run reinstall has no PKEXEC_UID/SUDO_UID, recover the original
    // desktop identity from the passwd home that contains this key.
    let passwd = fs::read_to_string("/etc/passwd")?;
    let home = passwd
        .lines()
        .find_map(|line| {
            let fields = line.split(':').collect::<Vec<_>>();
            (fields.len() >= 7 && fields[2].parse::<u32>().ok() == Some(uid))
                .then(|| PathBuf::from(fields[5]))
        })
        .ok_or_else(|| {
            SetupError::Command(
                "cannot resolve the saved GitHub App key owner to a local account".into(),
            )
        })?;
    let home_metadata = fs::symlink_metadata(&home)?;
    if home_metadata.file_type().is_symlink()
        || !home_metadata.is_dir()
        || home_metadata.uid() != uid
        || home_metadata.permissions().mode() & 0o022 != 0
    {
        return Err(SetupError::Command(
            "saved GitHub App key owner's home directory is not trusted".into(),
        ));
    }
    let canonical_home = fs::canonicalize(&home)?;
    let canonical_key = fs::canonicalize(path)?;
    if !canonical_key.starts_with(&canonical_home) {
        return Err(SetupError::Command(
            "saved GitHub App private key is outside its recorded owner's home directory".into(),
        ));
    }
    Ok(uid)
}

#[cfg(not(any(kani, verus)))]
fn secure_github_app_private_key_for_uid(
    path: &Path,
    expected_uid: u32,
) -> Result<(PathBuf, String), SetupError> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

    let selected = fs::symlink_metadata(path)?;
    if selected.file_type().is_symlink() || !selected.is_file() {
        return Err(SetupError::Command(
            "GitHub App private key must be a regular, non-symlink file".into(),
        ));
    }
    let canonical = fs::canonicalize(path)?;
    if canonical
        .to_string_lossy()
        .chars()
        .any(|character| character == '\n' || character == '\r')
    {
        return Err(SetupError::Command(
            "canonical GitHub App private key path must not contain newlines".into(),
        ));
    }
    let canonical_before = fs::symlink_metadata(&canonical)?;
    if canonical_before.file_type().is_symlink() || !canonical_before.is_file() {
        return Err(SetupError::Command(
            "canonical GitHub App private key must be a regular, non-symlink file".into(),
        ));
    }

    let mut options = fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    let file = options.open(&canonical).map_err(|error| {
        SetupError::Command(format!(
            "unable to safely open GitHub App private key {}: {error}",
            canonical.display()
        ))
    })?;
    let before = file.metadata()?;
    if before.dev() != canonical_before.dev() || before.ino() != canonical_before.ino() {
        return Err(SetupError::Command(
            "GitHub App private key changed during canonical path validation".into(),
        ));
    }
    if before.uid() != expected_uid {
        return Err(SetupError::Command(
            "GitHub App private key must be owned by the trusted requesting user".into(),
        ));
    }
    if !before.is_file() || before.nlink() != 1 || before.len() > 1024 * 1024 {
        return Err(SetupError::Command(
            "GitHub App private key must be a bounded, single-link regular file".into(),
        ));
    }

    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    let after = file.metadata()?;
    if !after.is_file() || after.permissions().mode() & 0o777 != 0o600 {
        return Err(SetupError::Command(
            "GitHub App private key could not be secured to mode 0600".into(),
        ));
    }
    let path_metadata = fs::symlink_metadata(&canonical)?;
    if path_metadata.file_type().is_symlink()
        || !path_metadata.is_file()
        || path_metadata.dev() != after.dev()
        || path_metadata.ino() != after.ino()
    {
        return Err(SetupError::Command(
            "GitHub App private key path changed while it was being secured".into(),
        ));
    }

    let mut key = String::new();
    file.take((1024 * 1024 + 1) as u64)
        .read_to_string(&mut key)?;
    if key.len() > 1024 * 1024 {
        return Err(SetupError::Command(
            "GitHub App private key exceeds the 1 MiB safety limit".into(),
        ));
    }
    Ok((canonical, key))
}

/// Verify that the selected GitHub credentials can access a repository.
/// Both interactive setup frontends call this same check before elevation.
#[cfg(not(any(kani, verus)))]
pub fn verify_github_repository_access(
    auth: &gitrun_core::GitHubAuth,
    repository: &str,
) -> Result<(), SetupError> {
    let mut parts = repository.split('/');
    let owner = parts.next().unwrap_or_default();
    let name = parts.next().unwrap_or_default();
    if owner.is_empty()
        || name.is_empty()
        || parts.next().is_some()
        || owner
            .chars()
            .any(|character| matches!(character, '?' | '#' | '%'))
        || name
            .chars()
            .any(|character| matches!(character, '?' | '#' | '%'))
    {
        return Err(SetupError::InvalidRepository(repository.to_owned()));
    }

    let token = auth
        .bearer_token()
        .map_err(|error| SetupError::Command(format!("GitHub authentication failed: {error}")))?;
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|error| SetupError::Command(format!("unable to create GitHub client: {error}")))?;
    let response = client
        .get(format!("https://api.github.com/repos/{owner}/{name}"))
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", format!("Bearer {token}"))
        .header("X-GitHub-Api-Version", "2026-03-10")
        .header("User-Agent", concat!("GitRun/", env!("CARGO_PKG_VERSION")))
        .send()
        .map_err(|error| SetupError::Command(format!("GitHub repository check failed: {error}")))?;

    match response.status() {
        reqwest::StatusCode::OK => Ok(()),
        reqwest::StatusCode::UNAUTHORIZED => Err(SetupError::Command(
            "GitHub rejected the configured credentials (401 Unauthorized).".into(),
        )),
        reqwest::StatusCode::FORBIDDEN => Err(SetupError::Command(
            "GitHub denied access or rate-limited the request (403 Forbidden).".into(),
        )),
        reqwest::StatusCode::NOT_FOUND => Err(SetupError::Command(format!(
            "repository {repository} was not found or the configured authentication cannot access it."
        ))),
        status => Err(SetupError::Command(format!(
            "GitHub returned HTTP {} while checking {repository}.",
            status.as_u16()
        ))),
    }
}

/// Convert the setup payload to the same authenticated API client used by the
/// terminal setup, securely reopening App PEMs without following symlinks.
#[cfg(not(any(kani, verus)))]
pub fn verify_bootstrap_repository_access(
    auth: &BootstrapAuth,
    repository: &str,
) -> Result<(), SetupError> {
    let auth = match auth {
        BootstrapAuth::Pat(token) => gitrun_core::GitHubAuth::Pat(token.clone()),
        BootstrapAuth::GitHubApp {
            app_id,
            installation_id,
            private_key_path,
        } => {
            let (_path, key) = secure_github_app_private_key(Path::new(private_key_path))?;
            let app = gitrun_core::AppAuth::new(
                app_id,
                installation_id,
                &key,
                std::time::Duration::from_secs(5),
                std::time::Duration::from_secs(20),
            )
            .map_err(|error| {
                SetupError::Command(format!("invalid GitHub App authentication data: {error}"))
            })?;
            gitrun_core::GitHubAuth::App(app)
        }
    };
    verify_github_repository_access(&auth, repository)
}

#[derive(Debug, Error)]
#[cfg(not(any(kani, verus)))]
pub enum SetupError {
    #[error("failed to create setup directory: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid GitRun configuration: {0}")]
    Config(#[from] gitrun_core::ConfigError),
    #[error("configuration directory must not be a file: {0}")]
    InvalidConfigDir(PathBuf),
    #[error("state/log directories must not be files")]
    InvalidRuntimeDir,
    #[error("invalid installation binary: {0}")]
    InvalidInstallBinary(String),
    #[error("setup requires root privileges")]
    NotRoot,
    #[error("unsupported platform: GitRun's bundled installer currently targets Linux")]
    UnsupportedPlatform,
    #[error("missing required command: {0}")]
    MissingCommand(String),
    #[error("command failed: {0}")]
    Command(String),
    #[error("invalid setup repository: {0}")]
    InvalidRepository(String),
}

#[cfg(not(any(kani, verus)))]
pub fn check_dependencies() -> Vec<DependencyStatus> {
    vec![
        command_status("docker", &["--version"]),
        docker_daemon_status(),
        compose_status(),
        command_status("git", &["--version"]),
    ]
}

#[cfg(not(any(kani, verus)))]
pub fn prepare_directories(
    config: &Config,
    config_dir: impl Into<PathBuf>,
) -> Result<SetupReport, SetupError> {
    config.validate()?;
    let config_dir = config_dir.into();
    if config_dir.exists() && !config_dir.is_dir() {
        return Err(SetupError::InvalidConfigDir(config_dir));
    }

    let state_dir = PathBuf::from(&config.state_dir);
    let log_dir = PathBuf::from(&config.log_dir);
    ensure_directory(&config_dir, 0o700)?;
    // This directory contains privileged registry and lease entries. Keep
    // it searchable for the desktop user's explicitly-owned settings/vault
    // children, but never writable by that user.
    ensure_directory(&state_dir, 0o755)?;
    ensure_directory(&log_dir, 0o750)?;

    let settings_path = GitRunSettings::path_for_state_dir(&state_dir);
    if !settings_path.exists() {
        GitRunSettings::default()
            .save(&settings_path)
            .map_err(|error| SetupError::Io(std::io::Error::other(error.to_string())))?;
    }

    Ok(SetupReport {
        dependencies: check_dependencies(),
        config_dir,
        state_dir,
        log_dir,
    })
}

/// Prepare the persistent host directories shared by bootstrap and native
/// service-manager integration tests. Package-owned payloads such as
/// /usr/share/gitrun/version.txt are installed by the package.
#[cfg(not(any(kani, verus)))]
pub fn prepare_system_directories(owner_uid: Option<u32>) -> Result<(), SetupError> {
    setup_diagnostic("prepare_system_directories", None);
    let config_dir = Path::new("/etc/gitrun");
    let state_dir = Path::new("/var/lib/gitrun");
    let log_dir = Path::new("/var/log/gitrun");
    let cache_dir = Path::new("/var/cache/gitrun");
    let install_root = Path::new("/opt/gitrun");
    ensure_directory(config_dir, 0o755)?;
    repair_system_runtime_directory(state_dir, owner_uid)?;
    ensure_directory(log_dir, 0o750)?;
    ensure_directory(cache_dir, 0o750)?;
    ensure_directory(install_root, 0o755)?;
    ensure_directory(&state_dir.join("vault"), 0o700)?;
    let settings_path = GitRunSettings::path_for_state_dir(state_dir);
    if !settings_path.exists() {
        GitRunSettings::default()
            .save(&settings_path)
            .map_err(|error| SetupError::Io(std::io::Error::other(error.to_string())))?;
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
pub fn config_file_path(config_dir: &Path) -> PathBuf {
    config_dir.join("gitrun.env")
}

#[cfg(not(any(kani, verus)))]
pub const SETUP_FLAG_PATH: &str = "/etc/gitrun/setup.flag";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub enum InstallationState {
    FirstRun,
    Incomplete,
    Complete,
}

#[cfg(not(any(kani, verus)))]
pub fn installation_state() -> InstallationState {
    let config_present = Path::new("/etc/gitrun/gitrun.env").is_file();
    let flag_valid = setup_flag_is_valid();

    match (config_present, flag_valid) {
        (false, false) => InstallationState::FirstRun,
        (true, true) => InstallationState::Complete,
        _ => InstallationState::Incomplete,
    }
}

#[cfg(not(any(kani, verus)))]
pub fn setup_flag_path() -> PathBuf {
    PathBuf::from(SETUP_FLAG_PATH)
}

#[cfg(not(any(kani, verus)))]
pub fn setup_flag_is_valid() -> bool {
    let path = setup_flag_path();
    let Ok(metadata) = fs::symlink_metadata(&path) else {
        return false;
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return false;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.uid() != 0 || (metadata.permissions().mode() & 0o777) != 0o600 {
            return false;
        }

        // The desktop recovery UI is unprivileged by design. A root-owned
        // 0600 flag inside a root-owned, non-writable /etc/gitrun directory is
        // not invalid merely because the UI cannot read its nonce.
        let Some(parent) = path.parent() else {
            return false;
        };
        let Ok(parent_metadata) = fs::symlink_metadata(parent) else {
            return false;
        };
        if parent_metadata.file_type().is_symlink()
            || !parent_metadata.is_dir()
            || parent_metadata.uid() != 0
            || parent_metadata.permissions().mode() & 0o022 != 0
        {
            return false;
        }
    }

    setup_flag_contents_are_valid(fs::read_to_string(path))
}

#[cfg(not(any(kani, verus)))]
fn setup_flag_contents_are_valid(content: Result<String, std::io::Error>) -> bool {
    match content {
        Ok(content) => parse_setup_flag(&content),
        // Metadata and parent ownership have already established that an
        // unprivileged reader is looking at a trusted root-only flag. Its
        // nonce is verified by root-run setup/startup paths.
        Err(error) if cfg!(unix) && error.kind() == std::io::ErrorKind::PermissionDenied => true,
        Err(_) => false,
    }
}

/// Returns whether `byte` is an ASCII hexadecimal digit.
#[cfg(not(verus))]
pub fn setup_nonce_byte_is_hex(byte: u8) -> bool {
    byte.is_ascii_hexdigit()
}

#[cfg(verus)]
verus! {
    pub open spec fn setup_nonce_byte_is_hex_spec(byte: u8) -> bool {
        (byte >= b'0' && byte <= b'9')
            || (byte >= b'a' && byte <= b'f')
            || (byte >= b'A' && byte <= b'F')
    }
}

#[cfg(verus)]
#[verus_spec(returns setup_nonce_byte_is_hex_spec(byte))]
pub fn setup_nonce_byte_is_hex(byte: u8) -> bool {
    (byte >= b'0' && byte <= b'9')
        || (byte >= b'a' && byte <= b'f')
        || (byte >= b'A' && byte <= b'F')
}

fn setup_nonce_is_valid(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(setup_nonce_byte_is_hex)
}

fn parse_setup_flag(content: &str) -> bool {
    let Some(value) = content.trim().strip_prefix("GITRUN_SETUP_COMPLETE=") else {
        return false;
    };
    setup_nonce_is_valid(value)
}

#[cfg(not(any(kani, verus)))]
fn generate_setup_nonce() -> Result<String, SetupError> {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    let mut random = fs::File::open("/dev/urandom")?;
    random.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(not(any(kani, verus)))]
fn write_setup_flag() -> Result<(), SetupError> {
    let nonce = generate_setup_nonce()?;
    let content = format!("GITRUN_SETUP_COMPLETE={nonce}\n");
    write_resource(&setup_flag_path(), &content, 0o600)
}

/// Removes GitRun runtime state and purges its native Server package when present.
/// Only GitRun-owned Docker objects and app-specific user state are removed; Docker
/// itself and other host workloads are shared dependencies and are not purged.
#[cfg(not(any(kani, verus)))]
pub fn uninstall_linux() -> Result<(), SetupError> {
    validate_uninstall_host()?;
    let registered_package = current_package_manager().ok().and_then(|manager| {
        ["gitrun-server", "gitrun"]
            .into_iter()
            .find(|name| package_is_registered(manager, name))
            .map(|name| (manager, name))
    });
    cleanup_uninstall_resources(registered_package.is_some())?;

    if let Some((manager, name)) = registered_package {
        println!(
            "[GitRun uninstall] Removing registered package {name} through {}",
            manager.as_str()
        );
        let (program, args) = package_remove_spec(manager, name)?;
        run_command(Command::new(program).args(args))?;
    }

    // Catch leftovers from previous manual installs and old package layouts.
    cleanup_residual_paths(false)?;
    cleanup_user_application_data()?;
    cleanup_temp_artifacts()?;
    reload_systemd()?;
    verify_uninstall_complete()?;
    println!("GitRun uninstall: PASS — GitRun-owned host artifacts removed");
    Ok(())
}

/// Entry point for the .deb maintainer hook. This must not invoke dpkg again:
/// dpkg owns the package files and removes them immediately after this hook exits.
#[cfg(not(any(kani, verus)))]
pub fn uninstall_linux_package_hook() -> Result<(), SetupError> {
    validate_uninstall_host()?;
    cleanup_uninstall_resources(true)?;
    cleanup_temp_artifacts()?;
    reload_systemd()?;
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn validate_uninstall_host() -> Result<(), SetupError> {
    if !cfg!(target_os = "linux") || !supported_linux_architecture() {
        return Err(SetupError::UnsupportedPlatform);
    }
    if !running_as_root() {
        return Err(SetupError::NotRoot);
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn package_is_registered(manager: gitrun_platform::PackageManager, name: &str) -> bool {
    let result = match manager {
        gitrun_platform::PackageManager::Apt => Command::new("/usr/bin/dpkg-query")
            .args(["-W", "-f=${db:Status-Status}", name])
            .output(),
        gitrun_platform::PackageManager::Dnf
        | gitrun_platform::PackageManager::Zypper
        | gitrun_platform::PackageManager::Rpm => {
            Command::new("/usr/bin/rpm").args(["-q", name]).output()
        }
        gitrun_platform::PackageManager::Pacman => {
            Command::new("/usr/bin/pacman").args(["-Q", name]).output()
        }
        gitrun_platform::PackageManager::Apk => Command::new("/sbin/apk")
            .args(["info", "-e", name])
            .output(),
        gitrun_platform::PackageManager::Xbps => Command::new("/usr/bin/xbps-query")
            .args(["-p", "pkgver", name])
            .output(),
        gitrun_platform::PackageManager::Emerge => return false,
    };
    let Ok(output) = result else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    if manager == gitrun_platform::PackageManager::Apt {
        String::from_utf8_lossy(&output.stdout).trim() == "installed"
    } else {
        true
    }
}

#[cfg(not(any(kani, verus)))]
fn package_remove_spec(
    manager: gitrun_platform::PackageManager,
    name: &str,
) -> Result<(&'static str, Vec<String>), SetupError> {
    let (program, mut args): (&str, Vec<String>) = match manager {
        gitrun_platform::PackageManager::Apt => {
            ("/usr/bin/apt-get", vec!["purge".into(), "-y".into()])
        }
        gitrun_platform::PackageManager::Dnf => {
            ("/usr/bin/dnf", vec!["remove".into(), "-y".into()])
        }
        gitrun_platform::PackageManager::Zypper => (
            "/usr/bin/zypper",
            vec!["--non-interactive".into(), "remove".into()],
        ),
        gitrun_platform::PackageManager::Pacman => {
            ("/usr/bin/pacman", vec!["-Rns".into(), "--noconfirm".into()])
        }
        gitrun_platform::PackageManager::Apk => ("/sbin/apk", vec!["del".into()]),
        gitrun_platform::PackageManager::Xbps => ("/usr/bin/xbps-remove", vec!["-y".into()]),
        gitrun_platform::PackageManager::Emerge => {
            return Err(SetupError::Command(
                "automatic package removal is not configured for Gentoo".into(),
            ));
        }
        gitrun_platform::PackageManager::Rpm => ("/usr/bin/rpm", vec!["-e".into()]),
    };
    args.push(name.to_owned());
    Ok((program, args))
}

#[cfg(not(any(kani, verus)))]
fn stop_gitrun_services() -> Result<(), SetupError> {
    let Some(manager) = gitrun_platform::detect_service_manager() else {
        return Ok(());
    };
    let program = gitrun_platform::trusted_service_manager_binary(manager).ok_or_else(|| {
        SetupError::Command(format!(
            "trusted {} executable was not found",
            manager.as_str()
        ))
    })?;
    match manager {
        gitrun_platform::ServiceManager::Systemd => {
            for unit in [
                "gitrun-gsr.service",
                "gitrun.service",
                "gitrun-control.service",
            ] {
                let _ = Command::new(&program)
                    .args(["disable", "--now", unit])
                    .status();
            }
        }
        gitrun_platform::ServiceManager::OpenRc => {
            for service in ["gitrun-gsr", "gitrun", "gitrun-control"] {
                let _ = Command::new(&program).args([service, "stop"]).status();
                let _ = Command::new("/sbin/rc-update")
                    .args(["del", service, "default"])
                    .status();
            }
        }
        gitrun_platform::ServiceManager::Runit => {
            for service in ["gitrun-gsr", "gitrun", "gitrun-control"] {
                let path = format!("/var/service/{service}");
                let _ = Command::new(&program).args(["down", &path]).status();
            }
        }
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn cleanup_uninstall_resources(package_owned_files: bool) -> Result<(), SetupError> {
    println!("[GitRun uninstall] Stopping GitRun services through the active init system");
    stop_gitrun_services()?;

    println!("[GitRun uninstall] Removing GitRun-owned Docker resources");
    remove_gitrun_docker_resources()?;
    cleanup_residual_paths(package_owned_files)?;
    cleanup_user_application_data()?;
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn cleanup_residual_paths(package_owned_files: bool) -> Result<(), SetupError> {
    for path in [
        "/etc/systemd/system/gitrun.service",
        "/etc/systemd/system/gitrun-gsr.service",
        "/etc/systemd/system/gitrun-control.service",
        "/usr/lib/systemd/system/gitrun.service",
        "/usr/lib/systemd/system/gitrun-gsr.service",
        "/usr/lib/systemd/system/gitrun-control.service",
        "/lib/systemd/system/gitrun.service",
        "/lib/systemd/system/gitrun-gsr.service",
        "/lib/systemd/system/gitrun-control.service",
        "/run/systemd/system/gitrun.service",
        "/run/systemd/system/gitrun-gsr.service",
        "/run/systemd/system/gitrun-control.service",
        "/var/service/gitrun",
        "/var/service/gitrun-gsr",
        "/var/service/gitrun-control",
        "/run/gitrun-control",
        "/etc/systemd/system/multi-user.target.wants/gitrun.service",
        "/etc/systemd/system/multi-user.target.wants/gitrun-gsr.service",
        "/etc/systemd/system/multi-user.target.wants/gitrun-control.service",
        "/etc/systemd/system/graphical.target.wants/gitrun.service",
        "/etc/systemd/system/graphical.target.wants/gitrun-gsr.service",
        "/etc/systemd/system/graphical.target.wants/gitrun-control.service",
        "/etc/systemd/system/default.target.wants/gitrun.service",
        "/etc/systemd/system/default.target.wants/gitrun-gsr.service",
        "/etc/systemd/system/default.target.wants/gitrun-control.service",
        "/usr/local/bin/gitrun",
        "/usr/local/bin/gitrun-recovery",
        "/usr/bin/gitrun-recovery",
        "/usr/local/lib/gitrun",
        "/etc/bash_completion.d/gitrun",
        "/usr/share/bash-completion/completions/gitrun",
        "/usr/share/zsh/site-functions/_gitrun",
        "/usr/share/fish/vendor_completions.d/gitrun.fish",
        "/usr/share/man/man1/gitrun.1",
        "/usr/share/man/man1/gitrun.1.gz",
        "/usr/local/share/man/man1/gitrun.1",
        "/usr/local/share/man/man1/gitrun.1.gz",
        "/etc/gitrun",
        "/var/lib/gitrun",
        "/var/log/gitrun",
        "/var/cache/gitrun",
        "/opt/gitrun",
        "/usr/local/share/gitrun",
        SETUP_FLAG_PATH,
    ] {
        remove_path_if_present(Path::new(path))?;
    }

    if !package_owned_files {
        for path in [
            "/usr/bin/gitrun",
            "/usr/libexec/gitrun",
            "/etc/init.d/gitrun",
            "/etc/init.d/gitrun-gsr",
            "/etc/init.d/gitrun-control",
            "/etc/sv/gitrun",
            "/etc/sv/gitrun-gsr",
            "/etc/sv/gitrun-control",
            "/usr/share/gitrun",
            "/usr/share/doc/gitrun",
            "/usr/share/applications/gitrun.desktop",
            "/usr/local/share/applications/gitrun.desktop",
            "/usr/share/icons/hicolor/32x32/apps/gitrun.png",
            "/usr/share/icons/hicolor/64x64/apps/gitrun.png",
            "/usr/share/icons/hicolor/128x128/apps/gitrun.png",
            "/usr/share/icons/hicolor/256x256/apps/gitrun.png",
            "/usr/share/icons/hicolor/512x512/apps/gitrun.png",
        ] {
            remove_path_if_present(Path::new(path))?;
        }
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn cleanup_user_application_data() -> Result<(), SetupError> {
    const RELATIVE_PATHS: &[&str] = &[
        ".config/dev.gitrun.dashboard",
        ".config/gitrun",
        ".config/GitRun",
        ".config/autostart/gitrun.desktop",
        ".config/autostart/dev.gitrun.dashboard.desktop",
        "Desktop/gitrun.desktop",
        "Desktop/GitRun.desktop",
        ".local/share/dev.gitrun.dashboard",
        ".local/share/gitrun",
        ".local/share/GitRun",
        ".local/share/applications/gitrun.desktop",
        ".local/share/icons/hicolor/32x32/apps/gitrun.png",
        ".local/share/icons/hicolor/64x64/apps/gitrun.png",
        ".local/share/icons/hicolor/128x128/apps/gitrun.png",
        ".local/share/icons/hicolor/256x256/apps/gitrun.png",
        ".local/share/icons/hicolor/512x512/apps/gitrun.png",
        ".cache/dev.gitrun.dashboard",
        ".cache/gitrun",
        ".cache/GitRun",
        ".local/state/dev.gitrun.dashboard",
        ".local/state/gitrun",
    ];

    // Explicitly enumerate local accounts and delete only paths uniquely owned
    // by GitRun. No other user files or general caches are touched.
    let passwd = fs::read_to_string("/etc/passwd")?;
    let mut homes = BTreeSet::new();
    for line in passwd.lines() {
        let fields: Vec<_> = line.split(':').collect();
        if fields.len() < 7 || fields[5].trim().is_empty() {
            continue;
        }
        if fields[2].parse::<u32>().is_err() {
            continue;
        }
        let home = PathBuf::from(fields[5]);
        if home.is_absolute() && home != Path::new("/") && home.is_dir() {
            homes.insert(home);
        }
    }

    for home in homes {
        for relative in RELATIVE_PATHS {
            // Account-controlled home paths are never handed to a privileged
            // path-based recursive remover. Walk from pinned directory handles
            // and reject symlinks in every component instead.
            remove_path_beneath_home(&home, relative)?;
        }
    }
    Ok(())
}

/// Remove one GitRun-owned path beneath an account home without following any
/// symlink. Every ancestor is opened relative to an already-pinned directory
/// descriptor, and recursive deletion remains relative to those descriptors.
/// This avoids intermediate-symlink escapes and pathname check/use races.
#[cfg(not(any(kani, verus)))]
fn remove_path_beneath_home(home: &Path, relative: &str) -> Result<(), SetupError> {
    use std::{
        ffi::{CStr, CString},
        os::{
            fd::{AsRawFd, FromRawFd, OwnedFd},
            unix::ffi::OsStrExt,
        },
        path::Component,
    };

    fn io_error() -> std::io::Error {
        std::io::Error::last_os_error()
    }

    fn open_dir_at(parent: std::os::fd::RawFd, name: &CStr) -> std::io::Result<OwnedFd> {
        let fd = unsafe {
            libc::openat(
                parent,
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if fd < 0 {
            Err(io_error())
        } else {
            Ok(unsafe { OwnedFd::from_raw_fd(fd) })
        }
    }

    fn open_absolute_dir(path: &Path) -> std::io::Result<OwnedFd> {
        let slash = CString::new("/").expect("literal has no NUL");
        let root_fd = unsafe {
            libc::open(
                slash.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if root_fd < 0 {
            return Err(io_error());
        }
        let mut current = unsafe { OwnedFd::from_raw_fd(root_fd) };
        for component in path.components() {
            match component {
                Component::RootDir | Component::CurDir => continue,
                Component::Normal(part) => {
                    let name = CString::new(part.as_bytes())
                        .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
                    current = open_dir_at(current.as_raw_fd(), &name)?;
                }
                Component::ParentDir | Component::Prefix(_) => {
                    return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
                }
            }
        }
        Ok(current)
    }

    fn remove_entry_at(parent: std::os::fd::RawFd, name: &CStr) -> std::io::Result<()> {
        let mut metadata: libc::stat = unsafe { std::mem::zeroed() };
        let stat_result = unsafe {
            libc::fstatat(
                parent,
                name.as_ptr(),
                &mut metadata,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if stat_result != 0 {
            let error = io_error();
            if error.kind() == std::io::ErrorKind::NotFound {
                return Ok(());
            }
            return Err(error);
        }

        if (metadata.st_mode & libc::S_IFMT) == libc::S_IFDIR {
            let directory = match open_dir_at(parent, name) {
                Ok(directory) => directory,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(error),
            };
            remove_directory_contents(directory.as_raw_fd())?;
            let result = unsafe { libc::unlinkat(parent, name.as_ptr(), libc::AT_REMOVEDIR) };
            if result != 0 {
                let error = io_error();
                if error.kind() != std::io::ErrorKind::NotFound {
                    return Err(error);
                }
            }
        } else {
            // unlinkat removes a symlink itself; it never follows its target.
            let result = unsafe { libc::unlinkat(parent, name.as_ptr(), 0) };
            if result != 0 {
                let error = io_error();
                if error.kind() != std::io::ErrorKind::NotFound {
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    fn remove_directory_contents(directory_fd: std::os::fd::RawFd) -> std::io::Result<()> {
        let duplicate = unsafe { libc::dup(directory_fd) };
        if duplicate < 0 {
            return Err(io_error());
        }
        let stream = unsafe { libc::fdopendir(duplicate) };
        if stream.is_null() {
            unsafe { libc::close(duplicate) };
            return Err(io_error());
        }
        let result = (|| {
            loop {
                // readdir owns its storage until the next call; copy each name
                // before performing filesystem operations.
                let entry = unsafe { libc::readdir(stream) };
                if entry.is_null() {
                    break;
                }
                let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
                if name.to_bytes() == b"." || name.to_bytes() == b".." {
                    continue;
                }
                let owned_name = CString::new(name.to_bytes())
                    .expect("directory entry names cannot contain NUL");
                remove_entry_at(directory_fd, &owned_name)?;
            }
            Ok(())
        })();
        unsafe { libc::closedir(stream) };
        result
    }

    let mut components = Vec::new();
    for component in Path::new(relative).components() {
        match component {
            Component::Normal(part) => components.push(part.to_owned()),
            _ => return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput).into()),
        }
    }
    let Some(leaf) = components.pop() else {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput).into());
    };
    let leaf = CString::new(leaf.as_bytes())
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;

    let mut current = match open_absolute_dir(home) {
        Ok(directory) => directory,
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(libc::ENOENT) | Some(libc::ENOTDIR) | Some(libc::ELOOP)
            ) =>
        {
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    for component in components {
        let name = CString::new(component.as_bytes())
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        current = match open_dir_at(current.as_raw_fd(), &name) {
            Ok(directory) => directory,
            // A missing/non-directory/symlink ancestor means the application
            // path is absent or unsafe. In either case, do not traverse it.
            Err(error)
                if matches!(
                    error.raw_os_error(),
                    Some(libc::ENOENT) | Some(libc::ENOTDIR) | Some(libc::ELOOP)
                ) =>
            {
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
    }
    remove_entry_at(current.as_raw_fd(), &leaf)?;
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn cleanup_temp_artifacts() -> Result<(), SetupError> {
    let temp_root = std::env::temp_dir();
    let entries = match fs::read_dir(&temp_root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("gitrun-setup-tauri-")
            || name.starts_with("gitrun-reinstall-")
            || name.starts_with("gitrun-uninstall-")
            || name.starts_with("gitrun-save-config-")
            || name.starts_with("gitrun-connect-")
        {
            remove_path_if_present(&entry.path())?;
        }
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn reload_systemd() -> Result<(), SetupError> {
    if gitrun_platform::detect_service_manager() != Some(gitrun_platform::ServiceManager::Systemd) {
        return Ok(());
    }
    let systemctl = gitrun_platform::trusted_service_manager_binary(
        gitrun_platform::ServiceManager::Systemd,
    )
    .ok_or_else(|| SetupError::Command("trusted systemctl executable was not found".into()))?;
    run_command(Command::new(systemctl).args(["daemon-reload"]))
}

#[cfg(not(any(kani, verus)))]
fn verify_uninstall_complete() -> Result<(), SetupError> {
    for path in [
        "/usr/bin/gitrun",
        "/usr/local/bin/gitrun",
        "/usr/share/gitrun",
        "/usr/share/doc/gitrun",
        "/usr/libexec/gitrun",
        "/etc/gitrun",
        "/var/lib/gitrun",
        "/var/log/gitrun",
        "/var/cache/gitrun",
        "/opt/gitrun",
        "/etc/systemd/system/gitrun.service",
        "/etc/systemd/system/gitrun-gsr.service",
        "/etc/systemd/system/gitrun-control.service",
        "/etc/init.d/gitrun",
        "/etc/init.d/gitrun-gsr",
        "/etc/init.d/gitrun-control",
        "/etc/sv/gitrun",
        "/etc/sv/gitrun-gsr",
        "/etc/sv/gitrun-control",
        "/var/service/gitrun",
        "/var/service/gitrun-gsr",
        "/var/service/gitrun-control",
        "/run/gitrun-control",
        "/usr/libexec/gitrun/gitrun-service",
    ] {
        if Path::new(path).exists() {
            return Err(SetupError::Command(format!(
                "uninstall verification failed: {} still exists",
                path
            )));
        }
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn remove_gitrun_docker_resources() -> Result<(), SetupError> {
    if !command_exists("docker") {
        return Ok(());
    }

    let daemon_ready = Command::new("/usr/bin/docker")
        .arg("info")
        .output()
        .is_ok_and(|output| output.status.success());
    let docker_was_active = host_service_active("docker");
    let started_temporarily = if daemon_ready {
        false
    } else {
        start_host_service_temporary("docker")?;
        let ready = Command::new("/usr/bin/docker")
            .arg("info")
            .output()
            .is_ok_and(|output| output.status.success());
        if !ready {
            if !docker_was_active {
                let _ = stop_host_service("docker");
            }
            return Err(SetupError::Command(
                "Docker was started but its daemon is still unavailable; GitRun resources were not removed".into(),
            ));
        }
        !docker_was_active
    };

    let cleanup_result = (|| -> Result<(), SetupError> {
        remove_gitrun_runner_containers_and_home_volumes()?;
        remove_docker_items(
            &["volume", "ls", "-q", "--filter", "label=gitrun.shared=true"],
            &["volume", "rm"],
            "shared cache volumes",
        )?;
        remove_docker_items(
            &[
                "network",
                "ls",
                "-q",
                "--filter",
                "label=gitrun.managed=true",
            ],
            &["network", "rm"],
            "networks",
        )?;

        let mut image_ids = BTreeSet::new();
        for args in [
            vec!["image", "ls", "-q", "--filter", "label=gitrun.managed=true"],
            vec!["image", "ls", "-q", "--filter", "reference=gitrun-runner:*"],
        ] {
            let output = Command::new("/usr/bin/docker").args(args).output()?;
            if !output.status.success() {
                return Err(SetupError::Command(format!(
                    "unable to enumerate GitRun images: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
            image_ids.extend(
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned),
            );
        }
        for image in image_ids {
            run_command(Command::new("/usr/bin/docker").args(["image", "rm", "-f", &image]))?;
        }
        Ok(())
    })();

    // Do not change Docker's pre-existing service state. If Docker was stopped
    // before uninstall, restore that state even when object cleanup fails.
    let restore_result = if started_temporarily {
        stop_host_service("docker")
    } else {
        Ok(())
    };
    cleanup_result?;
    restore_result
}

#[cfg(not(any(kani, verus)))]
fn remove_gitrun_runner_containers_and_home_volumes() -> Result<(), SetupError> {
    let output = Command::new("/usr/bin/docker")
        .args(["ps", "-aq", "--filter", "label=gitrun.runner=true"])
        .output()?;
    if !output.status.success() {
        return Err(SetupError::Command(format!(
            "unable to enumerate GitRun runner containers: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }

    for id in String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        // Runner home volumes are named deterministically as
        // <container-name>-home and do not carry the shared-volume label.
        // Resolve names before removing containers so these per-runner volumes
        // do not survive an otherwise successful uninstall.
        let inspect = Command::new("/usr/bin/docker")
            .args(["inspect", "-f", "{{.Name}}", id])
            .output()?;
        let container_name = if inspect.status.success() {
            String::from_utf8_lossy(&inspect.stdout)
                .trim()
                .trim_start_matches('/')
                .to_owned()
        } else {
            String::new()
        };

        run_command(Command::new("/usr/bin/docker").args(["rm", "-f", "-v", id]))?;

        if container_name.starts_with("gitrun-") && !container_name.chars().any(char::is_control) {
            remove_volume_if_present(&format!("{container_name}-home"))?;
        }
    }

    // Catch orphaned runner-home volumes left by prior crashes or older
    // versions that failed between container removal and volume cleanup.
    let volumes = Command::new("/usr/bin/docker")
        .args(["volume", "ls", "-q"])
        .output()?;
    if !volumes.status.success() {
        return Err(SetupError::Command(format!(
            "unable to enumerate Docker volumes for orphaned GitRun homes: {}",
            String::from_utf8_lossy(&volumes.stderr).trim()
        )));
    }
    for name in String::from_utf8_lossy(&volumes.stdout)
        .lines()
        .map(str::trim)
        .filter(|name| name.starts_with("gitrun-") && name.ends_with("-home"))
    {
        remove_volume_if_present(name)?;
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn remove_volume_if_present(name: &str) -> Result<(), SetupError> {
    let inspect = Command::new("/usr/bin/docker")
        .args(["volume", "inspect", name])
        .output()?;
    if inspect.status.success() {
        run_command(Command::new("/usr/bin/docker").args(["volume", "rm", "-f", name]))?;
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn remove_docker_items(
    list_args: &[&str],
    remove_prefix: &[&str],
    label: &str,
) -> Result<(), SetupError> {
    let output = Command::new("/usr/bin/docker").args(list_args).output()?;
    if !output.status.success() {
        return Err(SetupError::Command(format!(
            "unable to enumerate GitRun Docker {label}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    for id in String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        let mut command = Command::new("/usr/bin/docker");
        command.args(remove_prefix).arg(id);
        run_command(&mut command)?;
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn remove_path_if_present(path: &Path) -> Result<(), SetupError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            fs::remove_dir_all(path)?;
        }
        Ok(_) => {
            fs::remove_file(path)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

/// Rebuilds a configured GitRun installation from scratch while preserving
/// the operator's existing configuration and runtime state. Authentication is
/// supplied by the caller so no secret is copied into a temporary privileged
/// request beyond the existing setup flow.
#[cfg(not(any(kani, verus)))]
fn settings_group_is_supported(
    mode: u32,
    gid: u32,
    desktop_gid: Option<u32>,
    owner_matches_desktop: bool,
) -> bool {
    (mode == 0o600
        && (owner_matches_desktop
            || gid == 0
            || desktop_gid.is_some_and(|expected| expected != 0 && gid == expected)))
        || (mode == 0o640 && desktop_gid.is_some_and(|expected| expected != 0 && gid == expected))
}

#[cfg(not(any(kani, verus)))]
fn trusted_desktop_uid_from_config(contents: &str) -> Result<Option<u32>, SetupError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    // Parse the preserved configuration before consulting system identity.
    // The log directory is deliberately root-owned on supported OpenRC
    // installations, so it is not an authoritative source for the desktop UID.
    Config::from_env_contents(contents).map_err(|error| {
        SetupError::Command(format!(
            "cannot validate trusted desktop identity from config: {error}"
        ))
    })?;

    let state_dir = Path::new("/var/lib/gitrun");
    let settings_path = GitRunSettings::path_for_state_dir(state_dir);
    let parent = settings_path.parent().ok_or_else(|| {
        SetupError::Command("GitRun settings path has no parent directory".into())
    })?;
    validate_root_owned_directory_chain(parent)?;
    let metadata = match fs::symlink_metadata(&settings_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mode = metadata.permissions().mode() & 0o777;
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.uid() != 0
        || mode != 0o640
        || metadata.gid() == 0
    {
        return Ok(None);
    }

    // The settings inode is root-owned and protected by the validated
    // root-owned directory chain. Its group is the installer's primary group.
    // Resolve that group against the system account database and accept only
    // an unambiguous non-root primary UID; never trust an arbitrary GID alone.
    let getent = trusted_command_path("getent")
        .ok_or_else(|| SetupError::MissingCommand("trusted getent executable".into()))?;
    let output = Command::new(getent).arg("passwd").output()?;
    if !output.status.success() {
        return Ok(None);
    }
    let mut matching_uids = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let fields = line.split(':').collect::<Vec<_>>();
            if fields.len() < 4 {
                return None;
            }
            let uid = fields[2].parse::<u32>().ok()?;
            let gid = fields[3].parse::<u32>().ok()?;
            (uid != 0 && gid == metadata.gid()).then_some(uid)
        })
        .collect::<Vec<_>>();
    matching_uids.sort_unstable();
    matching_uids.dedup();
    Ok(if matching_uids.len() == 1 {
        Some(matching_uids[0])
    } else {
        None
    })
}

#[cfg(not(any(kani, verus)))]
fn preflight_reinstall_path(
    path: &Path,
    label: &str,
    expect_directory: bool,
    owner_uid: Option<u32>,
) -> Result<(), SetupError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(SetupError::Io(error)),
    };
    if metadata.file_type().is_symlink()
        || (expect_directory && !metadata.is_dir())
        || (!expect_directory && (!metadata.is_file() || metadata.nlink() != 1))
    {
        return Err(SetupError::Command(format!(
            "reinstall refused before teardown: {label} {} must be a real {}{}",
            path.display(),
            if expect_directory {
                "directory"
            } else {
                "regular file"
            },
            if expect_directory {
                ""
            } else {
                " without hard links"
            }
        )));
    }
    let mode = metadata.permissions().mode() & 0o777;
    let settings_file = label == "settings file";
    let unsafe_mode = if expect_directory {
        mode & 0o022 != 0
    } else if settings_file {
        !matches!(mode, 0o600 | 0o640)
    } else {
        mode & 0o077 != 0
    };
    if unsafe_mode {
        return Err(SetupError::Command(format!(
            "reinstall refused before teardown: {label} {} has unsafe permissions",
            path.display()
        )));
    }
    let uid = metadata.uid();
    if uid != 0 && owner_uid != Some(uid) {
        return Err(SetupError::Command(format!(
            "reinstall refused before teardown: {label} {} is owned by UID {uid}, but the trusted legacy desktop UID is unavailable or does not match; rerun through the installer with the correct desktop owner identity",
            path.display()
        )));
    }
    if settings_file {
        let desktop_gid = owner_uid.map(primary_gid_for_uid).transpose()?;
        let owner_matches_desktop = uid != 0 && owner_uid == Some(uid);
        if !settings_group_is_supported(mode, metadata.gid(), desktop_gid, owner_matches_desktop) {
            return Err(SetupError::Command(format!(
                "reinstall refused before teardown: {label} {} has an unsupported owner/group/mode combination",
                path.display()
            )));
        }
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
pub fn reinstall_linux_with_auth(
    auth: BootstrapAuth,
    repositories: &str,
    app_binary: &Path,
    owner_uid: Option<u32>,
) -> Result<SetupReport, SetupError> {
    if !cfg!(target_os = "linux") || !supported_linux_architecture() {
        return Err(SetupError::UnsupportedPlatform);
    }
    if !running_as_root() {
        return Err(SetupError::NotRoot);
    }

    let config_path = Path::new("/etc/gitrun/gitrun.env");
    if !config_path.is_file() {
        return Err(SetupError::Command(
            "GitRun is not currently installed; use the normal first-run setup instead".into(),
        ));
    }
    let existing_config = fs::read_to_string(config_path)?;
    // When maintenance has no desktop UID, recover it only from the configured
    // log directory under a root-owned ancestry; never trust the settings GID
    // itself as the identity source.
    let preflight_owner_uid = match owner_uid {
        Some(uid) => Some(uid),
        None => trusted_desktop_uid_from_config(&existing_config)?,
    };
    // Validate credentials and complete the GitHub App token exchange before
    // stopping services or removing any installed runtime resources.
    validate_bootstrap_auth(&auth, preflight_owner_uid)?;

    // Preflight every preserved path before stopping services or removing
    // runtime resources. The settings file is security-sensitive too: a
    // hard link or symlink must be rejected before teardown begins.
    {
        let state_dir = Path::new("/var/lib/gitrun");
        let settings_path = GitRunSettings::path_for_state_dir(state_dir);
        let lock_name = format!(
            "{}.lock",
            settings_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("settings")
        );
        let lock_path = settings_path.with_file_name(lock_name);
        for (path, label, expect_directory) in [
            (state_dir, "state directory", true),
            (settings_path.as_path(), "settings file", false),
            (lock_path.as_path(), "settings lock", false),
        ] {
            preflight_reinstall_path(path, label, expect_directory, preflight_owner_uid)?;
        }
    }

    println!("[GitRun reinstall] Stopping the existing GitRun services");
    stop_gitrun_services()?;

    remove_gitrun_docker_resources()?;
    for path in [
        "/etc/systemd/system/gitrun.service",
        "/etc/systemd/system/gitrun-gsr.service",
        "/etc/systemd/system/gitrun-control.service",
        "/etc/init.d/gitrun",
        "/etc/init.d/gitrun-gsr",
        "/etc/init.d/gitrun-control",
        "/etc/sv/gitrun",
        "/etc/sv/gitrun-gsr",
        "/etc/sv/gitrun-control",
        "/var/service/gitrun",
        "/var/service/gitrun-gsr",
        "/var/service/gitrun-control",
        "/run/gitrun-control",
        "/usr/libexec/gitrun/gitrun-service",
        "/usr/local/bin/gitrun-recovery",
        "/opt/gitrun",
    ] {
        remove_path_if_present(Path::new(path))?;
    }
    let _ = Command::new("/usr/bin/docker")
        .args(["image", "rm", "-f", "gitrun-runner:latest"])
        .status();
    reload_systemd()?;

    let report = bootstrap_linux_with_auth(auth, repositories, app_binary, preflight_owner_uid)?;

    write_resource(config_path, &existing_config, 0o600)?;
    secure_system_config_file(config_path, None)?;
    start_gitrun_services()?;

    println!("GitRun reinstall: PASS");
    Ok(report)
}

#[cfg(not(any(kani, verus)))]
pub fn bootstrap_linux_with_auth(
    auth: BootstrapAuth,
    repositories: &str,
    app_binary: &Path,
    owner_uid: Option<u32>,
) -> Result<SetupReport, SetupError> {
    bootstrap_linux_with_auth_and_profile(auth, repositories, app_binary, owner_uid, "workbench")
}

#[cfg(not(any(kani, verus)))]
pub fn bootstrap_linux_with_auth_and_profile(
    auth: BootstrapAuth,
    repositories: &str,
    app_binary: &Path,
    owner_uid: Option<u32>,
    runner_profile: &str,
) -> Result<SetupReport, SetupError> {
    if !matches!(runner_profile, "minimum" | "workbench") {
        return Err(SetupError::Command(format!(
            "unsupported runner profile: {runner_profile}"
        )));
    }
    if !cfg!(target_os = "linux") || !supported_linux_architecture() {
        return Err(SetupError::UnsupportedPlatform);
    }
    if !running_as_root() {
        return Err(SetupError::NotRoot);
    }

    let repositories = repositories
        .split(',')
        .map(str::trim)
        .filter(|repo| !repo.is_empty())
        .collect::<Vec<_>>();

    if repositories.is_empty() {
        return Err(SetupError::InvalidRepository(
            "at least one repository is required".into(),
        ));
    }
    for repo in &repositories {
        if !valid_repo(repo) {
            return Err(SetupError::InvalidRepository((*repo).to_owned()));
        }
    }
    validate_bootstrap_auth(&auth, owner_uid)?;

    if gitrun_platform::detect_service_manager().is_some() {
        ensure_control_manager_group()?;
        if let Some(uid) = owner_uid {
            add_user_to_control_group(uid)?;
        }
    }

    setup_progress(1, "Checking Docker and system prerequisites");
    ensure_docker()?;
    ensure_buildx()?;

    let config_dir = PathBuf::from("/etc/gitrun");
    let state_dir = PathBuf::from("/var/lib/gitrun");
    let log_dir = PathBuf::from("/var/log/gitrun");
    let root = PathBuf::from("/opt/gitrun");

    setup_progress(2, "Preparing GitRun system directories");
    prepare_system_directories(owner_uid)?;
    let vault_dir = state_dir.join("vault");
    let settings_path = GitRunSettings::path_for_state_dir(&state_dir);

    setup_progress(3, "Installing runner, recovery, and service resources");
    let runner_dockerfile = resources::runner_dockerfile_for_profile(runner_profile)?;
    write_resource(
        &root.join("docker/runner/Dockerfile"),
        &runner_dockerfile,
        0o644,
    )?;
    write_resource(
        &root.join("runner-profile"),
        &format!("{runner_profile}\n"),
        0o644,
    )?;
    write_resource(
        &root.join("docker/runner/entrypoint.sh"),
        resources::RUNNER_ENTRYPOINT,
        0o755,
    )?;
    for (relative_path, content, mode) in resources::RUNNER_BUILD_FILES {
        write_resource(&root.join(relative_path), content, *mode)?;
    }
    let recovery_source = find_recovery_binary(app_binary);
    if let Some(source) = &recovery_source {
        let installed_recovery = Path::new("/usr/local/bin/gitrun-recovery");
        install_binary(source, installed_recovery, owner_uid)?;
    }

    let installed = PathBuf::from("/usr/local/bin/gitrun");
    install_gitrun_service_definitions(recovery_source.is_some(), &installed)?;

    setup_progress(4, "Writing GitRun configuration");
    let config_path = config_dir.join("gitrun.env");
    let rendered = render_bootstrap_config(&auth, &repositories.join(","));
    write_resource(&config_path, &rendered, 0o600)?;
    // The dashboard only needs read access to system configuration. Keep the
    // file root-owned and grant read access to the installer's primary group;
    // all configuration writes go through the administrator-authorized helper.
    secure_system_config_file(&config_path, owner_uid)?;

    if let Some(uid) = owner_uid {
        // Keep the shared state directory root-owned. Specific user-managed
        // files/directories (settings, vault, logs) are granted ownership below;
        // the runner must not be able to replace privileged registry files.
        chown_path(&state_dir, 0)?;
        ensure_directory(&state_dir, 0o755)?;
        chown_path(&log_dir, uid)?;
        secure_system_settings_file(&settings_path, Some(uid))?;
        chown_path(&vault_dir, uid)?;
        add_user_to_docker_group(uid)?;
    }

    setup_progress(5, "Building gitrun-runner:latest");
    build_image(
        "gitrun-runner:latest",
        &root,
        &root.join("docker/runner/Dockerfile"),
    )?;

    setup_progress(6, "Installing GitRun binaries");
    install_binary(app_binary, &installed, owner_uid)?;

    setup_progress(7, "Finalizing desktop integration");
    write_resource(
        Path::new("/usr/share/applications/gitrun.desktop"),
        "[Desktop Entry]\nType=Application\nName=GitRun\nComment=GitHub Actions runner control plane\nExec=/usr/bin/gitrun dashboard\nTerminal=false\nCategories=Development;System;\n",
        0o644,
    )?;

    // Mark the installation complete before starting the scheduler. The
    // scheduler's recovery preflight requires this flag, so writing it only
    // after the service manager reports the service active creates a bootstrap
    // deadlock: the service cannot start until setup is complete, while setup
    // waits for the service to start before declaring completion.
    setup_progress(8, "Recording completed setup state");
    write_setup_flag()?;
    if !setup_flag_is_valid() {
        return Err(SetupError::Command(
            "setup completion flag was written but could not be verified".into(),
        ));
    }

    setup_progress(9, "Enabling and starting GitRun services");
    start_gitrun_services()?;

    Ok(SetupReport {
        dependencies: check_dependencies(),
        config_dir,
        state_dir,
        log_dir,
    })
}

#[cfg(not(any(kani, verus)))]
const SETUP_PROGRESS_TOTAL: u8 = 9;

#[cfg(not(any(kani, verus)))]
fn setup_progress(step: u8, message: &str) {
    println!("[GitRun setup] [{step}/{SETUP_PROGRESS_TOTAL}] {message}");
    let _ = std::io::stdout().flush();
}

#[cfg(not(any(kani, verus)))]
fn find_recovery_binary(app_binary: &Path) -> Option<PathBuf> {
    [
        // This resolver is used while bootstrapping with elevated privileges.
        // Do not let an inherited environment variable select a root-installed binary.
        Some(PathBuf::from("/usr/local/bin/gitrun-recovery")),
        app_binary.parent().map(|parent| {
            parent.join(if cfg!(windows) {
                "gitrun-recovery.exe"
            } else {
                "gitrun-recovery"
            })
        }),
    ]
    .into_iter()
    .flatten()
    .find(|path| path.is_file())
}

#[cfg(not(any(kani, verus)))]
fn render_bootstrap_config(auth: &BootstrapAuth, repositories: &str) -> String {
    let auth_lines = match auth {
        BootstrapAuth::Pat(token) => format!("GITHUB_TOKEN={}\n", token.trim()),
        BootstrapAuth::GitHubApp {
            app_id,
            installation_id,
            private_key_path,
        } => format!(
            "GITRUN_GITHUB_APP_ID={}\nGITRUN_GITHUB_APP_INSTALLATION_ID={}\nGITRUN_GITHUB_APP_PRIVATE_KEY_PATH={}\n",
            app_id.trim(),
            installation_id.trim(),
            private_key_path.trim(),
        ),
    };

    format!(
        "{auth_lines}GITRUN_REPOSITORIES={repositories}\nGITRUN_MIN_RUNNERS=3\nGITRUN_MAX_RUNNERS=8\nGITRUN_IDLE_TIMEOUT=120\nGITRUN_POLL_INTERVAL=5\nGITRUN_AUTO_CONTAINER_UPDATE=false\nGITRUN_CONTAINER_UPDATE_TIME=03:00\nGITRUN_RUNNER_IMAGE=gitrun-runner:latest\nGITRUN_VAULT_DIR=/var/lib/gitrun/vault\nGITRUN_RUNNER_LABELS=self-hosted,Linux,X64\nGITRUN_EPHEMERAL=false\nGITRUN_DISABLE_UPDATE=false\nGITRUN_CONTAINER_CPUS=1\nGITRUN_CONTAINER_MEMORY=1g\nGITRUN_CONTAINER_PIDS=1024\nGITRUN_STATE_DIR=/var/lib/gitrun\nGITRUN_LOG_DIR=/var/log/gitrun\nGITRUN_SHARED_CACHE_VOLUME=gitrun-runner-shared\nGITRUN_RUNNER_HOME_SIZE=8g\nGITRUN_RUNNER_HOME_BACKEND=tmpfs\nGITRUN_RUNNER_ROOTFS_READ_ONLY=true\nGITRUN_RUNNER_WINDOWS_HYPERV_ISOLATION=true\nGITRUN_GITHUB_CONNECT_TIMEOUT=5\nGITRUN_GITHUB_REQUEST_TIMEOUT=20\nGITRUN_UPDATE_PUBLIC_KEY_HEX=11cc9eaf0147dada407ffd3497c2cebce17d195e21c06030c1e2e1dc688f41f1\nGITRUN_UPDATE_PUBLIC_KEY_ID=gitrun-release-ed25519-v1\nGITRUN_UPDATE_SIGNATURE_REQUIRED=true\n"
    )
}

#[cfg(not(any(kani, verus)))]
fn validate_bootstrap_auth(auth: &BootstrapAuth, owner_uid: Option<u32>) -> Result<(), SetupError> {
    match auth {
        BootstrapAuth::Pat(token) => {
            validate_env_value(token, "GITHUB_TOKEN")?;
        }
        BootstrapAuth::GitHubApp {
            app_id,
            installation_id,
            private_key_path,
        } => {
            validate_env_value(app_id, "GITRUN_GITHUB_APP_ID")?;
            validate_env_value(installation_id, "GITRUN_GITHUB_APP_INSTALLATION_ID")?;
            validate_env_value(private_key_path, "GITRUN_GITHUB_APP_PRIVATE_KEY_PATH")?;

            let key_path = Path::new(private_key_path);
            let expected_uid = match owner_uid {
                Some(uid) => uid,
                None => trusted_saved_key_owner_uid(key_path)?,
            };
            let (_canonical_path, key) =
                secure_github_app_private_key_for_uid(key_path, expected_uid)?;
            let app = gitrun_core::AppAuth::new(
                app_id,
                installation_id,
                &key,
                std::time::Duration::from_secs(5),
                std::time::Duration::from_secs(20),
            )
            .map_err(|error| {
                SetupError::Command(format!("invalid GitHub App authentication data: {error}"))
            })?;
            gitrun_core::GitHubAuth::App(app)
                .bearer_token()
                .map_err(|error| {
                    SetupError::Command(format!("GitHub App token exchange failed: {error}"))
                })?;
        }
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn validate_env_value(value: &str, key: &str) -> Result<(), SetupError> {
    if value.trim().is_empty() {
        return Err(SetupError::Command(format!("{key} must not be empty")));
    }
    if value
        .chars()
        .any(|character| character == '\n' || character == '\r')
    {
        return Err(SetupError::Command(format!(
            "{key} must not contain newlines"
        )));
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn current_package_manager() -> Result<gitrun_platform::PackageManager, SetupError> {
    let release = ["/etc/os-release", "/usr/lib/os-release"]
        .iter()
        .find_map(|path| fs::read_to_string(path).ok())
        .unwrap_or_default();
    let value = |key: &str| {
        release
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .map(|value| value.trim_matches(&['"', '\''][..]).to_owned())
            .unwrap_or_default()
    };
    let id = value("ID");
    let id_like = value("ID_LIKE");
    gitrun_platform::detect_package_manager(&id, &id_like).ok_or_else(|| {
        SetupError::Command(format!(
            "no supported package manager was detected for Linux distribution ID={id:?} ID_LIKE={id_like:?}"
        ))
    })
}

#[cfg(not(any(kani, verus)))]
fn package_install_spec(
    manager: gitrun_platform::PackageManager,
    packages: &[&str],
) -> Result<(&'static str, Vec<String>), SetupError> {
    let (program, mut args): (&str, Vec<String>) = match manager {
        gitrun_platform::PackageManager::Apt => {
            ("/usr/bin/apt-get", vec!["install".into(), "-y".into()])
        }
        gitrun_platform::PackageManager::Dnf => {
            ("/usr/bin/dnf", vec!["install".into(), "-y".into()])
        }
        gitrun_platform::PackageManager::Zypper => (
            "/usr/bin/zypper",
            vec![
                "--non-interactive".into(),
                "install".into(),
                "--no-recommends".into(),
            ],
        ),
        gitrun_platform::PackageManager::Pacman => (
            "/usr/bin/pacman",
            vec!["-S".into(), "--noconfirm".into(), "--needed".into()],
        ),
        gitrun_platform::PackageManager::Apk => {
            ("/sbin/apk", vec!["add".into(), "--no-cache".into()])
        }
        gitrun_platform::PackageManager::Xbps => ("/usr/bin/xbps-install", vec!["-Sy".into()]),
        gitrun_platform::PackageManager::Emerge => ("/usr/bin/emerge", vec!["--ask=n".into()]),
        gitrun_platform::PackageManager::Rpm => {
            return Err(SetupError::Command(
                "the rpm query tool is not a package installer; install dnf or zypper".into(),
            ));
        }
    };
    args.extend(packages.iter().map(|package| (*package).to_owned()));
    Ok((program, args))
}

#[cfg(not(any(kani, verus)))]
fn install_distribution_packages(packages: &[&str]) -> Result<(), SetupError> {
    let manager = current_package_manager()?;
    if manager == gitrun_platform::PackageManager::Apt {
        run_command(Command::new("/usr/bin/apt-get").args(["update"]))?;
    }
    let (program, args) = package_install_spec(manager, packages)?;
    run_command(Command::new(program).args(args))
}

#[cfg(not(any(kani, verus)))]
fn docker_packages(manager: gitrun_platform::PackageManager) -> &'static [&'static str] {
    match manager {
        gitrun_platform::PackageManager::Apt => &["docker.io", "docker-compose-v2"],
        gitrun_platform::PackageManager::Dnf => &["moby-engine", "docker-compose"],
        gitrun_platform::PackageManager::Zypper => &["docker", "docker-compose"],
        gitrun_platform::PackageManager::Pacman => &["docker", "docker-compose"],
        gitrun_platform::PackageManager::Apk => &["docker", "docker-cli-compose"],
        gitrun_platform::PackageManager::Xbps => &["docker", "docker-compose"],
        gitrun_platform::PackageManager::Emerge => {
            &["app-containers/docker", "app-containers/docker-compose"]
        }
        gitrun_platform::PackageManager::Rpm => &[],
    }
}

#[cfg(not(any(kani, verus)))]
fn buildx_packages(manager: gitrun_platform::PackageManager) -> &'static [&'static [&'static str]] {
    match manager {
        gitrun_platform::PackageManager::Apt => &[&["docker-buildx-plugin"], &["docker-buildx"]],
        gitrun_platform::PackageManager::Dnf => &[&["docker-buildx"]],
        gitrun_platform::PackageManager::Zypper => &[&["docker-buildx"]],
        gitrun_platform::PackageManager::Pacman => &[&["docker-buildx"]],
        gitrun_platform::PackageManager::Apk => &[&["docker-cli-buildx"]],
        gitrun_platform::PackageManager::Xbps => &[&["docker-buildx"]],
        gitrun_platform::PackageManager::Emerge => &[&["app-containers/docker-buildx"]],
        gitrun_platform::PackageManager::Rpm => &[],
    }
}

#[cfg(not(any(kani, verus)))]
fn host_service_active(service: &str) -> bool {
    let Some(manager) = gitrun_platform::detect_service_manager() else {
        return false;
    };
    let Some(program) = gitrun_platform::trusted_service_manager_binary(manager) else {
        return false;
    };
    match manager {
        gitrun_platform::ServiceManager::Systemd => {
            let unit = if service.ends_with(".service") {
                service.to_owned()
            } else {
                format!("{service}.service")
            };
            Command::new(&program)
                .args(["is-active", "--quiet", &unit])
                .status()
                .is_ok_and(|status| status.success())
        }
        gitrun_platform::ServiceManager::OpenRc => Command::new(&program)
            .args([service, "status"])
            .status()
            .is_ok_and(|status| status.success()),
        gitrun_platform::ServiceManager::Runit => {
            let path = format!("/var/service/{service}");
            Command::new(&program)
                .args(["status", &path])
                .status()
                .is_ok_and(|status| status.success())
        }
    }
}

#[cfg(not(any(kani, verus)))]
fn start_host_service_temporary(service: &str) -> Result<(), SetupError> {
    let manager = gitrun_platform::detect_service_manager().ok_or_else(|| {
        SetupError::Command("no supported active service manager was detected".into())
    })?;
    let program = gitrun_platform::trusted_service_manager_binary(manager).ok_or_else(|| {
        SetupError::Command(format!(
            "trusted {} executable was not found",
            manager.as_str()
        ))
    })?;
    match manager {
        gitrun_platform::ServiceManager::Systemd => {
            let unit = if service.ends_with(".service") {
                service.to_owned()
            } else {
                format!("{service}.service")
            };
            run_command(Command::new(&program).args(["start", &unit]))
        }
        gitrun_platform::ServiceManager::OpenRc => {
            run_command(Command::new(&program).args([service, "start"]))
        }
        gitrun_platform::ServiceManager::Runit => {
            let path = format!("/var/service/{service}");
            if !Path::new(&path).exists() {
                return Err(SetupError::Command(format!(
                    "runit service {service} is not enabled at {path}; refusing to create a persistent service link during temporary cleanup"
                )));
            }
            run_command(Command::new(&program).args(["up", &path]))
        }
    }
}

#[cfg(not(any(kani, verus)))]
fn stop_host_service(service: &str) -> Result<(), SetupError> {
    let manager = gitrun_platform::detect_service_manager().ok_or_else(|| {
        SetupError::Command("no supported active service manager was detected".into())
    })?;
    let program = gitrun_platform::trusted_service_manager_binary(manager).ok_or_else(|| {
        SetupError::Command(format!(
            "trusted {} executable was not found",
            manager.as_str()
        ))
    })?;
    match manager {
        gitrun_platform::ServiceManager::Systemd => {
            let unit = if service.ends_with(".service") {
                service.to_owned()
            } else {
                format!("{service}.service")
            };
            run_command(Command::new(&program).args(["stop", &unit]))
        }
        gitrun_platform::ServiceManager::OpenRc => {
            run_command(Command::new(&program).args([service, "stop"]))
        }
        gitrun_platform::ServiceManager::Runit => {
            let path = format!("/var/service/{service}");
            run_command(Command::new(&program).args(["down", &path]))
        }
    }
}

#[cfg(not(any(kani, verus)))]
fn start_host_service(service: &str) -> Result<(), SetupError> {
    let manager = gitrun_platform::detect_service_manager().ok_or_else(|| {
        SetupError::Command("no supported active service manager was detected".into())
    })?;
    let program = gitrun_platform::trusted_service_manager_binary(manager).ok_or_else(|| {
        SetupError::Command(format!(
            "trusted {} executable was not found",
            manager.as_str()
        ))
    })?;
    match manager {
        gitrun_platform::ServiceManager::Systemd => {
            let unit = if service.ends_with(".service") {
                service.to_owned()
            } else {
                format!("{service}.service")
            };
            run_command(Command::new(&program).args(["enable", "--now", &unit]))
        }
        gitrun_platform::ServiceManager::OpenRc => {
            run_command(Command::new("/sbin/rc-update").args(["add", service, "default"]))?;
            run_command(Command::new(&program).args([service, "start"]))
        }
        gitrun_platform::ServiceManager::Runit => {
            ensure_runit_service_link(service)?;
            let link = Path::new("/var/service").join(service);
            run_command(Command::new(&program).args(["up", link.to_string_lossy().as_ref()]))
        }
    }
}

#[cfg(not(any(kani, verus)))]
fn ensure_docker() -> Result<(), SetupError> {
    if command_exists("docker") {
        let _ = start_host_service("docker");
        if docker_daemon_ready() && compose_ready() {
            return Ok(());
        }
    }

    let manager = current_package_manager()?;
    let packages = docker_packages(manager);
    if packages.is_empty() {
        return Err(SetupError::Command(format!(
            "Docker installation is not configured for package manager {}",
            manager.as_str()
        )));
    }
    install_distribution_packages(packages)?;
    start_host_service("docker")?;

    if !docker_daemon_ready() || !compose_ready() {
        return Err(SetupError::Command(
            "Docker installation completed but Docker/Compose is not ready".into(),
        ));
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn docker_buildx_ready() -> bool {
    Command::new("/usr/bin/docker")
        .args(["buildx", "version"])
        .status()
        .is_ok_and(|status| status.success())
}

/// BuildKit is required by GitRun's runner Dockerfiles (RUN --mount=type=cache).
/// Some distributions ship Docker without the Buildx plugin, so bootstrap it
/// rather than failing later with the legacy-builder error.
#[cfg(not(any(kani, verus)))]
fn ensure_buildx() -> Result<(), SetupError> {
    if docker_buildx_ready() {
        return Ok(());
    }

    let manager = current_package_manager()?;
    let candidates = buildx_packages(manager);
    if candidates.is_empty() {
        return Err(SetupError::Command(format!(
            "Docker Buildx installation is not configured for package manager {}",
            manager.as_str()
        )));
    }

    println!("[GitRun setup] Docker Buildx is missing; installing the distro plugin");
    let mut installed = false;
    for packages in candidates {
        if install_distribution_packages(packages).is_ok() {
            installed = true;
            if docker_buildx_ready() {
                break;
            }
        }
    }

    if !installed || !docker_buildx_ready() {
        return Err(SetupError::Command(
            "Docker Buildx installation finished, but docker buildx version still fails".into(),
        ));
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn gitrun_service_environment_wrapper(binary_path: &Path) -> Result<String, SetupError> {
    let binary = binary_path.to_str().ok_or_else(|| {
        SetupError::InvalidInstallBinary("system binary path is not valid UTF-8".into())
    })?;
    if binary != "/usr/local/bin/gitrun" && binary != "/usr/bin/gitrun" {
        return Err(SetupError::InvalidInstallBinary(format!(
            "unsupported system binary path: {binary}"
        )));
    }
    Ok(resources::GITRUN_SERVICE.replace(
        "GITRUN_SERVICE_BINARY=auto",
        &format!("GITRUN_SERVICE_BINARY={binary}"),
    ))
}

#[cfg(not(any(kani, verus)))]
fn ensure_runit_service_link(service: &str) -> Result<(), SetupError> {
    use std::os::unix::fs::symlink;

    let source = Path::new("/etc/sv").join(service);
    if !source.is_dir() {
        return Err(SetupError::Command(format!(
            "runit service definition {} is missing",
            source.display()
        )));
    }
    let service_dir = Path::new("/var/service");
    fs::create_dir_all(service_dir)?;
    let link = service_dir.join(service);
    match fs::symlink_metadata(&link) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            let target = fs::read_link(&link)?;
            if target != source {
                return Err(SetupError::Command(format!(
                    "runit service link {} points to an unexpected target",
                    link.display()
                )));
            }
        }
        Ok(_) => {
            return Err(SetupError::Command(format!(
                "runit service path {} already exists and is not a symbolic link",
                link.display()
            )));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            symlink(&source, &link)?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn install_gitrun_service_definitions(
    recovery_installed: bool,
    binary_path: &Path,
) -> Result<(), SetupError> {
    let manager = gitrun_platform::detect_service_manager().ok_or_else(|| {
        SetupError::Command("no supported active service manager was detected".into())
    })?;
    match manager {
        gitrun_platform::ServiceManager::Systemd => {
            let scheduler = if recovery_installed {
                resources::SYSTEMD_SERVICE
            } else {
                resources::SYSTEMD_SERVICE_DIRECT
            };
            write_resource(
                Path::new("/etc/systemd/system/gitrun.service"),
                scheduler,
                0o644,
            )?;
            write_resource(
                Path::new("/etc/systemd/system/gitrun-gsr.service"),
                resources::SYSTEMD_GSR_SERVICE,
                0o644,
            )?;
            write_resource(
                Path::new("/etc/systemd/system/gitrun-control.service"),
                resources::SYSTEMD_CONTROL_MANAGER_SERVICE,
                0o644,
            )?;
        }
        gitrun_platform::ServiceManager::OpenRc => {
            let wrapper = gitrun_service_environment_wrapper(binary_path)?;
            write_resource(
                Path::new("/usr/libexec/gitrun/gitrun-service"),
                &wrapper,
                0o755,
            )?;
            write_resource(
                Path::new("/etc/init.d/gitrun"),
                resources::OPENRC_GITRUN,
                0o755,
            )?;
            write_resource(
                Path::new("/etc/init.d/gitrun-gsr"),
                resources::OPENRC_GITRUN_GSR,
                0o755,
            )?;
            write_resource(
                Path::new("/etc/init.d/gitrun-control"),
                resources::OPENRC_GITRUN_CONTROL,
                0o755,
            )?;
        }
        gitrun_platform::ServiceManager::Runit => {
            let wrapper = gitrun_service_environment_wrapper(binary_path)?;
            write_resource(
                Path::new("/usr/libexec/gitrun/gitrun-service"),
                &wrapper,
                0o755,
            )?;
            for (service, run, log_run) in [
                (
                    "gitrun",
                    resources::RUNIT_GITRUN_RUN,
                    resources::RUNIT_GITRUN_LOG_RUN,
                ),
                (
                    "gitrun-gsr",
                    resources::RUNIT_GITRUN_GSR_RUN,
                    resources::RUNIT_GITRUN_GSR_LOG_RUN,
                ),
                (
                    "gitrun-control",
                    resources::RUNIT_GITRUN_CONTROL_RUN,
                    resources::RUNIT_GITRUN_CONTROL_LOG_RUN,
                ),
            ] {
                let root = Path::new("/etc/sv").join(service);
                write_resource(&root.join("run"), run, 0o755)?;
                write_resource(&root.join("log/run"), log_run, 0o755)?;
            }
        }
    }
    Ok(())
}

/// Start one GitRun service through the same production lifecycle path used
/// by bootstrap. The test driver uses the control-only entry point.
#[cfg(not(any(kani, verus)))]
pub fn start_control_manager_service() -> Result<(), SetupError> {
    let manager = gitrun_platform::detect_service_manager().ok_or_else(|| {
        SetupError::Command("no supported active service manager was detected".into())
    })?;
    let program = gitrun_platform::trusted_service_manager_binary(manager).ok_or_else(|| {
        SetupError::Command(format!(
            "trusted {} executable was not found",
            manager.as_str()
        ))
    })?;
    start_gitrun_service(manager, &program, "gitrun-control", true)?;
    mark_control_manager_migration_complete()
}

#[cfg(not(any(kani, verus)))]
fn start_gitrun_service(
    manager: gitrun_platform::ServiceManager,
    program: &Path,
    service: &str,
    reload_systemd: bool,
) -> Result<(), SetupError> {
    match manager {
        gitrun_platform::ServiceManager::Systemd => {
            if reload_systemd {
                run_command(Command::new(program).args(["daemon-reload"]))?;
            }
            let unit = format!("{service}.service");
            run_command(Command::new(program).args(["enable", &unit]))?;
            run_command(Command::new(program).args(["restart", &unit]))?;
            run_command(Command::new(program).args(["is-active", "--quiet", &unit]))?;
        }
        gitrun_platform::ServiceManager::OpenRc => {
            run_command(Command::new("/sbin/rc-update").args(["add", service, "default"]))?;
            run_command(Command::new(program).args([service, "restart"]))?;
            run_command(Command::new(program).args([service, "status"]))?;
        }
        gitrun_platform::ServiceManager::Runit => {
            ensure_runit_service_link(service)?;
            let path = format!("/var/service/{service}");
            let supervise_ok = Path::new(&path).join("supervise/ok");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            while !supervise_ok.exists() {
                if std::time::Instant::now() >= deadline {
                    return Err(SetupError::Command(format!(
                        "runit supervision for {service} did not become ready: {} is missing",
                        supervise_ok.display()
                    )));
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            run_command(Command::new(program).args(["up", &path]))?;
            // `sv up` only requests a state transition; runsv may need a
            // short interval to spawn the service before status reports run.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            loop {
                let status = Command::new(program).args(["status", &path]).output()?;
                if status.status.success() && runit_status_is_running(&status.stdout) {
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    return Err(SetupError::Command(format!(
                        "runit service {service} did not reach the running state: {}",
                        String::from_utf8_lossy(&status.stdout).trim()
                    )));
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn start_gitrun_services() -> Result<(), SetupError> {
    let manager = gitrun_platform::detect_service_manager().ok_or_else(|| {
        SetupError::Command("no supported active service manager was detected".into())
    })?;
    let program = gitrun_platform::trusted_service_manager_binary(manager).ok_or_else(|| {
        SetupError::Command(format!(
            "trusted {} executable was not found",
            manager.as_str()
        ))
    })?;
    for (index, service) in ["gitrun-control", "gitrun", "gitrun-gsr"]
        .into_iter()
        .enumerate()
    {
        start_gitrun_service(manager, &program, service, index == 0)?;
    }
    Ok(())
}

/// Explicit Recovery action: unlike package upgrades, this operation
/// deliberately enables and starts all configured GitRun services.
#[cfg(not(any(kani, verus)))]
pub fn start_gitrun_services_for_recovery() -> Result<(), SetupError> {
    start_gitrun_services()?;
    wait_for_control_manager_ipc()
}

#[cfg(not(any(kani, verus)))]
const RUNNER_BUILD_FINGERPRINT_LABEL: &str = "io.gitrun.runner.build-input-sha256";
#[cfg(not(any(kani, verus)))]
const RUNNER_BUILD_PROFILE_LABEL: &str = "io.gitrun.runner.build-profile";

/// Rebuild the standard local runner image only when the signed release's full
/// runner build inputs differ from the fingerprint recorded on the current
/// image. Registry-qualified references stay on the signed-manifest/digest path.
#[cfg(not(any(kani, verus)))]
pub fn refresh_local_runner_image_if_stale(image_ref: &str) -> Result<bool, SetupError> {
    refresh_local_runner_image(image_ref, false)
}

/// Rebuild and validate the local runner image even when its recorded build
/// fingerprint matches the current build inputs. The existing public tag is
/// promoted only after fingerprint, entrypoint, and runtime-bootstrap checks pass.
#[cfg(not(any(kani, verus)))]
pub fn rebuild_local_runner_image(image_ref: &str) -> Result<bool, SetupError> {
    refresh_local_runner_image(image_ref, true)
}

#[cfg(not(any(kani, verus)))]
fn refresh_local_runner_image(image_ref: &str, force: bool) -> Result<bool, SetupError> {
    if image_ref.contains('/') {
        if force {
            return Err(SetupError::Command(
                "forced local rebuild requires a local image reference; registry images are managed by the signed manifest".into(),
            ));
        }
        return Ok(false);
    }
    if !running_as_root() {
        return Err(SetupError::NotRoot);
    }

    let install_root = Path::new("/opt/gitrun");
    let metadata = fs::symlink_metadata(install_root)?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != 0
        || metadata.permissions().mode() & 0o022 != 0
    {
        return Err(SetupError::Command(
            "trusted runner build root /opt/gitrun must be a root-owned, non-writable directory"
                .into(),
        ));
    }

    refresh_local_runner_image_if_stale_at_with_force(
        image_ref,
        install_root,
        Path::new("/usr/bin/docker"),
        force,
    )
}

#[cfg(not(any(kani, verus)))]
fn refresh_local_runner_image_if_stale_at_with_force(
    image_ref: &str,
    install_root: &Path,
    docker_bin: &Path,
    force: bool,
) -> Result<bool, SetupError> {
    if image_ref.contains('/') {
        return Ok(false);
    }
    validate_local_image_reference(image_ref)?;

    let profile = installed_runner_profile(install_root)?;
    let dockerfile = resources::runner_dockerfile_for_profile(profile)?;
    let fingerprint = runner_build_fingerprint(
        profile,
        &dockerfile,
        resources::RUNNER_ENTRYPOINT,
        resources::RUNNER_BUILD_FILES,
    );
    let label_format = format!(
        "{{{{ index .Config.Labels \"{}\" }}}}",
        RUNNER_BUILD_FINGERPRINT_LABEL
    );
    let inspect = Command::new(docker_bin)
        .args(["image", "inspect", "--format", &label_format, image_ref])
        .output()?;
    if inspect.status.success() {
        let current = String::from_utf8_lossy(&inspect.stdout).trim().to_owned();
        if current == fingerprint && !force {
            return Ok(false);
        }
    } else {
        let detail = String::from_utf8_lossy(&inspect.stderr).trim().to_owned();
        let lower = detail.to_ascii_lowercase();
        if !(lower.contains("no such image")
            || lower.contains("no such object")
            || lower.contains("not found"))
        {
            return Err(SetupError::Command(format!(
                "unable to inspect local runner image {image_ref:?}: {detail}"
            )));
        }
    }

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let build_context = install_root.join(format!(
        ".runner-build-context-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir(&build_context)?;
    fs::set_permissions(&build_context, fs::Permissions::from_mode(0o700))?;

    let temporary_image = temporary_runner_image_reference(image_ref, &fingerprint)?;
    let result = (|| -> Result<(), SetupError> {
        write_resource(
            &build_context.join("docker/runner/Dockerfile"),
            &dockerfile,
            0o644,
        )?;
        write_resource(
            &build_context.join("docker/runner/entrypoint.sh"),
            resources::RUNNER_ENTRYPOINT,
            0o755,
        )?;
        for (relative_path, source, mode) in resources::RUNNER_BUILD_FILES {
            write_resource(&build_context.join(relative_path), source, *mode)?;
        }

        let dockerfile_path = build_context.join("docker/runner/Dockerfile");
        let context_arg = build_context.to_str().ok_or_else(|| {
            SetupError::Command("runner build context path is not valid UTF-8".into())
        })?;
        let dockerfile_arg = dockerfile_path.to_str().ok_or_else(|| {
            SetupError::Command("runner Dockerfile path is not valid UTF-8".into())
        })?;
        let fingerprint_label = format!("{RUNNER_BUILD_FINGERPRINT_LABEL}={fingerprint}");
        let profile_label = format!("{RUNNER_BUILD_PROFILE_LABEL}={profile}");
        let build_args = vec![
            "buildx".to_owned(),
            "build".to_owned(),
            "--pull".to_owned(),
            "--load".to_owned(),
            "--tag".to_owned(),
            temporary_image.clone(),
            "--label".to_owned(),
            fingerprint_label,
            "--label".to_owned(),
            profile_label,
            "-f".to_owned(),
            dockerfile_arg.to_owned(),
            context_arg.to_owned(),
        ];
        let build = Command::new(docker_bin).args(&build_args).output()?;
        if !build.status.success() {
            let detail = String::from_utf8_lossy(&build.stderr).trim().to_owned();
            return Err(SetupError::Command(format!(
                "local runner image build failed; existing image was preserved: {detail}"
            )));
        }

        let built_fingerprint = inspect_runner_image_label(
            docker_bin,
            &temporary_image,
            RUNNER_BUILD_FINGERPRINT_LABEL,
        )?
        .unwrap_or_default();
        if built_fingerprint != fingerprint {
            return Err(SetupError::Command(
                "temporary runner image does not contain the expected build fingerprint; existing image was preserved".into(),
            ));
        }

        let entrypoint = Command::new(docker_bin)
            .args([
                "image",
                "inspect",
                "--format",
                "{{json .Config.Entrypoint}}",
                &temporary_image,
            ])
            .output()?;
        let entrypoint_value = String::from_utf8_lossy(&entrypoint.stdout)
            .trim()
            .replace(' ', "");
        if !entrypoint.status.success()
            || entrypoint_value != r#"["/bin/bash.gitrun-real","/entrypoint.sh"]"#
        {
            let detail = String::from_utf8_lossy(&entrypoint.stderr)
                .trim()
                .to_owned();
            return Err(SetupError::Command(format!(
                "temporary runner image has an invalid GSR bootstrap entrypoint ({entrypoint_value}); expected [\"/bin/bash.gitrun-real\", \"/entrypoint.sh\"]{detail}; existing image was preserved"
            )));
        }

        // Execute the real entrypoint against a runtime tmpfs, which hides the
        // build-time policy file exactly as it does for real runner containers.
        // The dedicated argument exits after verifying the root-owned policy,
        // before registration or workflow execution begins.
        let smoke = Command::new(docker_bin)
            .args([
                "run",
                "--rm",
                "--tmpfs",
                "/run/gitrun:rw,nosuid,nodev,noexec,size=16m,mode=0755",
                "-e",
                "RUNNER_URL=https://github.com",
                "-e",
                "RUNNER_NAME=gitrun-image-refresh-smoke",
                &temporary_image,
                "--policy-bootstrap-smoke-test",
            ])
            .output()?;
        if !smoke.status.success() {
            let detail = String::from_utf8_lossy(&smoke.stderr).trim().to_owned();
            return Err(SetupError::Command(format!(
                "GSR runtime tmpfs bootstrap smoke test failed; existing runner image was preserved: {detail}"
            )));
        }

        // Do not change the public tag until every build and bootstrap check has
        // passed. Existing containers keep their original immutable image IDs.
        let promote = Command::new(docker_bin)
            .args(["tag", &temporary_image, image_ref])
            .output()?;
        if !promote.status.success() {
            let detail = String::from_utf8_lossy(&promote.stderr).trim().to_owned();
            return Err(SetupError::Command(format!(
                "validated runner image could not be promoted to {image_ref:?}; existing tag was preserved: {detail}"
            )));
        }
        Ok(())
    })();

    let _ = fs::remove_dir_all(&build_context);
    if result.is_err() {
        let _ = Command::new(docker_bin)
            .args(["image", "rm", "-f", &temporary_image])
            .output();
        return result.map(|_| false);
    }

    let _ = Command::new(docker_bin)
        .args(["image", "rm", "-f", &temporary_image])
        .output();
    result?;
    Ok(true)
}

#[cfg(not(any(kani, verus)))]
fn validate_local_image_reference(image_ref: &str) -> Result<(), SetupError> {
    if image_ref.is_empty() || image_ref.trim() != image_ref || image_ref.matches(':').count() > 1 {
        return Err(SetupError::Command(format!(
            "invalid local runner image reference: {image_ref:?}"
        )));
    }
    let mut parts = image_ref.splitn(2, ':');
    let name = parts.next().unwrap_or_default();
    let tag = parts.next();
    let valid_name = !name.is_empty()
        && name.chars().all(|ch| {
            ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '.' | '_' | '-')
        });
    let valid_tag = tag.is_none_or(|tag| {
        !tag.is_empty()
            && tag
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
    });
    if !valid_name || !valid_tag {
        return Err(SetupError::Command(format!(
            "invalid local runner image reference: {image_ref:?}"
        )));
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn temporary_runner_image_reference(
    image_ref: &str,
    fingerprint: &str,
) -> Result<String, SetupError> {
    validate_local_image_reference(image_ref)?;
    let name = image_ref
        .rsplit_once(':')
        .map(|(name, _)| name)
        .unwrap_or(image_ref);
    Ok(format!("{name}:gitrun-build-{}", &fingerprint[..16]))
}

#[cfg(not(any(kani, verus)))]
fn installed_runner_profile(install_root: &Path) -> Result<&'static str, SetupError> {
    let profile_path = install_root.join("runner-profile");
    match fs::symlink_metadata(&profile_path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            Err(SetupError::Command(
                "installed runner-profile marker must be a regular non-symlink file".into(),
            ))
        }
        Ok(_) => {
            let contents = fs::read_to_string(&profile_path)?;
            match contents.trim() {
                "minimum" => Ok("minimum"),
                "workbench" => Ok("workbench"),
                other => Err(SetupError::Command(format!(
                    "unsupported installed runner profile {other:?}"
                ))),
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok("workbench"),
        Err(error) => Err(error.into()),
    }
}

#[cfg(not(any(kani, verus)))]
fn runner_build_fingerprint(
    profile: &str,
    dockerfile: &str,
    entrypoint: &str,
    build_files: &[(&str, &str, u32)],
) -> String {
    let mut hasher = Sha256::new();
    let mut add = |path: &str, content: &str, mode: u32| {
        hasher.update((path.len() as u64).to_be_bytes());
        hasher.update(path.as_bytes());
        hasher.update(mode.to_be_bytes());
        hasher.update((content.len() as u64).to_be_bytes());
        hasher.update(content.as_bytes());
    };
    add("runner-profile", profile, 0o644);
    add("docker/runner/Dockerfile", dockerfile, 0o644);
    add("docker/runner/entrypoint.sh", entrypoint, 0o755);
    for (path, content, mode) in build_files {
        add(path, content, *mode);
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(not(any(kani, verus)))]
fn inspect_runner_image_label(
    docker_bin: &Path,
    image_ref: &str,
    label: &str,
) -> Result<Option<String>, SetupError> {
    let format = format!("{{{{ index .Config.Labels \"{label}\" }}}}");
    let output = Command::new(docker_bin)
        .args(["image", "inspect", "--format", &format, image_ref])
        .output()?;
    if output.status.success() {
        return Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        ));
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let lower = detail.to_ascii_lowercase();
    if lower.contains("no such image")
        || lower.contains("no such object")
        || lower.contains("not found")
    {
        Ok(None)
    } else {
        Err(SetupError::Command(format!(
            "unable to inspect temporary runner image {image_ref:?}: {detail}"
        )))
    }
}

#[cfg(not(any(kani, verus)))]
fn build_image(tag: &str, context: &Path, dockerfile: &Path) -> Result<(), SetupError> {
    // Use Buildx explicitly: docker build may select the legacy builder on
    // otherwise healthy Docker installations, which cannot process cache mounts.
    run_command(
        Command::new("/usr/bin/docker")
            .args(["buildx", "build", "--load", "-t", tag, "-f"])
            .arg(dockerfile)
            .arg(context),
    )
}

#[cfg(not(any(kani, verus)))]
fn setup_diagnostic(stage: &str, path: Option<&Path>) {
    if std::env::var_os("GITRUN_SETUP_DIAGNOSTICS").as_deref() == Some(std::ffi::OsStr::new("1")) {
        match path {
            Some(path) => eprintln!("[DIAG][setup] stage={stage} path={}", path.display()),
            None => eprintln!("[DIAG][setup] stage={stage}"),
        }
    }
}

#[cfg(not(any(kani, verus)))]
fn ensure_directory(path: &Path, mode: u32) -> Result<(), SetupError> {
    setup_diagnostic("ensure_directory", Some(path));
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(SetupError::InvalidRuntimeDir);
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(SetupError::Command(format!(
                "inspect directory {}: {error}",
                path.display()
            )))
        }
    }
    fs::create_dir_all(path).map_err(|error| {
        SetupError::Command(format!("create directory {}: {error}", path.display()))
    })?;
    // Re-check the final entry without following it. For privileged bootstrap
    // paths, the parent is secured before this helper is called.
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        SetupError::Command(format!(
            "inspect created directory {}: {error}",
            path.display()
        ))
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(SetupError::InvalidRuntimeDir);
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|error| {
        SetupError::Command(format!("set permissions on {}: {error}", path.display()))
    })?;
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn validate_install_binary(path: &Path, owner_uid: Option<u32>) -> Result<PathBuf, SetupError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        SetupError::InvalidInstallBinary(format!("{}: {error}", path.display()))
    })?;
    if metadata.file_type().is_symlink() {
        return Err(SetupError::InvalidInstallBinary(format!(
            "{} must not be a symbolic link",
            path.display()
        )));
    }
    if !metadata.is_file() {
        return Err(SetupError::InvalidInstallBinary(format!(
            "{} is not a regular file",
            path.display()
        )));
    }

    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o022 != 0 {
        return Err(SetupError::InvalidInstallBinary(format!(
            "{} is group/world-writable (mode {mode:o})",
            path.display()
        )));
    }
    if mode & 0o111 == 0 {
        return Err(SetupError::InvalidInstallBinary(format!(
            "{} is not executable (mode {mode:o})",
            path.display()
        )));
    }

    let uid = metadata.uid();
    if uid != 0 && owner_uid != Some(uid) {
        return Err(SetupError::InvalidInstallBinary(format!(
            "{} is owned by uid {uid}; expected root or the invoking user's uid",
            path.display()
        )));
    }

    path.canonicalize().map_err(|error| {
        SetupError::InvalidInstallBinary(format!("unable to resolve {}: {error}", path.display()))
    })
}

#[cfg(not(any(kani, verus)))]
fn is_expected_debian_gitrun_symlink(destination: &Path, target: &Path) -> bool {
    destination == Path::new("/usr/local/bin/gitrun") && target == Path::new("/usr/bin/gitrun")
}

#[cfg(not(any(kani, verus)))]
fn install_binary(
    source: &Path,
    destination: &Path,
    owner_uid: Option<u32>,
) -> Result<(), SetupError> {
    let source = validate_install_binary(source, owner_uid)?;

    if let Ok(metadata) = fs::symlink_metadata(destination) {
        if metadata.file_type().is_symlink() {
            let linked_target = fs::read_link(destination).map_err(|error| {
                SetupError::InvalidInstallBinary(format!(
                    "unable to inspect installation symlink {}: {error}",
                    destination.display()
                ))
            })?;
            let target_metadata = fs::symlink_metadata("/usr/bin/gitrun");
            let trusted_package_target = target_metadata.is_ok_and(|target| {
                target.is_file()
                    && !target.file_type().is_symlink()
                    && target.uid() == 0
                    && target.permissions().mode() & 0o022 == 0
                    && target.permissions().mode() & 0o111 != 0
            });
            if !is_expected_debian_gitrun_symlink(destination, &linked_target)
                || !trusted_package_target
            {
                return Err(SetupError::InvalidInstallBinary(format!(
                    "installation destination {} must not be an untrusted symbolic link",
                    destination.display()
                )));
            }
            // The known Debian compatibility link is safe to replace: the
            // final rename replaces the link itself, never its /usr/bin target.
        } else if !metadata.is_file() {
            return Err(SetupError::InvalidInstallBinary(format!(
                "installation destination {} is not a regular file",
                destination.display()
            )));
        }
    }

    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }

    let file_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("gitrun");
    let tmp_path = destination.with_file_name(format!(
        "{file_name}.tmp.{}.{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));

    let result = (|| {
        fs::copy(&source, &tmp_path)?;
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o755))?;
        fs::File::open(&tmp_path)?.sync_all()?;
        fs::rename(&tmp_path, destination)?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

#[cfg(not(any(kani, verus)))]
fn write_resource(path: &Path, content: &str, mode: u32) -> Result<(), SetupError> {
    use std::io::Write;

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            SetupError::Command(format!(
                "create parent directory {} for resource {}: {error}",
                parent.display(),
                path.display()
            ))
        })?;
    }

    // Open with the final mode set atomically at creation time (subject to umask,
    // which is why we also chmod afterward). This removes the window where a
    // freshly created file — e.g. gitrun.env, which holds the GitHub token in
    // plaintext — sits on disk with default (potentially world/group-readable)
    // permissions before being tightened to 0o600.
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("resource");
    let tmp_path = path.with_file_name(format!(
        "{file_name}.tmp.{}.{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));

    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp_path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;

        // Belt-and-suspenders: force the exact mode regardless of umask, then
        // atomically move into place so readers never see a partially written file.
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(mode))?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

#[cfg(not(any(kani, verus)))]
fn ensure_control_manager_group() -> Result<(), SetupError> {
    let groups = fs::read_to_string("/etc/group")?;
    if groups
        .lines()
        .any(|line| line.split(':').next() == Some("gitrun-control"))
    {
        return Ok(());
    }

    // Debian/Fedora-style shadow-utils and Alpine's BusyBox addgroup are both
    // supported. Do not rely on getent being installed in minimal Alpine hosts.
    if let Some(groupadd) = [
        "/usr/sbin/groupadd",
        "/usr/bin/groupadd",
        "/sbin/groupadd",
        "/bin/groupadd",
    ]
    .into_iter()
    .find(|path| Path::new(path).is_file())
    {
        run_command(Command::new(groupadd).args(["--system", "gitrun-control"]))?;
    } else {
        let addgroup = [
            "/usr/sbin/addgroup",
            "/usr/bin/addgroup",
            "/sbin/addgroup",
            "/bin/addgroup",
        ]
        .into_iter()
        .find(|path| Path::new(path).is_file())
        .ok_or_else(|| {
            SetupError::Command("no supported group-management utility was found".into())
        })?;
        run_command(Command::new(addgroup).args(["-S", "gitrun-control"]))?;
    }

    let groups = fs::read_to_string("/etc/group")?;
    if !groups
        .lines()
        .any(|line| line.split(':').next() == Some("gitrun-control"))
    {
        return Err(SetupError::Command(
            "gitrun-control group was not present after group creation".into(),
        ));
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn add_user_to_control_group(uid: u32) -> Result<(), SetupError> {
    if uid == 0 {
        return Ok(());
    }
    let passwd = fs::read_to_string("/etc/passwd")?;
    let account = passwd
        .lines()
        .filter_map(|line| {
            let fields = line.split(':').collect::<Vec<_>>();
            (fields.len() >= 4 && fields[2].parse::<u32>().ok() == Some(uid))
                .then(|| (fields[0].to_owned(), fields[3].to_owned()))
        })
        .next()
        .ok_or_else(|| SetupError::Command(format!("unable to resolve username for uid {uid}")))?;
    let user = account.0;

    let groups = fs::read_to_string("/etc/group")?;
    let primary_group = groups.lines().any(|line| {
        let fields = line.split(':').collect::<Vec<_>>();
        fields.len() >= 3 && fields[0] == "gitrun-control" && fields[2] == account.1
    });
    if primary_group {
        return Ok(());
    }
    let already_member = groups.lines().any(|line| {
        let fields = line.split(':').collect::<Vec<_>>();
        fields.len() >= 4
            && fields[0] == "gitrun-control"
            && fields[3].split(',').any(|member| member == user)
    });
    if already_member {
        return Ok(());
    }

    if let Some(usermod) = [
        "/usr/sbin/usermod",
        "/usr/bin/usermod",
        "/sbin/usermod",
        "/bin/usermod",
    ]
    .into_iter()
    .find(|path| Path::new(path).is_file())
    {
        run_command(Command::new(usermod).args(["-aG", "gitrun-control", &user]))
    } else {
        let addgroup = [
            "/usr/sbin/addgroup",
            "/usr/bin/addgroup",
            "/sbin/addgroup",
            "/bin/addgroup",
        ]
        .into_iter()
        .find(|path| Path::new(path).is_file())
        .ok_or_else(|| SetupError::Command("no supported user/group utility was found".into()))?;
        run_command(Command::new(addgroup).args([&user, "gitrun-control"]))
    }
}

/// Return the exact native service resources that setup would install for
/// this manager and binary path. Recovery uses this to validate repaired
/// definitions without assuming the embedded /usr/local/bin template.
#[cfg(not(any(kani, verus)))]
pub fn expected_native_service_resources(
    manager: gitrun_platform::ServiceManager,
    binary_path: &Path,
) -> Result<Vec<(PathBuf, String)>, SetupError> {
    if binary_path != Path::new("/usr/local/bin/gitrun")
        && binary_path != Path::new("/usr/bin/gitrun")
    {
        return Err(SetupError::InvalidInstallBinary(format!(
            "unsupported system binary path: {}",
            binary_path.display()
        )));
    }
    match manager {
        gitrun_platform::ServiceManager::Systemd => {
            let scheduler_template = if Path::new("/usr/local/bin/gitrun-recovery").is_file() {
                resources::SYSTEMD_SERVICE
            } else {
                resources::SYSTEMD_SERVICE_DIRECT
            };
            Ok(vec![
                (
                    PathBuf::from("/etc/systemd/system/gitrun.service"),
                    systemd_unit_for_binary(scheduler_template, binary_path)?,
                ),
                (
                    PathBuf::from("/etc/systemd/system/gitrun-gsr.service"),
                    systemd_unit_for_binary(resources::SYSTEMD_GSR_SERVICE, binary_path)?,
                ),
                (
                    PathBuf::from("/etc/systemd/system/gitrun-control.service"),
                    systemd_unit_for_binary(
                        resources::SYSTEMD_CONTROL_MANAGER_SERVICE,
                        binary_path,
                    )?,
                ),
            ])
        }
        gitrun_platform::ServiceManager::OpenRc => Ok(vec![
            (
                PathBuf::from("/usr/libexec/gitrun/gitrun-service"),
                gitrun_service_environment_wrapper(binary_path)?,
            ),
            (
                PathBuf::from("/etc/init.d/gitrun"),
                resources::OPENRC_GITRUN.into(),
            ),
            (
                PathBuf::from("/etc/init.d/gitrun-gsr"),
                resources::OPENRC_GITRUN_GSR.into(),
            ),
            (
                PathBuf::from("/etc/init.d/gitrun-control"),
                resources::OPENRC_GITRUN_CONTROL.into(),
            ),
        ]),
        gitrun_platform::ServiceManager::Runit => Ok(vec![
            (
                PathBuf::from("/usr/libexec/gitrun/gitrun-service"),
                gitrun_service_environment_wrapper(binary_path)?,
            ),
            (
                PathBuf::from("/etc/sv/gitrun/run"),
                resources::RUNIT_GITRUN_RUN.into(),
            ),
            (
                PathBuf::from("/etc/sv/gitrun/log/run"),
                resources::RUNIT_GITRUN_LOG_RUN.into(),
            ),
            (
                PathBuf::from("/etc/sv/gitrun-gsr/run"),
                resources::RUNIT_GITRUN_GSR_RUN.into(),
            ),
            (
                PathBuf::from("/etc/sv/gitrun-gsr/log/run"),
                resources::RUNIT_GITRUN_GSR_LOG_RUN.into(),
            ),
            (
                PathBuf::from("/etc/sv/gitrun-control/run"),
                resources::RUNIT_GITRUN_CONTROL_RUN.into(),
            ),
            (
                PathBuf::from("/etc/sv/gitrun-control/log/run"),
                resources::RUNIT_GITRUN_CONTROL_LOG_RUN.into(),
            ),
        ]),
    }
}

/// Repair/install the system control service during an elevated installation
/// or upgrade. The caller must choose the intended desktop operator explicitly.
#[cfg(not(any(kani, verus)))]
pub fn ensure_control_manager_service(desktop_uid: Option<u32>) -> Result<(), SetupError> {
    let binary = std::env::current_exe()
        .map_err(|error| SetupError::InvalidInstallBinary(error.to_string()))?;
    ensure_control_manager_service_with_binary(desktop_uid, &binary)
}

/// Repair native service-manager integration using the exact trusted binary
/// path that the privileged CLI is updating. Supports /usr/local and /usr/bin.
#[cfg(not(any(kani, verus)))]
pub fn ensure_control_manager_service_with_binary(
    desktop_uid: Option<u32>,
    binary_path: &Path,
) -> Result<(), SetupError> {
    let manager = gitrun_platform::detect_service_manager().ok_or_else(|| {
        SetupError::Command("no supported active service manager was detected".into())
    })?;
    if !cfg!(target_os = "linux") || !supported_linux_architecture() {
        return Err(SetupError::UnsupportedPlatform);
    }
    if !running_as_root() {
        return Err(SetupError::NotRoot);
    }
    if binary_path != Path::new("/usr/local/bin/gitrun")
        && binary_path != Path::new("/usr/bin/gitrun")
    {
        return Err(SetupError::InvalidInstallBinary(format!(
            "unsupported system binary path: {}",
            binary_path.display()
        )));
    }
    let canonical_binary = validate_install_binary(binary_path, Some(0))?;
    if canonical_binary != binary_path {
        return Err(SetupError::InvalidInstallBinary(format!(
            "system binary path is not canonical: {}",
            binary_path.display()
        )));
    }

    ensure_control_manager_group()
        .map_err(|error| SetupError::Command(format!("prepare control-manager group: {error}")))?;
    if let Some(uid) = desktop_uid {
        add_user_to_control_group(uid).map_err(|error| {
            SetupError::Command(format!(
                "add desktop user to control-manager group: {error}"
            ))
        })?;
    }
    let config_path = Path::new("/etc/gitrun/gitrun.env");
    if config_path.is_file() {
        let _config_lock = lock_system_config_updates(config_path).map_err(|error| {
            SetupError::Command(format!("lock system GitRun configuration: {error}"))
        })?;
        secure_system_config_file(config_path, None).map_err(|error| {
            SetupError::Command(format!("secure system GitRun configuration: {error}"))
        })?;
    }

    match manager {
        gitrun_platform::ServiceManager::Systemd => {
            let service_dir = Path::new("/etc/systemd/system");
            fs::create_dir_all(service_dir)?;
            let scheduler_template = if Path::new("/usr/local/bin/gitrun-recovery").is_file() {
                resources::SYSTEMD_SERVICE
            } else {
                resources::SYSTEMD_SERVICE_DIRECT
            };
            let scheduler_service = systemd_unit_for_binary(scheduler_template, binary_path)?;
            let gsr_service = systemd_unit_for_binary(resources::SYSTEMD_GSR_SERVICE, binary_path)?;
            let control_service =
                systemd_unit_for_binary(resources::SYSTEMD_CONTROL_MANAGER_SERVICE, binary_path)?;
            write_resource(
                &service_dir.join("gitrun.service"),
                &scheduler_service,
                0o644,
            )?;
            write_resource(&service_dir.join("gitrun-gsr.service"), &gsr_service, 0o644)?;
            write_resource(
                &service_dir.join("gitrun-control.service"),
                &control_service,
                0o644,
            )?;
            let systemctl =
                gitrun_platform::trusted_service_manager_binary(manager).ok_or_else(|| {
                    SetupError::Command("trusted systemctl executable was not found".into())
                })?;
            run_command(Command::new(&systemctl).args(["daemon-reload"]))?;
            restart_active_gitrun_services(manager, &systemctl)?;
        }
        gitrun_platform::ServiceManager::OpenRc | gitrun_platform::ServiceManager::Runit => {
            // Reinstall definitions without changing the administrator's
            // enabled/disabled or active/inactive choices. First activation is
            // tracked in persistent state rather than inferred from the
            // definition file: package managers may install that file before
            // this repair command runs. Once the marker exists, an absent
            // activation link is an intentional administrator choice.
            let recovery_installed = Path::new("/usr/local/bin/gitrun-recovery").is_file();
            install_gitrun_service_definitions(recovery_installed, binary_path).map_err(
                |error| {
                    SetupError::Command(format!(
                        "install {} service definitions: {error}",
                        manager.as_str()
                    ))
                },
            )?;
            let program =
                gitrun_platform::trusted_service_manager_binary(manager).ok_or_else(|| {
                    SetupError::Command(format!(
                        "trusted {} executable was not found",
                        manager.as_str()
                    ))
                })?;
            restart_active_gitrun_services(manager, &program)?;
            // Migrate an existing configured host exactly once. The marker
            // survives package upgrades and records that the administrator's
            // activation choice has already been observed. This handles the
            // case where package extraction installed the service definition
            // before fix-update, while preserving a deliberately disabled
            // service on every subsequent repair.
            let scheduler_running = manager != gitrun_platform::ServiceManager::Systemd
                && service_is_running(
                    manager,
                    &program,
                    gitrun_platform::ManagedService::Scheduler,
                );
            let migration_marker_exists = control_manager_migration_marker_exists()?;
            let pre_upgrade_state = control_manager_pre_upgrade_state()?;
            let activation_link_exists = control_manager_activation_link_exists(manager);
            let activate_control_manager = control_manager_first_activation_required(
                scheduler_running,
                migration_marker_exists,
                pre_upgrade_state,
                activation_link_exists,
            );
            let record_migration = control_manager_migration_should_record(
                scheduler_running,
                migration_marker_exists,
                pre_upgrade_state,
                activation_link_exists,
            );
            if activate_control_manager {
                start_gitrun_service(manager, &program, "gitrun-control", false)?;
                wait_for_control_manager_ipc()?;
            }
            if record_migration {
                mark_control_manager_migration_complete()?;
            }
            if migration_marker_exists || record_migration {
                clear_control_manager_pre_upgrade_state()?;
            }
        }
    }
    Ok(())
}

/// Restart only services that were already active before an upgrade.
/// This deliberately does not enable, add to a runlevel, or link any service:
/// administrator-managed disabled and stopped states therefore survive repair.
#[cfg(not(any(kani, verus)))]
fn expected_runit_service_link(link: &Path, service: &str) -> bool {
    let expected_target = Path::new("/etc/sv").join(service);
    let Ok(metadata) = fs::symlink_metadata(link) else {
        return false;
    };
    if !metadata.file_type().is_symlink() {
        return false;
    }
    fs::read_link(link).is_ok_and(|target| target == expected_target)
}

#[cfg(not(any(kani, verus)))]
fn expected_service_link(link: &Path, expected_target: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(link) else {
        return false;
    };
    metadata.file_type().is_symlink()
        && fs::canonicalize(link).ok().is_some_and(|actual| {
            fs::canonicalize(expected_target)
                .ok()
                .is_some_and(|expected| actual == expected)
        })
}

#[cfg(not(any(kani, verus)))]
fn control_manager_first_activation_required(
    scheduler_running: bool,
    migration_marker_exists: bool,
    pre_upgrade_state: Option<&str>,
    activation_link_exists: bool,
) -> bool {
    !migration_marker_exists
        && scheduler_running
        && match pre_upgrade_state {
            Some("legacy") => true,
            Some("enabled") => !activation_link_exists,
            Some("disabled") | None => false,
            Some(_) => false,
        }
}

#[cfg(not(any(kani, verus)))]
fn control_manager_migration_should_record(
    scheduler_running: bool,
    migration_marker_exists: bool,
    pre_upgrade_state: Option<&str>,
    activation_link_exists: bool,
) -> bool {
    !migration_marker_exists
        && match pre_upgrade_state {
            Some("legacy") => scheduler_running,
            Some("enabled") => scheduler_running || activation_link_exists,
            Some("disabled") => true,
            None => activation_link_exists,
            Some(_) => false,
        }
}

#[cfg(not(any(kani, verus)))]
fn control_manager_pre_upgrade_state() -> Result<Option<&'static str>, SetupError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let marker = Path::new("/var/lib/gitrun/control-manager-pre-upgrade-v1");
    let metadata = match fs::symlink_metadata(marker) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(SetupError::Command(format!(
                "inspect Control Manager pre-upgrade state: {error}"
            )))
        }
    };
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.uid() != 0
        || metadata.nlink() != 1
        || metadata.permissions().mode() & 0o777 != 0o600
    {
        return Err(SetupError::Command(
            "Control Manager pre-upgrade state is not a trusted root-owned file".into(),
        ));
    }
    let contents = fs::read_to_string(marker)?;
    match contents.trim() {
        "legacy" => Ok(Some("legacy")),
        "enabled" => Ok(Some("enabled")),
        "disabled" => Ok(Some("disabled")),
        _ => Err(SetupError::Command(
            "Control Manager pre-upgrade state has an invalid value".into(),
        )),
    }
}

#[cfg(not(any(kani, verus)))]
fn clear_control_manager_pre_upgrade_state() -> Result<(), SetupError> {
    let marker = Path::new("/var/lib/gitrun/control-manager-pre-upgrade-v1");
    match fs::symlink_metadata(marker) {
        Ok(_) => fs::remove_file(marker).map_err(|error| {
            SetupError::Command(format!(
                "remove consumed Control Manager pre-upgrade state: {error}"
            ))
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(SetupError::Command(format!(
            "inspect consumed Control Manager pre-upgrade state: {error}"
        ))),
    }
}

#[cfg(not(any(kani, verus)))]
fn control_manager_migration_marker_exists() -> Result<bool, SetupError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let marker = Path::new("/var/lib/gitrun/control-manager-activation-v1");
    let metadata = match fs::symlink_metadata(marker) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(SetupError::Command(format!(
                "inspect Control Manager migration marker: {error}"
            )))
        }
    };
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.uid() != 0
        || metadata.nlink() != 1
        || metadata.permissions().mode() & 0o777 != 0o600
        || fs::read_to_string(marker).ok().as_deref() != Some("v1\n")
    {
        return Err(SetupError::Command(
            "Control Manager migration marker is not a trusted root-owned file".into(),
        ));
    }
    Ok(true)
}

#[cfg(not(any(kani, verus)))]
fn mark_control_manager_migration_complete() -> Result<(), SetupError> {
    ensure_directory(Path::new("/var/lib/gitrun"), 0o755)?;
    write_resource(
        Path::new("/var/lib/gitrun/control-manager-activation-v1"),
        "v1\n",
        0o600,
    )
}

#[cfg(not(any(kani, verus)))]
fn control_manager_activation_link_exists(manager: gitrun_platform::ServiceManager) -> bool {
    match manager {
        gitrun_platform::ServiceManager::Systemd => true,
        gitrun_platform::ServiceManager::OpenRc => expected_service_link(
            Path::new("/etc/runlevels/default/gitrun-control"),
            Path::new("/etc/init.d/gitrun-control"),
        ),
        gitrun_platform::ServiceManager::Runit => expected_service_link(
            Path::new("/var/service/gitrun-control"),
            Path::new("/etc/sv/gitrun-control"),
        ),
    }
}

#[cfg(not(any(kani, verus)))]
fn service_is_running(
    manager: gitrun_platform::ServiceManager,
    program: &Path,
    service: gitrun_platform::ManagedService,
) -> bool {
    let command =
        gitrun_platform::service_command(manager, gitrun_platform::ServiceAction::Status, service);
    command.candidates.iter().any(|candidate| {
        if Path::new(candidate) != program {
            return false;
        }
        let Ok(output) = Command::new(program).args(&command.args).output() else {
            return false;
        };
        output.status.success()
            && (manager != gitrun_platform::ServiceManager::Runit
                || runit_status_is_running(&output.stdout))
    })
}

#[cfg(not(any(kani, verus)))]
fn runit_status_is_running(output: &[u8]) -> bool {
    String::from_utf8_lossy(output)
        .lines()
        .next()
        .is_some_and(|line| line.starts_with("run: "))
}

#[cfg(not(any(kani, verus)))]
fn service_status_is_active(
    manager: gitrun_platform::ServiceManager,
    command_succeeded: bool,
    output: &[u8],
) -> bool {
    if !command_succeeded {
        return false;
    }
    match manager {
        // systemctl show exits successfully for both active and inactive
        // units; its ActiveState value, not the process exit code, is decisive.
        gitrun_platform::ServiceManager::Systemd => {
            String::from_utf8_lossy(output).trim() == "active"
        }
        gitrun_platform::ServiceManager::OpenRc => true,
        gitrun_platform::ServiceManager::Runit => runit_status_is_running(output),
    }
}

#[cfg(not(any(kani, verus)))]
fn restart_active_gitrun_services(
    manager: gitrun_platform::ServiceManager,
    program: &Path,
) -> Result<(), SetupError> {
    use gitrun_platform::{ManagedService, ServiceAction};

    for service in [
        ManagedService::ControlManager,
        ManagedService::Scheduler,
        ManagedService::Gsr,
    ] {
        if manager == gitrun_platform::ServiceManager::Runit {
            let service_name = match service {
                ManagedService::ControlManager => "gitrun-control",
                ManagedService::Scheduler => "gitrun",
                ManagedService::Gsr => "gitrun-gsr",
            };
            let link = Path::new("/var/service").join(service_name);
            if !expected_runit_service_link(&link, service_name) {
                continue;
            }
        }

        let command = gitrun_platform::service_command(manager, ServiceAction::Status, service);
        let active = command.candidates.iter().any(|candidate| {
            if Path::new(candidate) != program {
                return false;
            }
            let Ok(output) = Command::new(program).args(&command.args).output() else {
                return false;
            };
            service_status_is_active(manager, output.status.success(), &output.stdout)
        });
        if !active {
            continue;
        }

        let restart = gitrun_platform::service_command(manager, ServiceAction::Restart, service);
        run_command(Command::new(program).args(&restart.args))?;
        let status = gitrun_platform::service_command(manager, ServiceAction::Status, service);
        let status_output = Command::new(program)
            .args(&status.args)
            .output()
            .map_err(|error| {
                SetupError::Command(format!("query {service:?} status after restart: {error}"))
            })?;
        if !service_status_is_active(
            manager,
            status_output.status.success(),
            &status_output.stdout,
        ) {
            return Err(SetupError::Command(format!(
                "{service:?} did not become active after restart: {}",
                String::from_utf8_lossy(&status_output.stdout).trim()
            )));
        }
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn wait_for_control_manager_ipc() -> Result<(), SetupError> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};

    let groups = fs::read_to_string("/etc/group").map_err(|error| {
        SetupError::Command(format!("read Control Manager group database: {error}"))
    })?;
    let expected_gid = groups
        .lines()
        .find_map(|line| {
            let mut fields = line.split(':');
            (fields.next() == Some("gitrun-control"))
                .then(|| fields.nth(1).and_then(|value| value.parse::<u32>().ok()))
                .flatten()
        })
        .ok_or_else(|| {
            SetupError::Command("Control Manager group is unavailable or has an invalid GID".into())
        })?;

    let socket = Path::new("/run/gitrun-control/manager.sock");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        if let Ok(metadata) = fs::symlink_metadata(socket) {
            if metadata.file_type().is_socket()
                && metadata.uid() == 0
                && metadata.gid() == expected_gid
                && metadata.permissions().mode() & 0o777 == 0o660
                && metadata.nlink() == 1
                && gitrun_updater::state::verify_control_manager_ipc(
                    std::time::Duration::from_secs(2),
                )
                .is_ok()
            {
                return Ok(());
            }
        }
        if std::time::Instant::now() >= deadline {
            return Err(SetupError::Command(
                "Control Manager IPC socket did not become ready after service activation".into(),
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[cfg(not(any(kani, verus)))]
fn systemd_unit_for_binary(template: &str, binary_path: &Path) -> Result<String, SetupError> {
    let binary = binary_path.to_str().ok_or_else(|| {
        SetupError::InvalidInstallBinary("system binary path is not valid UTF-8".into())
    })?;
    if binary != "/usr/local/bin/gitrun" && binary != "/usr/bin/gitrun" {
        return Err(SetupError::InvalidInstallBinary(format!(
            "unsupported system binary path: {binary}"
        )));
    }
    Ok(template.replace("/usr/local/bin/gitrun ", &format!("{binary} ")))
}

#[cfg(not(any(kani, verus)))]
fn add_user_to_docker_group(uid: u32) -> Result<(), SetupError> {
    let user = Command::new("/usr/bin/getent")
        .args(["passwd", &uid.to_string()])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|line| line.split(':').next().map(str::to_owned))
        .ok_or_else(|| SetupError::Command(format!("unable to resolve username for uid {uid}")))?;
    run_command(Command::new("/usr/sbin/usermod").args(["-aG", "docker", &user]))
}

#[cfg(not(any(kani, verus)))]
fn primary_gid_for_uid(uid: u32) -> Result<u32, SetupError> {
    let output = Command::new("/usr/bin/getent")
        .args(["passwd", &uid.to_string()])
        .output()
        .map_err(|error| {
            SetupError::Command(format!("resolve primary group for uid {uid}: {error}"))
        })?;
    if !output.status.success() {
        return Err(SetupError::Command(format!(
            "unable to resolve passwd entry for uid {uid}"
        )));
    }
    let line = String::from_utf8(output.stdout).map_err(|error| {
        SetupError::Command(format!("decode passwd entry for uid {uid}: {error}"))
    })?;
    let fields: Vec<_> = line.trim_end().split(':').collect();
    let username = fields
        .first()
        .copied()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| SetupError::Command(format!("unable to resolve username for uid {uid}")))?;
    let gid = fields
        .get(3)
        .and_then(|value| value.parse::<u32>().ok())
        .ok_or_else(|| {
            SetupError::Command(format!("unable to resolve primary gid for uid {uid}"))
        })?;

    // A group-readable config can contain GitHub credentials. Never grant that
    // access to a shared primary group: prove that only the intended account
    // uses this GID as its primary group and that no other account is listed as
    // a supplementary member. Typical desktop installs use a private user group.
    let all_users = Command::new("/usr/bin/getent")
        .arg("passwd")
        .output()
        .map_err(|error| SetupError::Command(format!("inspect passwd database: {error}")))?;
    if !all_users.status.success() {
        return Err(SetupError::Command(
            "unable to inspect passwd database to validate a private config group".into(),
        ));
    }
    let all_users = String::from_utf8(all_users.stdout)
        .map_err(|error| SetupError::Command(format!("decode passwd database: {error}")))?;
    for account in all_users.lines() {
        let fields: Vec<_> = account.split(':').collect();
        if fields.first().copied() == Some(username) {
            continue;
        }
        let other_uid = fields.get(2).and_then(|value| value.parse::<u32>().ok());
        let other_gid = fields.get(3).and_then(|value| value.parse::<u32>().ok());
        if other_uid.is_some_and(|other| other != uid) && other_gid == Some(gid) {
            return Err(SetupError::Command(format!(
                "primary group {gid} is shared with another account; refusing group-readable system config"
            )));
        }
    }

    let group = Command::new("/usr/bin/getent")
        .args(["group", &gid.to_string()])
        .output()
        .map_err(|error| SetupError::Command(format!("inspect config group {gid}: {error}")))?;
    if !group.status.success() {
        return Err(SetupError::Command(format!(
            "unable to resolve config group {gid}"
        )));
    }
    let group = String::from_utf8(group.stdout)
        .map_err(|error| SetupError::Command(format!("decode config group {gid}: {error}")))?;
    let group_members = group.trim_end().split(':').nth(3).unwrap_or("");
    if group_members
        .split(',')
        .filter(|member| !member.is_empty())
        .any(|member| member != username)
    {
        return Err(SetupError::Command(format!(
            "primary group {gid} has other supplementary members; refusing group-readable system config"
        )));
    }

    Ok(gid)
}

/// Validate the full directory chain for paths that will contain state or policy
/// trusted by a privileged service. Checking only the final parent is not enough:
/// an attacker-writable ancestor can rename a root-owned child directory.
#[cfg(not(any(kani, verus)))]
fn validate_root_owned_directory_chain(directory: &Path) -> Result<(), SetupError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    if !directory.is_absolute()
        || directory
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(SetupError::Command(
            "trusted system directory must be absolute and contain no parent traversal".into(),
        ));
    }

    let mut prefix = PathBuf::from("/");
    for component in directory.components() {
        match component {
            std::path::Component::RootDir => continue,
            std::path::Component::Normal(name) => prefix.push(name),
            _ => {
                return Err(SetupError::Command(
                    "trusted system directory contains unsupported path components".into(),
                ))
            }
        }
        let metadata = fs::symlink_metadata(&prefix)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(SetupError::Command(format!(
                "trusted system path {} must be a real directory",
                prefix.display()
            )));
        }
        if metadata.uid() != 0 || metadata.permissions().mode() & 0o022 != 0 {
            return Err(SetupError::Command(format!(
                "trusted system directory {} must be root-owned and not group/world-writable",
                prefix.display()
            )));
        }
    }
    Ok(())
}

/// Validate the complete root-owned state directory before any privileged
/// policy or registry write is attempted.
#[cfg(not(any(kani, verus)))]
pub fn validate_system_state_directory(directory: &Path) -> Result<(), SetupError> {
    validate_root_owned_directory_chain(directory)
}

/// Repair ownership drift from older system installations without recursively
/// changing user-owned settings, vault contents, or recovery journals.
#[cfg(not(any(kani, verus)))]
pub fn repair_installed_runtime_permissions(config_path: &Path) -> Result<(), SetupError> {
    if !cfg!(target_os = "linux") || !supported_linux_architecture() {
        return Err(SetupError::UnsupportedPlatform);
    }
    if !running_as_root() {
        return Err(SetupError::NotRoot);
    }

    let parent = config_path
        .parent()
        .ok_or_else(|| SetupError::Command("system config path has no parent directory".into()))?;
    validate_root_owned_directory_chain(parent)?;
    // Coordinate the migration snapshot and publication with dashboard,
    // installer, and Control Manager config writers in other processes.
    let _config_update_lock = lock_system_config_updates(config_path)?;

    let config_metadata = fs::symlink_metadata(config_path)?;
    if config_metadata.file_type().is_symlink()
        || !config_metadata.is_file()
        || config_metadata.nlink() != 1
    {
        return Err(SetupError::Command(
            "system config must be a regular, non-symlink file without hard links before migration"
                .into(),
        ));
    }
    if config_metadata.uid() == 0 && config_metadata.permissions().mode() & 0o022 != 0 {
        return Err(SetupError::Command(
            "root-owned system config is group/world-writable; refusing migration".into(),
        ));
    }

    // Keep the original owner as the trust anchor until every migration
    // destination has been parsed and validated successfully.
    let desktop_uid = (config_metadata.uid() != 0).then_some(config_metadata.uid());

    let config_snapshot = Config::read_env_file_contents(config_path)?;
    let config = Config::from_env_contents(&config_snapshot)?;
    config.validate()?;
    let state_dir = PathBuf::from(&config.state_dir);
    if desktop_uid.is_some() && state_dir != Path::new("/var/lib/gitrun") {
        return Err(SetupError::Command(
            "legacy user-owned config selected a non-standard runtime state directory; refusing privileged ownership migration until an administrator verifies the path"
                .into(),
        ));
    }
    let settings_path = GitRunSettings::path_for_state_dir(&state_dir);
    let settings_metadata = match fs::symlink_metadata(&settings_path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.nlink() != 1 {
                return Err(SetupError::Command(
                    "GitRun security settings must be a regular, non-symlink file without hard links"
                        .into(),
                ));
            }
            if metadata.uid() != 0 && desktop_uid != Some(metadata.uid()) {
                return Err(SetupError::Command(
                    "GitRun security settings ownership does not match the trusted system config; refusing automatic migration"
                        .into(),
                ));
            }
            Some(metadata)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };

    // Preflight settings and file identity before changing directory ownership,
    // so an unsafe settings path cannot cause a partially applied migration.
    repair_system_runtime_directory(&state_dir, desktop_uid)?;
    if settings_metadata.is_some() {
        // Acquire and migrate the existing sidecar inode while holding its
        // flock. Do not replace the inode: desktop writers may already have
        // it open and must observe the ownership change after they wake.
        let policy_lock = SettingsPolicyLock::acquire_for_migration(&settings_path, desktop_uid)
            .map_err(|error| SetupError::Command(error.to_string()))?;
        secure_system_settings_file_locked(&settings_path, desktop_uid, policy_lock)?;
    }

    // Promote the configuration only after the selected state directory and
    // settings migration have succeeded. A rejected/failed attempt therefore
    // retains the legacy owner that enforces the non-standard-path restriction
    // on every retry.
    if desktop_uid.is_some() {
        secure_system_config_file_snapshot(config_path, desktop_uid, config_snapshot.as_bytes())?;
    }

    Ok(())
}

/// Ensure a trusted system-directory chain exists without following
/// symlinks. Missing ancestors are created one component at a time only after
/// their parent has been validated as root-owned and non-writable by
/// group/other. This supports minimal distributions that omit /var/lib.
#[cfg(not(any(kani, verus)))]
fn ensure_root_owned_directory_chain(directory: &Path) -> Result<(), SetupError> {
    if !directory.is_absolute()
        || directory
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(SetupError::Command(
            "trusted system directory must be absolute and contain no parent traversal".into(),
        ));
    }

    let mut prefix = PathBuf::from("/");
    for component in directory.components() {
        match component {
            std::path::Component::RootDir => continue,
            std::path::Component::Normal(name) => prefix.push(name),
            _ => {
                return Err(SetupError::Command(
                    "trusted system directory contains unsupported path components".into(),
                ))
            }
        }

        let metadata = match fs::symlink_metadata(&prefix) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&prefix).map_err(|error| {
                    SetupError::Command(format!(
                        "create trusted directory {}: {error}",
                        prefix.display()
                    ))
                })?;
                fs::set_permissions(&prefix, fs::Permissions::from_mode(0o755)).map_err(
                    |error| {
                        SetupError::Command(format!(
                            "set permissions on trusted directory {}: {error}",
                            prefix.display()
                        ))
                    },
                )?;
                fs::symlink_metadata(&prefix).map_err(|error| {
                    SetupError::Command(format!(
                        "inspect trusted directory {} after creation: {error}",
                        prefix.display()
                    ))
                })?
            }
            Err(error) => return Err(error.into()),
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(SetupError::Command(format!(
                "trusted system path {} must be a real directory",
                prefix.display()
            )));
        }
        if metadata.uid() != 0 || metadata.permissions().mode() & 0o022 != 0 {
            return Err(SetupError::Command(format!(
                "trusted system directory {} must be root-owned and not group/world-writable",
                prefix.display()
            )));
        }
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn repair_system_runtime_directory(
    directory: &Path,
    expected_legacy_owner: Option<u32>,
) -> Result<(), SetupError> {
    validate_runtime_directory_path(directory)?;

    setup_diagnostic("repair_runtime_directory", Some(directory));
    let parent = directory.parent().ok_or_else(|| {
        SetupError::Command("runtime state directory has no parent directory".into())
    })?;
    setup_diagnostic("repair_runtime_directory_parent_chain", Some(parent));
    ensure_root_owned_directory_chain(parent)?;
    setup_diagnostic("repair_runtime_directory_inspect", Some(directory));

    match fs::symlink_metadata(directory) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(SetupError::Command(
                    "runtime state path must be a real directory, not a symlink or file".into(),
                ));
            }
            if metadata.permissions().mode() & 0o022 != 0 {
                return Err(SetupError::Command(
                    "runtime state directory is group/world-writable; refusing ownership migration"
                        .into(),
                ));
            }
            if !trusted_legacy_state_owner(metadata.uid(), expected_legacy_owner) {
                return Err(SetupError::Command(
                    "runtime state directory is not owned by root or the desktop identity from the legacy system config; refusing ownership migration"
                        .into(),
                ));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(directory).map_err(|error| {
                SetupError::Command(format!(
                    "create runtime state directory {}: {error}",
                    directory.display()
                ))
            })?;
        }
        Err(error) => return Err(error.into()),
    }

    // Only the state directory entry is migrated. Its child files and
    // directories are deliberately left untouched; in particular, user-owned
    // vault/settings payloads and crash-recovery records are not recursively
    // chowned or deleted.
    setup_diagnostic("repair_runtime_directory_chown", Some(directory));
    let chown = trusted_command_path("chown")
        .ok_or_else(|| SetupError::MissingCommand("trusted chown executable".into()))?;
    run_command(Command::new(chown).args(["0:0"]).arg(directory))?;
    setup_diagnostic("repair_runtime_directory_permissions", Some(directory));
    fs::set_permissions(directory, fs::Permissions::from_mode(0o755)).map_err(|error| {
        SetupError::Command(format!(
            "set permissions on runtime state directory {}: {error}",
            directory.display()
        ))
    })?;

    let metadata = fs::symlink_metadata(directory)?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != 0
        || metadata.gid() != 0
        || metadata.permissions().mode() & 0o777 != 0o755
    {
        return Err(SetupError::Command(
            "runtime state directory ownership/permissions failed postcondition verification"
                .into(),
        ));
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn trusted_legacy_state_owner(actual_uid: u32, expected_legacy_owner: Option<u32>) -> bool {
    actual_uid == 0 || expected_legacy_owner == Some(actual_uid)
}

#[cfg(not(any(kani, verus)))]
fn validate_runtime_directory_path(directory: &Path) -> Result<(), SetupError> {
    if !directory.is_absolute()
        || directory == Path::new("/")
        || directory
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(SetupError::Command(
            "runtime state directory must be absolute, non-root, and contain no parent traversal"
                .into(),
        ));
    }
    Ok(())
}

/// Security policy is consumed by the root scheduler to authorize privileged
/// workflow operations. Never make this file desktop-user-owned or writable:
/// grant only read access through the desktop user's primary group.
/// Replace a legacy file with a fresh inode populated from one bounded,
/// stable snapshot. The parent must already be root-owned and non-writable by
/// untrusted users. Renaming the new inode revokes access through descriptors
/// opened against the old inode.
#[cfg(not(any(kani, verus)))]
fn publish_root_owned_snapshot(
    path: &Path,
    expected_legacy_uid: Option<u32>,
    uid: u32,
    gid: u32,
    mode: u32,
    max_bytes: u64,
    expected_contents: Option<&[u8]>,
) -> Result<(), SetupError> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

    let parent = path
        .parent()
        .ok_or_else(|| SetupError::Command("trusted file path has no parent directory".into()))?;
    // Callers validate the containing directory chain before entering this
    // helper; keeping that precondition explicit also permits isolated tests.
    let path_before = fs::symlink_metadata(path)?;
    if path_before.file_type().is_symlink()
        || !path_before.is_file()
        || path_before.nlink() != 1
        || expected_legacy_uid.is_some_and(|expected| path_before.uid() != expected)
    {
        return Err(SetupError::Command(
            "legacy trusted file must be a regular, single-link file owned by the expected identity"
                .into(),
        ));
    }

    let mut source_options = fs::OpenOptions::new();
    source_options
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    let source = source_options.open(path)?;
    let before = source.metadata()?;
    if !before.is_file()
        || before.nlink() != 1
        || before.dev() != path_before.dev()
        || before.ino() != path_before.ino()
        || before.len() > max_bytes
    {
        return Err(SetupError::Command(
            "legacy trusted file changed identity or exceeds the migration size limit".into(),
        ));
    }

    let mut snapshot = Vec::with_capacity(before.len() as usize);
    (&source).take(max_bytes + 1).read_to_end(&mut snapshot)?;
    if expected_contents.is_some_and(|expected| expected != snapshot.as_slice()) {
        return Err(SetupError::Command(
            "legacy trusted file changed after configuration validation; refusing to publish different bytes".into(),
        ));
    }
    let after = source.metadata()?;
    if snapshot.len() as u64 > max_bytes
        || before.dev() != after.dev()
        || before.ino() != after.ino()
        || before.len() != after.len()
        || before.mtime() != after.mtime()
        || before.mtime_nsec() != after.mtime_nsec()
        || before.ctime() != after.ctime()
        || before.ctime_nsec() != after.ctime_nsec()
    {
        return Err(SetupError::Command(
            "legacy trusted file changed while its migration snapshot was read".into(),
        ));
    }

    let nonce = generate_setup_nonce()?;
    let temporary = parent.join(format!(".gitrun-migrate-{nonce}.tmp"));
    let mut destination_options = fs::OpenOptions::new();
    destination_options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let mut destination = destination_options.open(&temporary)?;
    let result = (|| {
        destination.write_all(&snapshot)?;
        destination.sync_all()?;
        let chown = trusted_command_path("chown")
            .ok_or_else(|| SetupError::MissingCommand("trusted chown executable".into()))?;
        run_command(
            Command::new(chown)
                .arg(format!("{uid}:{gid}"))
                .arg(&temporary),
        )?;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(mode))?;
        let staged = fs::symlink_metadata(&temporary)?;
        if staged.file_type().is_symlink()
            || !staged.is_file()
            || staged.uid() != uid
            || staged.gid() != gid
            || staged.permissions().mode() & 0o777 != mode
        {
            return Err(SetupError::Command(
                "new trusted file inode failed ownership/permission verification".into(),
            ));
        }
        fs::rename(&temporary, path)?;
        fs::File::open(parent)?.sync_all()?;
        Ok::<(), SetupError>(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(not(any(kani, verus)))]
pub fn secure_system_settings_file(
    path: &Path,
    desktop_uid: Option<u32>,
) -> Result<(), SetupError> {
    let policy_lock = SettingsPolicyLock::acquire_for_migration(path, desktop_uid)
        .map_err(|error| SetupError::Command(error.to_string()))?;
    secure_system_settings_file_locked(path, desktop_uid, policy_lock)
}

#[cfg(not(any(kani, verus)))]
pub fn secure_staged_system_settings_file(
    path: &Path,
    desktop_uid: Option<u32>,
) -> Result<(), SetupError> {
    secure_system_settings_file_permissions(path, desktop_uid)
}

#[cfg(not(any(kani, verus)))]
fn secure_system_settings_file_locked(
    path: &Path,
    desktop_uid: Option<u32>,
    _policy_lock: SettingsPolicyLock,
) -> Result<(), SetupError> {
    secure_system_settings_file_permissions(path, desktop_uid)
}

#[cfg(not(any(kani, verus)))]
fn secure_system_settings_file_permissions(
    path: &Path,
    desktop_uid: Option<u32>,
) -> Result<(), SetupError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let parent = path.parent().ok_or_else(|| {
        SetupError::Command("GitRun settings path has no parent directory".into())
    })?;
    validate_root_owned_directory_chain(parent)?;
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.nlink() != 1 {
        return Err(SetupError::Command(
            "GitRun security settings must be a regular, single-link, non-symlink file".into(),
        ));
    }

    let (mode, expected_gid) = if let Some(uid) = desktop_uid {
        (0o640, primary_gid_for_uid(uid)?)
    } else {
        (0o600, 0)
    };
    publish_root_owned_snapshot(
        path,
        Some(metadata.uid()),
        0,
        expected_gid,
        mode,
        16 * 1024 * 1024,
        None,
    )?;

    let final_metadata = fs::symlink_metadata(path)?;
    if final_metadata.file_type().is_symlink()
        || !final_metadata.is_file()
        || final_metadata.uid() != 0
        || final_metadata.gid() != expected_gid
        || final_metadata.permissions().mode() & 0o777 != mode
    {
        return Err(SetupError::Command(
            "GitRun security settings ownership/permissions failed postcondition verification"
                .into(),
        ));
    }
    Ok(())
}
/// Serialize every privileged system-config writer and repair operation on
/// the same cross-process lock. The lock lives beside the config so the
/// Control Manager, installer, and CLI helper coordinate on one inode.
#[cfg(not(any(kani, verus)))]
pub fn lock_system_config_updates(path: &Path) -> Result<std::fs::File, SetupError> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

    let parent = path
        .parent()
        .ok_or_else(|| SetupError::Command("system config path has no parent directory".into()))?;
    validate_root_owned_directory_chain(parent)?;
    let lock_path = parent.join(".gitrun.env.lock");
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&lock_path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.uid() != 0
        || metadata.permissions().mode() & 0o077 != 0
    {
        return Err(SetupError::Command(
            "system config update lock is not a private root-owned regular file".into(),
        ));
    }
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0 {
            return Ok(file);
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(SetupError::Io(error));
        }
    }
}

/// Keep the credential-bearing system configuration readable only by root.
/// Desktop and terminal UIs access it through the persistent Control Manager.
#[cfg(not(any(kani, verus)))]
pub fn secure_system_config_file(path: &Path, desktop_uid: Option<u32>) -> Result<(), SetupError> {
    secure_system_config_file_inner(path, desktop_uid, None)
}

#[cfg(not(any(kani, verus)))]
fn secure_system_config_file_snapshot(
    path: &Path,
    desktop_uid: Option<u32>,
    expected_contents: &[u8],
) -> Result<(), SetupError> {
    secure_system_config_file_inner(path, desktop_uid, Some(expected_contents))
}

#[cfg(not(any(kani, verus)))]
fn secure_system_config_file_inner(
    path: &Path,
    _desktop_uid: Option<u32>,
    expected_contents: Option<&[u8]>,
) -> Result<(), SetupError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let parent = path
        .parent()
        .ok_or_else(|| SetupError::Command("system config path has no parent directory".into()))?;
    validate_root_owned_directory_chain(parent)?;
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.nlink() != 1 {
        return Err(SetupError::Command(
            "system config must be a regular, single-link, non-symlink file".into(),
        ));
    }

    publish_root_owned_snapshot(
        path,
        Some(metadata.uid()),
        0,
        0,
        0o600,
        1024 * 1024,
        expected_contents,
    )?;

    let final_metadata = fs::symlink_metadata(path)?;
    if final_metadata.file_type().is_symlink()
        || !final_metadata.is_file()
        || final_metadata.uid() != 0
        || final_metadata.gid() != 0
        || final_metadata.permissions().mode() & 0o777 != 0o600
    {
        return Err(SetupError::Command(
            "system config ownership/permissions failed postcondition verification".into(),
        ));
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn chown_path(path: &Path, uid: u32) -> Result<(), SetupError> {
    let chown = trusted_command_path("chown")
        .ok_or_else(|| SetupError::MissingCommand("trusted chown executable".into()))?;
    run_command(Command::new(chown).arg(uid.to_string()).arg(path))
}

#[cfg(not(any(kani, verus)))]
fn valid_repo(value: &str) -> bool {
    let Some((owner, repo)) = value.split_once('/') else {
        return false;
    };
    !owner.is_empty()
        && !repo.is_empty()
        && owner
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        && repo
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

#[cfg(not(any(kani, verus)))]
fn supported_linux_architecture() -> bool {
    cfg!(target_arch = "x86_64") || cfg!(target_arch = "aarch64")
}

#[cfg(not(any(kani, verus)))]
fn running_as_root() -> bool {
    trusted_command_path("id")
        .and_then(|id| Command::new(id).arg("-u").output().ok())
        .is_some_and(|output| {
            output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "0"
        })
}

#[cfg(not(any(kani, verus)))]
fn trusted_command_path(name: &str) -> Option<&'static str> {
    match name {
        "docker" => Some("/usr/bin/docker"),
        "git" => Some("/usr/bin/git"),
        "systemctl" => Some("/usr/bin/systemctl"),
        "dpkg" => Some("/usr/bin/dpkg"),
        "dpkg-query" => Some("/usr/bin/dpkg-query"),
        "apt-get" => Some("/usr/bin/apt-get"),
        "getent" => Some("/usr/bin/getent"),
        "usermod" => Some("/usr/sbin/usermod"),
        "chown" => [
            "/usr/bin/chown",
            "/bin/chown",
            "/usr/sbin/chown",
            "/sbin/chown",
        ]
        .into_iter()
        .find(|path| {
            fs::metadata(path).is_ok_and(|metadata| {
                metadata.is_file()
                    && metadata.uid() == 0
                    && metadata.permissions().mode() & 0o022 == 0
                    && metadata.permissions().mode() & 0o111 != 0
            })
        }),
        "id" => ["/usr/bin/id", "/bin/id", "/usr/sbin/id", "/sbin/id"]
            .into_iter()
            .find(|path| {
                fs::metadata(path).is_ok_and(|metadata| {
                    metadata.is_file()
                        && metadata.uid() == 0
                        && metadata.permissions().mode() & 0o022 == 0
                        && metadata.permissions().mode() & 0o111 != 0
                })
            }),
        _ => None,
    }
}

#[cfg(not(any(kani, verus)))]
fn command_exists(name: &str) -> bool {
    let Some(path) = trusted_command_path(name) else {
        return false;
    };
    fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(any(kani, verus)))]
fn docker_daemon_ready() -> bool {
    Command::new("/usr/bin/docker")
        .arg("info")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(not(any(kani, verus)))]
fn docker_daemon_status() -> DependencyStatus {
    if docker_daemon_ready() {
        DependencyStatus {
            name: "docker daemon",
            available: true,
            version: None,
        }
    } else {
        DependencyStatus {
            name: "docker daemon",
            available: false,
            version: None,
        }
    }
}

#[cfg(not(any(kani, verus)))]
fn compose_ready() -> bool {
    Command::new("/usr/bin/docker")
        .args(["compose", "version"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(not(any(kani, verus)))]
fn compose_status() -> DependencyStatus {
    if compose_ready() {
        DependencyStatus {
            name: "docker compose",
            available: true,
            version: Command::new("/usr/bin/docker")
                .args(["compose", "version"])
                .output()
                .ok()
                .and_then(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .lines()
                        .next()
                        .map(str::to_owned)
                }),
        }
    } else {
        DependencyStatus {
            name: "docker compose",
            available: false,
            version: None,
        }
    }
}

#[cfg(not(any(kani, verus)))]
fn command_status(name: &'static str, args: &[&str]) -> DependencyStatus {
    let Some(path) = trusted_command_path(name) else {
        return DependencyStatus {
            name,
            available: false,
            version: None,
        };
    };
    match Command::new(path).args(args).output() {
        Ok(output) if output.status.success() => DependencyStatus {
            name,
            available: true,
            version: String::from_utf8_lossy(&output.stdout)
                .lines()
                .next()
                .map(str::to_owned),
        },
        _ => DependencyStatus {
            name,
            available: false,
            version: None,
        },
    }
}

#[cfg(not(any(kani, verus)))]
fn run_command(command: &mut Command) -> Result<(), SetupError> {
    let display = format!("{command:?}");
    let status = command.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(SetupError::Command(format!(
            "{display}: process exited with status {status}"
        )))
    }
}

/// Persist the dashboard-managed configuration fields to GitRun's env file.
/// Kept in the setup crate so GUI and CLI use one implementation.
#[cfg(not(any(kani, verus)))]
const MANAGED_CONFIG_KEYS: &[&str] = &[
    "GITRUN_REPOSITORIES",
    "GITRUN_MIN_RUNNERS",
    "GITRUN_MAX_RUNNERS",
    "GITRUN_IDLE_TIMEOUT",
    "GITRUN_POLL_INTERVAL",
    "GITRUN_RUNNER_IMAGE",
    "GITRUN_RUNNER_LABELS",
    "GITRUN_EPHEMERAL",
    "GITRUN_STATE_DIR",
    "GITRUN_LOG_DIR",
    "GITRUN_AUTO_CONTAINER_UPDATE",
    "GITRUN_CONTAINER_UPDATE_TIME",
    "GITRUN_AUTO_CONTAINER_RECOVERY",
    "GITRUN_CONTAINER_RECOVERY_COOLDOWN",
    "GITRUN_CONTAINER_CPUS",
    "GITRUN_CONTAINER_MEMORY",
    "GITRUN_CONTAINER_PIDS",
    "GITRUN_DISABLE_UPDATE",
    "GITRUN_SHARED_CACHE_VOLUME",
    "GITRUN_RUNNER_HOME_SIZE",
    "GITRUN_RUNNER_HOME_BACKEND",
    "GITRUN_GITHUB_CONNECT_TIMEOUT",
    "GITRUN_GITHUB_REQUEST_TIMEOUT",
    "GITRUN_VAULT_DIR",
    "GITRUN_VAULT_GROUPS",
    "GITRUN_GTUU_SCHEDULE_TIMEZONE",
    "GITRUN_GSR_DOCKER_SOCKET_HARDENING",
    "GITRUN_GSR_ALLOW_UNSAFE_RUNNER",
    "GITRUN_GSR_COMMAND_POLICY_ENABLED",
    "GITRUN_GSR_COMMAND_BASELINE_BLACKLIST_ENABLED",
    "GITRUN_GSR_COMMAND_BLACKLIST_ENABLED",
    "GITRUN_GSR_COMMAND_BLACKLIST",
    "GITRUN_GSR_COMMAND_WHITELIST_ENABLED",
    "GITRUN_GSR_COMMAND_WHITELIST",
    "GITRUN_GSR_EXECUTE_COMMAND_WHITELIST_ENABLED",
    "GITRUN_GSR_EXECUTE_COMMAND_WHITELIST",
    "GITRUN_GSR_VIOLATION_ACTION",
    "GITRUN_GSR_WORKFLOW_VALIDATION_ENABLED",
    "GITRUN_GSR_ZIZMOR_ENABLED",
    "GITRUN_GSR_ZIZMOR_LICENSE_ACCEPTED",
];

#[cfg(not(any(kani, verus)))]
fn config_env_values(config: &Config) -> Vec<(&'static str, String)> {
    vec![
        ("GITRUN_REPOSITORIES", config.repositories.join(",")),
        ("GITRUN_MIN_RUNNERS", config.min_runners.to_string()),
        ("GITRUN_MAX_RUNNERS", config.max_runners.to_string()),
        ("GITRUN_IDLE_TIMEOUT", config.idle_timeout.to_string()),
        ("GITRUN_POLL_INTERVAL", config.poll_interval.to_string()),
        ("GITRUN_RUNNER_IMAGE", config.runner_image.clone()),
        ("GITRUN_RUNNER_LABELS", config.runner_labels.clone()),
        ("GITRUN_EPHEMERAL", config.ephemeral.to_string()),
        ("GITRUN_STATE_DIR", config.state_dir.clone()),
        ("GITRUN_LOG_DIR", config.log_dir.clone()),
        (
            "GITRUN_AUTO_CONTAINER_UPDATE",
            config.auto_container_update.to_string(),
        ),
        (
            "GITRUN_CONTAINER_UPDATE_TIME",
            config.container_update_time.clone(),
        ),
        (
            "GITRUN_AUTO_CONTAINER_RECOVERY",
            config.auto_container_recovery.to_string(),
        ),
        (
            "GITRUN_CONTAINER_RECOVERY_COOLDOWN",
            config.container_recovery_cooldown.to_string(),
        ),
        ("GITRUN_CONTAINER_CPUS", config.container_cpus.clone()),
        ("GITRUN_CONTAINER_MEMORY", config.container_memory.clone()),
        ("GITRUN_CONTAINER_PIDS", config.container_pids_limit.clone()),
        (
            "GITRUN_DISABLE_UPDATE",
            config.runner_disable_update.to_string(),
        ),
        (
            "GITRUN_SHARED_CACHE_VOLUME",
            config.shared_cache_volume.clone(),
        ),
        ("GITRUN_RUNNER_HOME_SIZE", config.runner_home_size.clone()),
        (
            "GITRUN_RUNNER_HOME_BACKEND",
            config.runner_home_backend.clone(),
        ),
        (
            "GITRUN_GITHUB_CONNECT_TIMEOUT",
            config.github_connect_timeout.to_string(),
        ),
        (
            "GITRUN_GITHUB_REQUEST_TIMEOUT",
            config.github_request_timeout.to_string(),
        ),
        ("GITRUN_VAULT_DIR", config.vault_dir.clone()),
        ("GITRUN_VAULT_GROUPS", config.vault_group_membership.clone()),
        (
            "GITRUN_GTUU_SCHEDULE_TIMEZONE",
            config.gtuu_schedule_timezone.clone(),
        ),
        (
            "GITRUN_GSR_DOCKER_SOCKET_HARDENING",
            config.gsr_docker_socket_hardening.to_string(),
        ),
        (
            "GITRUN_GSR_ALLOW_UNSAFE_RUNNER",
            config.gsr_allow_unsafe_runner.to_string(),
        ),
        (
            "GITRUN_GSR_COMMAND_POLICY_ENABLED",
            config.gsr_command_policy_enabled.to_string(),
        ),
        (
            "GITRUN_GSR_COMMAND_BASELINE_BLACKLIST_ENABLED",
            config.gsr_command_baseline_blacklist_enabled.to_string(),
        ),
        (
            "GITRUN_GSR_COMMAND_BLACKLIST_ENABLED",
            config.gsr_command_blacklist_enabled.to_string(),
        ),
        (
            "GITRUN_GSR_COMMAND_BLACKLIST",
            config.gsr_command_blacklist.clone(),
        ),
        (
            "GITRUN_GSR_COMMAND_WHITELIST_ENABLED",
            config.gsr_command_whitelist_enabled.to_string(),
        ),
        (
            "GITRUN_GSR_COMMAND_WHITELIST",
            config.gsr_command_whitelist.clone(),
        ),
        (
            "GITRUN_GSR_EXECUTE_COMMAND_WHITELIST_ENABLED",
            config.gsr_execute_command_whitelist_enabled.to_string(),
        ),
        (
            "GITRUN_GSR_EXECUTE_COMMAND_WHITELIST",
            config.gsr_execute_command_whitelist.clone(),
        ),
        (
            "GITRUN_GSR_VIOLATION_ACTION",
            config.gsr_violation_action.clone(),
        ),
        (
            "GITRUN_GSR_WORKFLOW_VALIDATION_ENABLED",
            config.gsr_workflow_validation_enabled.to_string(),
        ),
        (
            "GITRUN_GSR_ZIZMOR_ENABLED",
            config.gsr_zizmor_enabled.to_string(),
        ),
        (
            "GITRUN_GSR_ZIZMOR_LICENSE_ACCEPTED",
            config.gsr_zizmor_license_accepted.to_string(),
        ),
    ]
}

#[cfg(not(any(kani, verus)))]
pub fn update_env_file(path: &Path, config: &Config) -> Result<(), String> {
    config.validate().map_err(|e| e.to_string())?;
    let original = read_existing_env_file(path)?;
    let values = config_env_values(config);

    // Environment-file values are emitted as one physical line per key.
    // Reject line breaks before writing so a GUI/config value can never
    // inject an additional environment variable or comment into gitrun.env.
    for (key, value) in &values {
        validate_env_file_value(key, value)?;
    }

    let managed: std::collections::BTreeSet<&str> = MANAGED_CONFIG_KEYS.iter().copied().collect();
    let mut seen = std::collections::BTreeSet::new();
    let mut output = Vec::new();

    for (line_index, line) in original.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            output.push(line.to_owned());
            continue;
        }
        let Some((raw_key, _)) = trimmed.split_once('=') else {
            return Err(format!(
                "invalid environment file syntax at line {}: expected KEY=VALUE",
                line_index + 1
            ));
        };
        let key = raw_key.trim();
        if !is_valid_env_key(key) {
            return Err(format!(
                "invalid environment variable name at line {}",
                line_index + 1
            ));
        }
        if managed.contains(key) {
            if let Some((_, value)) = values.iter().find(|(k, _)| *k == key) {
                if seen.insert(key) {
                    output.push(format!("{key}={value}"));
                }
                continue;
            }
        } else if !seen.insert(key) {
            return Err(format!(
                "duplicate unmanaged environment variable at line {}",
                line_index + 1
            ));
        }
        output.push(line.to_owned());
    }
    for (key, value) in &values {
        if !seen.contains(key) {
            output.push(format!("{key}={value}"));
        }
    }

    // Keep the writer's bound identical to Config::read_config_file:
    // accepting a larger output would publish a file the next config load
    // must reject. Check the complete UTF-8 byte sequence before replacement.
    let serialized = output.join("\n") + "\n";
    const MAX_CONFIG_FILE_BYTES: usize = 1024 * 1024;
    if serialized.len() > MAX_CONFIG_FILE_BYTES {
        return Err(format!(
            "configuration file exceeds the {MAX_CONFIG_FILE_BYTES}-byte limit"
        ));
    }

    // Reuse the same atomic 0600 writer used by bootstrap. In particular,
    // never create the temporary env file with the process umask/default
    // permissions: this file can contain the GitHub PAT.
    write_resource(path, &serialized, 0o600).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn is_valid_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_uppercase() || c == '_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

#[cfg(not(any(kani, verus)))]
fn read_existing_env_file(path: &Path) -> Result<String, String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::io::Read;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
        let mut file = options
            .open(path)
            .map_err(|error| format!("unable to read {}: {error}", path.display()))?;
        let metadata = file
            .metadata()
            .map_err(|error| format!("unable to inspect {}: {error}", path.display()))?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(format!(
                "refusing unsafe environment file {}",
                path.display()
            ));
        }
        let mut content = String::new();
        file.read_to_string(&mut content)
            .map_err(|error| format!("unable to read {}: {error}", path.display()))?;
        Ok(content)
    }
    #[cfg(not(unix))]
    {
        let metadata = fs::symlink_metadata(path)
            .map_err(|error| format!("unable to inspect {}: {error}", path.display()))?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(format!(
                "refusing unsafe environment file {}",
                path.display()
            ));
        }
        fs::read_to_string(path)
            .map_err(|error| format!("unable to read {}: {error}", path.display()))
    }
}

#[cfg(not(any(kani, verus)))]
fn validate_env_file_value(key: &str, value: &str) -> Result<(), String> {
    if value.contains('\n') || value.contains('\r') {
        return Err(format!("{key} must not contain newlines"));
    }
    Ok(())
}

#[cfg(test)]
#[cfg(not(any(kani, verus)))]
mod tests {
    use gitrun_platform::PackageManager;
    use std::path::Path;

    #[test]
    fn expected_systemd_resources_follow_the_installed_binary_path() {
        let resources = super::expected_native_service_resources(
            gitrun_platform::ServiceManager::Systemd,
            Path::new("/usr/bin/gitrun"),
        )
        .unwrap();
        assert_eq!(resources.len(), 3);
        assert!(resources[0]
            .1
            .contains("ExecStart=/usr/bin/gitrun scheduler"));
        assert!(resources[1]
            .1
            .contains("ExecStart=/usr/bin/gitrun gsr-watchdog"));
        assert!(resources[2]
            .1
            .contains("ExecStart=/usr/bin/gitrun control-manager"));
    }

    #[cfg(unix)]
    #[test]
    fn legacy_trusted_file_migration_replaces_inode_and_revokes_old_writer() {
        use std::io::{Seek, SeekFrom, Write};
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "gitrun-setup-atomic-migration-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("legacy.env");
        fs::write(&path, b"TRUSTED=value\n").unwrap();
        let old_inode = fs::metadata(&path).unwrap().ino();
        let mut stale_writer = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };

        publish_root_owned_snapshot(&path, Some(uid), uid, gid, 0o600, 1024, None).unwrap();

        let new_metadata = fs::metadata(&path).unwrap();
        assert_ne!(new_metadata.ino(), old_inode);
        assert_eq!(new_metadata.permissions().mode() & 0o777, 0o600);
        stale_writer.seek(SeekFrom::Start(0)).unwrap();
        stale_writer.write_all(b"ATTACKER=value\n").unwrap();
        stale_writer.sync_all().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"TRUSTED=value\n");
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn legacy_trusted_file_migration_rejects_oversized_snapshot() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "gitrun-setup-oversized-migration-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("legacy.env");
        fs::write(&path, b"12345").unwrap();
        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        assert!(publish_root_owned_snapshot(&path, Some(uid), uid, gid, 0o600, 4, None).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"12345");
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn account_cleanup_rejects_symlink_ancestors_without_touching_external_data() {
        use std::{
            fs,
            os::unix::fs::symlink,
            time::{SystemTime, UNIX_EPOCH},
        };
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("gitrun-uninstall-symlink-{nonce}"));
        let home = root.join("home");
        let outside = root.join("outside");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(outside.join("gitrun")).unwrap();
        let sentinel = outside.join("gitrun/keep.txt");
        fs::write(&sentinel, "must survive").unwrap();
        symlink(&outside, home.join(".config")).unwrap();

        remove_path_beneath_home(&home, ".config/gitrun").unwrap();

        assert_eq!(fs::read_to_string(&sentinel).unwrap(), "must survive");
        assert!(fs::symlink_metadata(home.join(".config"))
            .unwrap()
            .file_type()
            .is_symlink());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn account_cleanup_unlinks_leaf_symlink_without_following_target() {
        use std::{
            fs,
            os::unix::fs::symlink,
            time::{SystemTime, UNIX_EPOCH},
        };
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("gitrun-uninstall-leaf-link-{nonce}"));
        let home = root.join("home");
        let outside = root.join("outside.txt");
        fs::create_dir_all(home.join(".config")).unwrap();
        fs::write(&outside, "must survive").unwrap();
        symlink(&outside, home.join(".config/gitrun")).unwrap();

        remove_path_beneath_home(&home, ".config/gitrun").unwrap();

        assert_eq!(fs::read_to_string(outside).unwrap(), "must survive");
        assert!(fs::symlink_metadata(home.join(".config/gitrun")).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn account_cleanup_recursively_removes_real_gitrun_directory() {
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("gitrun-uninstall-tree-{nonce}"));
        let home = root.join("home");
        fs::create_dir_all(home.join(".config/gitrun/nested")).unwrap();
        fs::write(home.join(".config/gitrun/nested/state"), "gitrun").unwrap();

        remove_path_beneath_home(&home, ".config/gitrun").unwrap();

        assert!(!home.join(".config/gitrun").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn non_systemd_service_wrapper_loads_environment_and_dispatches_to_gitrun_cli() {
        let wrapper =
            gitrun_service_environment_wrapper(Path::new("/usr/local/bin/gitrun")).unwrap();
        assert!(wrapper.contains("export \"$key=$value\""));
        assert!(wrapper.contains("GITRUN_SERVICE_BINARY=/usr/local/bin/gitrun"));
        assert!(wrapper.contains("exec \"$executable\" \"$@\""));
        assert!(!wrapper.contains("gitrun-recovery"));
        assert!(!wrapper.contains(". /etc/gitrun/gitrun.env"));
        assert!(!wrapper.contains("eval "));
    }

    #[test]
    fn docker_engine_and_buildx_package_names_match_distribution_repositories() {
        assert_eq!(
            docker_packages(PackageManager::Dnf),
            ["moby-engine", "docker-compose"]
        );
        assert_eq!(
            buildx_packages(PackageManager::Dnf),
            &[&["docker-buildx"][..]]
        );
        assert_eq!(
            docker_packages(PackageManager::Apk),
            ["docker", "docker-cli-compose"]
        );
        assert_eq!(
            buildx_packages(PackageManager::Apk),
            &[&["docker-cli-buildx"][..]]
        );
    }

    #[test]
    fn package_install_commands_are_native_to_each_supported_distribution() {
        let cases = [
            (
                PackageManager::Apt,
                "/usr/bin/apt-get",
                vec!["install", "-y", "docker.io"],
            ),
            (
                PackageManager::Dnf,
                "/usr/bin/dnf",
                vec!["install", "-y", "moby-engine"],
            ),
            (
                PackageManager::Zypper,
                "/usr/bin/zypper",
                vec!["--non-interactive", "install", "--no-recommends", "docker"],
            ),
            (
                PackageManager::Pacman,
                "/usr/bin/pacman",
                vec!["-S", "--noconfirm", "--needed", "docker"],
            ),
            (
                PackageManager::Apk,
                "/sbin/apk",
                vec!["add", "--no-cache", "docker"],
            ),
            (
                PackageManager::Xbps,
                "/usr/bin/xbps-install",
                vec!["-Sy", "docker"],
            ),
            (
                PackageManager::Emerge,
                "/usr/bin/emerge",
                vec!["--ask=n", "docker"],
            ),
        ];

        for (manager, expected_program, expected_args) in cases {
            let packages = docker_packages(manager);
            let (program, args) = package_install_spec(manager, packages).unwrap();
            assert_eq!(program, expected_program, "wrong installer for {manager:?}");
            let mut expected = expected_args;
            expected.truncate(expected.len().saturating_sub(1));
            expected.extend_from_slice(packages);
            assert_eq!(
                args.iter().map(String::as_str).collect::<Vec<_>>(),
                expected,
                "wrong package arguments for {manager:?}"
            );
        }
    }

    #[test]
    fn docker_package_names_match_native_package_managers() {
        assert_eq!(
            docker_packages(PackageManager::Apt),
            ["docker.io", "docker-compose-v2"]
        );
        assert_eq!(
            docker_packages(PackageManager::Dnf),
            ["moby-engine", "docker-compose"]
        );
        assert_eq!(
            docker_packages(PackageManager::Pacman),
            ["docker", "docker-compose"]
        );
        assert_eq!(
            docker_packages(PackageManager::Apk),
            ["docker", "docker-cli-compose"]
        );
        assert_eq!(
            docker_packages(PackageManager::Xbps),
            ["docker", "docker-compose"]
        );
        assert!(docker_packages(PackageManager::Rpm).is_empty());
    }

    #[test]
    fn package_removal_commands_are_native_to_each_supported_manager() {
        let cases = [
            (
                PackageManager::Apt,
                "/usr/bin/apt-get",
                vec!["purge", "-y", "gitrun-server"],
            ),
            (
                PackageManager::Dnf,
                "/usr/bin/dnf",
                vec!["remove", "-y", "gitrun-server"],
            ),
            (
                PackageManager::Zypper,
                "/usr/bin/zypper",
                vec!["--non-interactive", "remove", "gitrun-server"],
            ),
            (
                PackageManager::Pacman,
                "/usr/bin/pacman",
                vec!["-Rns", "--noconfirm", "gitrun-server"],
            ),
            (
                PackageManager::Apk,
                "/sbin/apk",
                vec!["del", "gitrun-server"],
            ),
            (
                PackageManager::Xbps,
                "/usr/bin/xbps-remove",
                vec!["-y", "gitrun-server"],
            ),
            (
                PackageManager::Rpm,
                "/usr/bin/rpm",
                vec!["-e", "gitrun-server"],
            ),
        ];

        for (manager, expected_program, expected_args) in cases {
            let (program, args) = package_remove_spec(manager, "gitrun-server").unwrap();
            assert_eq!(program, expected_program, "wrong remover for {manager:?}");
            assert_eq!(
                args.iter().map(String::as_str).collect::<Vec<_>>(),
                expected_args,
                "wrong removal arguments for {manager:?}"
            );
        }
        assert!(package_remove_spec(PackageManager::Emerge, "gitrun-server").is_err());
    }

    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[cfg(unix)]
    #[test]
    fn ensure_directory_rejects_symlink_without_changing_target_permissions() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "gitrun-setup-directory-link-{}-{nonce}",
            std::process::id()
        ));
        let target = root.join("target");
        let link = root.join("vault");
        fs::create_dir_all(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        symlink(&target, &link).unwrap();

        assert!(ensure_directory(&link, 0o700).is_err());
        assert_eq!(
            fs::symlink_metadata(&target).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());

        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn github_app_key_is_opened_without_symlinks_and_hardened_to_0600() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "gitrun-private-key-test-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let key_path = root.join("app.pem");
        fs::write(&key_path, "test-private-key").unwrap();
        fs::set_permissions(&key_path, fs::Permissions::from_mode(0o644)).unwrap();

        let (canonical, contents) = secure_github_app_private_key(&key_path).unwrap();
        assert_eq!(contents, "test-private-key");
        assert_eq!(canonical, fs::canonicalize(&key_path).unwrap());
        assert_eq!(
            fs::metadata(&key_path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let link_path = root.join("app-link.pem");
        symlink(&key_path, &link_path).unwrap();
        assert!(secure_github_app_private_key(&link_path).is_err());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_the_debian_gitrun_compatibility_link_is_allowed_for_replacement() {
        assert!(is_expected_debian_gitrun_symlink(
            Path::new("/usr/local/bin/gitrun"),
            Path::new("/usr/bin/gitrun")
        ));
        assert!(!is_expected_debian_gitrun_symlink(
            Path::new("/usr/local/bin/gitrun"),
            Path::new("/tmp/untrusted-gitrun")
        ));
        assert!(!is_expected_debian_gitrun_symlink(
            Path::new("/usr/local/bin/other"),
            Path::new("/usr/bin/gitrun")
        ));
        assert!(!is_expected_debian_gitrun_symlink(
            Path::new("/usr/bin/gitrun"),
            Path::new("/usr/bin/gitrun")
        ));
    }

    #[test]
    fn systemd_unit_generation_uses_the_selected_trusted_install_path() {
        let template = "[Service]\nExecStart=/usr/local/bin/gitrun scheduler\n";
        assert_eq!(
            systemd_unit_for_binary(template, Path::new("/usr/bin/gitrun")).unwrap(),
            "[Service]\nExecStart=/usr/bin/gitrun scheduler\n"
        );
        assert!(systemd_unit_for_binary(template, Path::new("/tmp/gitrun")).is_err());
    }

    #[test]
    fn privileged_host_commands_use_fixed_paths_and_reject_unknown_names() {
        assert_eq!(trusted_command_path("docker"), Some("/usr/bin/docker"));
        assert_eq!(
            trusted_command_path("systemctl"),
            Some("/usr/bin/systemctl")
        );
        assert_eq!(trusted_command_path("dpkg"), Some("/usr/bin/dpkg"));
        assert_eq!(trusted_command_path("apt-get"), Some("/usr/bin/apt-get"));
        assert_eq!(trusted_command_path("id"), Some("/usr/bin/id"));
        assert_eq!(trusted_command_path("unknown-command"), None);
    }

    #[test]
    fn setup_flag_parser_accepts_only_the_expected_marker() {
        assert!(parse_setup_flag(
            "GITRUN_SETUP_COMPLETE=0123456789abcdef0123456789abcdef\n"
        ));
        assert!(!parse_setup_flag("GITRUN_SETUP_COMPLETE=not-hex\n"));
        assert!(!parse_setup_flag("OTHER=value\n"));
        assert!(!parse_setup_flag(
            "GITRUN_SETUP_COMPLETE=0123456789abcdef0123456789abcde\n"
        ));
    }

    #[test]
    fn generated_bootstrap_env_parses_and_validates_with_runtime_loader() {
        let path = std::env::temp_dir().join(format!(
            "gitrun-bootstrap-env-{}.env",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let rendered =
            render_bootstrap_config(&BootstrapAuth::Pat("test-token".into()), "owner/repository");
        assert!(rendered.starts_with("GITHUB_TOKEN=test-token\n"));

        // Every generated GITRUN_* variable must be consumed by the runtime
        // Config parser or explicitly owned by the updater.
        const EXTERNAL_RUNTIME_KEYS: &[&str] = &[
            "GITRUN_UPDATE_PUBLIC_KEY_HEX",
            "GITRUN_UPDATE_PUBLIC_KEY_ID",
            "GITRUN_UPDATE_SIGNATURE_REQUIRED",
        ];
        let parser = include_str!("../../gitrun-core/src/config.rs");
        let consumed_by_config: std::collections::BTreeSet<String> = parser
            .split("get(\"")
            .skip(1)
            .filter_map(|tail| tail.split_once('\"').map(|(key, _)| key.to_owned()))
            .collect();
        let external: std::collections::BTreeSet<&str> =
            EXTERNAL_RUNTIME_KEYS.iter().copied().collect();
        let unowned: Vec<String> = rendered
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(key, _)| key.trim())
            .filter(|key| key.starts_with("GITRUN_"))
            .filter(|key| !consumed_by_config.contains(*key) && !external.contains(*key))
            .map(str::to_owned)
            .collect();
        assert!(
            unowned.is_empty(),
            "setup-generated environment contains unowned variables: {unowned:?}"
        );
        assert!(!rendered
            .lines()
            .any(|line| line.starts_with("GITRUN_LOG_LEVEL=")));

        fs::write(&path, &rendered).unwrap();

        let config = Config::from_env_file(&path)
            .expect("setup-generated environment must parse through the production loader");
        config
            .validate()
            .expect("setup-generated environment must satisfy production validation");
        assert_eq!(config.repositories, vec!["owner/repository"]);
        assert_eq!(config.vault_dir, "/var/lib/gitrun/vault");
        assert!(config.gsr_docker_socket_hardening);
        assert!(config.runner_rootfs_read_only);
        assert!(rendered.contains("GITRUN_UPDATE_PUBLIC_KEY_HEX="));
        assert!(rendered.contains("GITRUN_UPDATE_PUBLIC_KEY_ID=gitrun-release-ed25519-v1"));
        assert!(rendered.contains("GITRUN_UPDATE_SIGNATURE_REQUIRED=true"));

        fs::remove_file(path).unwrap();
    }

    #[test]
    fn uninstaller_only_targets_gitrun_owned_docker_resources() {
        let source = include_str!("lib.rs");
        let uninstall = source
            .split("pub fn uninstall_linux()")
            .nth(1)
            .unwrap()
            .split("#[cfg(test)]\nmod tests")
            .next()
            .unwrap();
        assert!(uninstall.contains("label=gitrun.runner=true"));
        assert!(uninstall.contains("label=gitrun.shared=true"));
        assert!(uninstall.contains("label=gitrun.managed=true"));
        assert!(uninstall.contains("reference=gitrun-runner:*"));
        assert!(uninstall.contains("fn remove_gitrun_runner_containers_and_home_volumes()"));
        assert!(uninstall.contains("name.ends_with(\"-home\")"));
        assert!(!uninstall.contains("apt-get purge docker"));
        assert!(!uninstall.contains("remove_dir_all(Path::new(\"/var/lib/docker\"))"));
    }

    #[test]
    fn package_hook_does_not_recursively_call_dpkg_purge() {
        let source = include_str!("lib.rs");
        let uninstall = source
            .split("pub fn uninstall_linux()")
            .nth(1)
            .unwrap()
            .split("#[cfg(test)]\nmod tests")
            .next()
            .unwrap();
        let hook = source
            .split("pub fn uninstall_linux_package_hook()")
            .nth(1)
            .unwrap()
            .split("fn validate_uninstall_host()")
            .next()
            .unwrap();
        assert!(!hook.contains("dpkg"));
        assert!(uninstall.contains("package_remove_spec(manager, name)"));
        assert!(!hook.contains("package_remove_spec"));
        assert!(!hook.contains("dpkg"));
    }

    #[test]
    fn config_path_is_inside_config_dir() {
        assert_eq!(
            config_file_path(Path::new("/tmp/gitrun")),
            PathBuf::from("/tmp/gitrun/gitrun.env")
        );
    }

    #[test]
    fn dependency_report_has_required_tools() {
        let names: Vec<_> = check_dependencies().into_iter().map(|d| d.name).collect();
        assert!(
            names.contains(&"docker")
                && names.contains(&"docker daemon")
                && names.contains(&"docker compose")
                && names.contains(&"git")
        );
    }

    #[test]
    fn prepare_directories_rejects_file_as_config_dir() {
        let path = std::env::temp_dir().join(format!(
            "gitrun-setup-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(&path, "not a directory").unwrap();
        let config = Config::default();
        assert!(matches!(
            prepare_directories(&config, &path),
            Err(SetupError::InvalidConfigDir(_))
        ));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn setup_flag_trusted_permission_denial_is_not_misreported_as_incomplete() {
        assert!(setup_flag_contents_are_valid(Err(std::io::Error::from(
            std::io::ErrorKind::PermissionDenied
        ))));
        assert!(!setup_flag_contents_are_valid(Err(std::io::Error::from(
            std::io::ErrorKind::NotFound
        ))));
        assert!(!setup_flag_contents_are_valid(
            Ok("not-a-valid-flag".into())
        ));
        assert!(setup_flag_contents_are_valid(Ok(
            "GITRUN_SETUP_COMPLETE=0123456789abcdef0123456789abcdef\n".into()
        )));
    }

    #[test]
    fn legacy_config_is_not_promoted_before_state_path_validation_and_migration() {
        let source = include_str!("lib.rs");
        let repair = source
            .split("pub fn repair_installed_runtime_permissions")
            .nth(1)
            .unwrap()
            .split("fn repair_system_runtime_directory")
            .next()
            .unwrap();
        let snapshot = repair
            .find("Config::read_env_file_contents(config_path)")
            .unwrap();
        let parse = repair
            .find("Config::from_env_contents(&config_snapshot)")
            .unwrap();
        let path_policy = repair
            .find("state_dir != Path::new(\"/var/lib/gitrun\")")
            .unwrap();
        let settings_preflight = repair.find("fs::symlink_metadata(&settings_path)").unwrap();
        let state_migration = repair
            .find("repair_system_runtime_directory(&state_dir, desktop_uid)")
            .unwrap();
        let settings_migration = repair
            .find("secure_system_settings_file_locked(&settings_path, desktop_uid, policy_lock)")
            .unwrap();
        let config_promotion = repair
            .find("secure_system_config_file_snapshot(config_path, desktop_uid, config_snapshot.as_bytes())")
            .unwrap();

        assert!(snapshot < parse);
        assert!(parse < path_policy);
        assert!(path_policy < settings_preflight);
        assert!(settings_preflight < state_migration);
        assert!(state_migration < settings_migration);
        assert!(settings_migration < config_promotion);
    }

    #[test]
    fn runtime_directory_migration_only_accepts_root_or_known_legacy_owner() {
        assert!(trusted_legacy_state_owner(0, None));
        assert!(trusted_legacy_state_owner(1000, Some(1000)));
        assert!(!trusted_legacy_state_owner(1001, Some(1000)));
        assert!(!trusted_legacy_state_owner(1000, None));
    }

    #[test]
    fn runtime_directory_migration_rejects_unsafe_paths() {
        assert!(validate_runtime_directory_path(Path::new("var/lib/gitrun")).is_err());
        assert!(validate_runtime_directory_path(Path::new("/")).is_err());
        assert!(validate_runtime_directory_path(Path::new("/var/lib/../etc")).is_err());
        assert!(validate_runtime_directory_path(Path::new("/var/lib/gitrun")).is_ok());
    }

    #[test]
    fn validates_repositories() {
        assert!(valid_repo("Vider06/GitRun"));
        assert!(!valid_repo("bad"));
        assert!(!valid_repo("/repo"));
    }

    #[test]
    fn rejects_newline_in_bootstrap_secret() {
        assert!(validate_env_value("token\nINJECTED=value", "GITHUB_TOKEN").is_err());
    }

    #[test]
    fn update_env_file_preserves_unmanaged_and_updates_managed_values() {
        let path = std::env::temp_dir().join(format!(
            "gitrun-setup-update-{}.env",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(
            &path,
            "GITRUN_MIN_RUNNERS=1\nUNMANAGED=value\nGITRUN_GSR_VIOLATION_ACTION=kill\n",
        )
        .unwrap();

        let config = Config {
            min_runners: 4,
            max_runners: 6,
            gsr_violation_action: "log_only".into(),
            ..Default::default()
        };

        update_env_file(&path, &config).unwrap();
        let content = fs::read_to_string(&path).unwrap();

        assert!(content.contains("GITRUN_MIN_RUNNERS=4"));
        assert!(content.contains("GITRUN_MAX_RUNNERS=6"));
        assert!(content.contains("GITRUN_GSR_VIOLATION_ACTION=log_only"));
        assert!(content.contains("UNMANAGED=value"));
        assert!(!content.contains("GITRUN_MIN_RUNNERS=1"));

        fs::remove_file(path).unwrap();
    }

    #[test]
    fn update_env_file_collapses_managed_duplicates_and_rejects_unmanaged_duplicates() {
        let path = std::env::temp_dir().join(format!(
            "gitrun-setup-update-duplicates-{}.env",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(
            &path,
            "GITRUN_MIN_RUNNERS=1\nGITRUN_MIN_RUNNERS=2\nUNMANAGED=value\n",
        )
        .unwrap();
        update_env_file(&path, &Config::default()).unwrap();
        let content = fs::read_to_string(&path).unwrap();
        assert_eq!(content.matches("GITRUN_MIN_RUNNERS=").count(), 1);
        assert!(content.contains("UNMANAGED=value"));
        fs::write(&path, "UNMANAGED=one\nUNMANAGED=two\n").unwrap();
        assert!(update_env_file(&path, &Config::default())
            .unwrap_err()
            .contains("duplicate unmanaged"));
        let _ = fs::remove_file(path);
    }

    #[cfg(unix)]
    #[test]
    fn update_env_file_rejects_symlink_path() {
        use std::os::unix::fs::symlink;
        let path = std::env::temp_dir().join(format!(
            "gitrun-setup-update-symlink-{}.env",
            std::process::id()
        ));
        let target = path.with_extension("target");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&target);
        fs::write(&target, "GITRUN_MIN_RUNNERS=1\n").unwrap();
        symlink(&target, &path).unwrap();
        assert!(update_env_file(&path, &Config::default())
            .unwrap_err()
            .contains("unable to read"));
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&target);
    }

    #[test]
    fn update_env_file_rejects_newline_in_managed_value() {
        let path = std::env::temp_dir().join(format!(
            "gitrun-setup-update-newline-{}.env",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(&path, "GITRUN_REPOSITORIES=owner/repo\n").unwrap();

        let config = Config {
            runner_labels: "self-hosted\nINJECTED=value".into(),
            ..Default::default()
        };

        let error = update_env_file(&path, &config).unwrap_err();
        assert!(error.contains("GITRUN_RUNNER_LABELS must not contain newlines"));
        fs::remove_file(path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn reinstall_preflight_rejects_hardlinked_settings_before_teardown() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "gitrun-reinstall-preflight-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let settings = root.join("gitrun.env");
        let lock = root.join("gitrun.env.lock");
        fs::write(&settings, b"SAFE=value\n").unwrap();
        fs::write(&lock, b"").unwrap();
        let uid = fs::metadata(&root).unwrap().uid();
        let (gid, settings_mode) = if uid == 0 {
            (0, 0o600)
        } else {
            (super::primary_gid_for_uid(uid).unwrap(), 0o640)
        };
        fs::set_permissions(&settings, fs::Permissions::from_mode(settings_mode)).unwrap();
        fs::set_permissions(&lock, fs::Permissions::from_mode(0o600)).unwrap();
        use std::os::unix::ffi::OsStrExt;
        let settings_path = std::ffi::CString::new(settings.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::chown(settings_path.as_ptr(), uid, gid) }, 0);
        assert!(super::preflight_reinstall_path(&root, "state directory", true, Some(uid)).is_ok());
        assert!(
            super::preflight_reinstall_path(&settings, "settings file", false, Some(uid)).is_ok()
        );
        assert!(super::preflight_reinstall_path(&lock, "settings lock", false, Some(uid)).is_ok());

        let hard_link = root.join("settings-alias");
        fs::hard_link(&settings, &hard_link).unwrap();
        assert!(
            super::preflight_reinstall_path(&settings, "settings file", false, Some(uid)).is_err(),
            "a hard-linked settings file must fail preflight"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reinstall_settings_group_modes_are_strict_and_support_desktop_private_groups() {
        assert!(settings_group_is_supported(0o600, 0, None, false));
        assert!(settings_group_is_supported(0o600, 0, Some(1000), false));
        assert!(settings_group_is_supported(0o600, 4242, Some(1000), true));
        assert!(!settings_group_is_supported(0o600, 4242, Some(1000), false));
        assert!(settings_group_is_supported(0o640, 1000, Some(1000), false));
        assert!(!settings_group_is_supported(0o640, 1000, None, true));
        assert!(!settings_group_is_supported(0o640, 0, Some(1000), true));
        assert!(settings_group_is_supported(0o600, 1000, Some(1000), false));
    }

    #[test]
    fn reinstall_settings_preflight_precedes_service_teardown() {
        let source = include_str!("lib.rs");
        let reinstall = source
            .split("pub fn reinstall_linux_with_auth")
            .nth(1)
            .expect("reinstall implementation");
        let preflight = reinstall
            .find("preflight_reinstall_path")
            .expect("settings preflight call");
        let teardown = reinstall
            .find("stop_gitrun_services()")
            .expect("service teardown call");
        assert!(preflight < teardown);
    }

    #[test]
    fn non_systemd_service_wrapper_uses_the_validated_binary_path() {
        let local = gitrun_service_environment_wrapper(Path::new("/usr/local/bin/gitrun")).unwrap();
        assert!(local.contains("GITRUN_SERVICE_BINARY=/usr/local/bin/gitrun"));
        let package = gitrun_service_environment_wrapper(Path::new("/usr/bin/gitrun")).unwrap();
        assert!(package.contains("GITRUN_SERVICE_BINARY=/usr/bin/gitrun"));
        assert!(gitrun_service_environment_wrapper(Path::new("/tmp/gitrun")).is_err());
    }

    #[test]
    fn scheduler_service_definitions_set_home_for_vm_storage() {
        assert!(super::resources::SYSTEMD_SERVICE.contains("Environment=HOME=/root"));
        assert!(super::resources::SYSTEMD_SERVICE_DIRECT.contains("Environment=HOME=/root"));
        assert!(super::resources::GITRUN_SERVICE.contains("export HOME=/root"));
    }

    #[cfg(unix)]
    #[test]
    fn update_env_file_writes_config_with_private_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let path = std::env::temp_dir().join(format!(
            "gitrun-setup-update-mode-{}.env",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(&path, "GITRUN_MIN_RUNNERS=1\n").unwrap();

        let config = Config::default();
        update_env_file(&path, &config).unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        fs::remove_file(path).unwrap();
    }
}

#[cfg(test)]
#[cfg(not(any(kani, verus)))]
mod runner_image_refresh_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn unique_test_root(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "gitrun-runner-refresh-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn fake_docker(
        root: &Path,
        old_fingerprint: &str,
        built_fingerprint: &str,
        entrypoint: &str,
        build_status: i32,
        smoke_status: i32,
    ) -> (PathBuf, PathBuf) {
        let executable = root.join("fake-docker");
        let log = root.join("docker.log");
        let script = format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> "{log}"
case "$1:$2" in
  image:inspect)
    case "$*" in
      *io.gitrun.runner.build-input-sha256*)
        case "$*" in
          *gitrun-build-*) printf '%s\n' '{built_fingerprint}' ;;
          *) printf '%s\n' '{old_fingerprint}' ;;
        esac
        ;;
      *Config.Entrypoint*) printf '%s\n' '{entrypoint}' ;;
      *) printf '%s\n' '{old_fingerprint}' ;;
    esac
    ;;
  buildx:build) exit {build_status} ;;
  run:--rm) exit {smoke_status} ;;
esac
exit 0
"#,
            log = log.display(),
            old_fingerprint = old_fingerprint,
            built_fingerprint = built_fingerprint,
            entrypoint = entrypoint,
            build_status = build_status,
            smoke_status = smoke_status,
        );
        fs::write(&executable, script).unwrap();
        let mut permissions = fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&executable, permissions).unwrap();
        (executable, log)
    }

    fn expected_fingerprint() -> String {
        let dockerfile = resources::runner_dockerfile_for_profile("workbench").unwrap();
        runner_build_fingerprint(
            "workbench",
            &dockerfile,
            resources::RUNNER_ENTRYPOINT,
            resources::RUNNER_BUILD_FILES,
        )
    }

    #[test]
    fn identical_release_inputs_skip_rebuild() {
        let root = unique_test_root("unchanged");
        let fingerprint = expected_fingerprint();
        let (docker, log) = fake_docker(
            &root,
            &fingerprint,
            &fingerprint,
            r#"["/bin/bash.gitrun-real","/entrypoint.sh"]"#,
            0,
            0,
        );
        let result = refresh_local_runner_image_if_stale_at_with_force(
            "gitrun-runner:latest",
            &root,
            &docker,
            false,
        );
        assert!(!result.unwrap());
        let commands = fs::read_to_string(&log).unwrap();
        assert!(!commands.contains("buildx build"));
        assert!(!commands.lines().any(|line| line.starts_with("tag ")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn changed_dockerfile_entrypoint_or_build_context_changes_fingerprint() {
        let files = [("Cargo.toml", "member-a", 0o644)];
        let original = runner_build_fingerprint("workbench", "FROM pinned", "#!/bin/bash", &files);
        assert_ne!(
            original,
            runner_build_fingerprint("workbench", "FROM newer-pinned", "#!/bin/bash", &files)
        );
        assert_ne!(
            original,
            runner_build_fingerprint("workbench", "FROM pinned", "#!/bin/bash -e", &files)
        );
        assert_ne!(
            original,
            runner_build_fingerprint(
                "workbench",
                "FROM pinned",
                "#!/bin/bash",
                &[("Cargo.toml", "member-b", 0o644)]
            )
        );
    }

    #[test]
    fn failed_build_never_promotes_the_temporary_image() {
        let root = unique_test_root("failed-build");
        let fingerprint = expected_fingerprint();
        let (docker, log) = fake_docker(
            &root,
            "old-fingerprint",
            &fingerprint,
            r#"["/bin/bash.gitrun-real","/entrypoint.sh"]"#,
            47,
            0,
        );
        let result = refresh_local_runner_image_if_stale_at_with_force(
            "gitrun-runner:latest",
            &root,
            &docker,
            false,
        );
        assert!(result.is_err());
        let commands = fs::read_to_string(&log).unwrap();
        assert!(commands.contains("buildx build"));
        assert!(!commands.lines().any(|line| line.starts_with("tag ")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn wrong_entrypoint_never_promotes_the_temporary_image() {
        let root = unique_test_root("wrong-entrypoint");
        let fingerprint = expected_fingerprint();
        let (docker, log) = fake_docker(
            &root,
            "old-fingerprint",
            &fingerprint,
            r#"["/entrypoint.sh"]"#,
            0,
            0,
        );
        let result = refresh_local_runner_image_if_stale_at_with_force(
            "gitrun-runner:latest",
            &root,
            &docker,
            false,
        );
        assert!(result.is_err());
        let commands = fs::read_to_string(&log).unwrap();
        assert!(!commands.lines().any(|line| line.starts_with("run --rm")));
        assert!(!commands.lines().any(|line| line.starts_with("tag ")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn validated_runtime_bootstrap_is_promoted() {
        let root = unique_test_root("validated");
        let fingerprint = expected_fingerprint();
        let (docker, log) = fake_docker(
            &root,
            "old-fingerprint",
            &fingerprint,
            r#"["/bin/bash.gitrun-real","/entrypoint.sh"]"#,
            0,
            0,
        );
        let result = refresh_local_runner_image_if_stale_at_with_force(
            "gitrun-runner:latest",
            &root,
            &docker,
            false,
        );
        assert!(result.unwrap());
        let commands = fs::read_to_string(&log).unwrap();
        assert!(commands.lines().any(|line| line.starts_with("run --rm")));
        assert!(commands.lines().any(|line| line.starts_with("tag ")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn registry_images_stay_on_the_digest_update_path() {
        assert!(
            !refresh_local_runner_image_if_stale("ghcr.io/vider06/gitrun-runner:stable").unwrap()
        );
    }
}

#[cfg(all(test, unix, not(any(kani, verus))))]
mod github_app_key_path_security_tests {
    use super::secure_github_app_private_key;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn canonical_newline_path_is_rejected_before_chmod() {
        let root = std::env::temp_dir().join(format!(
            "gitrun-app-key-newline-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let directory = root.join("parent\nGITRUN_GITHUB_APP_PRIVATE_KEY_PATH=/etc/shadow");
        std::fs::create_dir_all(&directory).unwrap();
        let key = directory.join("app.pem");
        std::fs::write(&key, "not-a-real-key").unwrap();
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();

        let error = secure_github_app_private_key(&key)
            .expect_err("canonical path containing a newline must be rejected");
        assert!(
            error
                .to_string()
                .contains("canonical GitHub App private key path"),
            "unexpected error: {error}"
        );
        let mode = std::fs::metadata(&key).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644, "rejected path must not be chmodded");

        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(all(test, unix, not(any(kani, verus))))]
mod runit_service_link_tests {
    use super::expected_runit_service_link;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn only_the_expected_runit_service_symlink_is_considered_managed() {
        let root = std::env::temp_dir().join(format!(
            "gitrun-runit-link-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();

        let link = root.join("gitrun-control");
        symlink("/etc/sv/gitrun-control", &link).unwrap();
        assert!(expected_runit_service_link(&link, "gitrun-control"));

        fs::remove_file(&link).unwrap();
        symlink("/tmp/untrusted-service", &link).unwrap();
        assert!(!expected_runit_service_link(&link, "gitrun-control"));

        fs::remove_file(&link).unwrap();
        fs::create_dir(&link).unwrap();
        assert!(!expected_runit_service_link(&link, "gitrun-control"));

        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(kani)]
mod kani_verification {
    use super::{parse_setup_flag, setup_nonce_byte_is_hex, setup_nonce_is_valid};

    #[kani::proof]
    fn setup_nonce_hex_alphabet_is_exact() {
        let byte: u8 = kani::any();
        assert_eq!(setup_nonce_byte_is_hex(byte), byte.is_ascii_hexdigit());
    }

    #[kani::proof]
    fn setup_complete_flag_requires_exact_prefix_and_32_hex_bytes() {
        assert!(parse_setup_flag(
            "GITRUN_SETUP_COMPLETE=0123456789abcdefABCDEF0123456789\n"
        ));
        assert!(parse_setup_flag(
            "GITRUN_SETUP_COMPLETE=00000000000000000000000000000000"
        ));
        assert!(!parse_setup_flag("GITRUN_SETUP_COMPLETE="));
        assert!(!parse_setup_flag(
            "GITRUN_SETUP_COMPLETE=0123456789abcdef0123456789abcde"
        ));
        assert!(!parse_setup_flag(
            "GITRUN_SETUP_COMPLETE=0123456789abcdef0123456789abcdef0"
        ));
        assert!(!parse_setup_flag("OTHER=0123456789abcdef0123456789abcdef"));
        assert!(!parse_setup_flag(
            "GITRUN_SETUP_COMPLETE=0123456789abcdef0123456789abcdeg"
        ));
        assert!(setup_nonce_is_valid("0123456789abcdef0123456789ABCDEF"));
        let short_nonce = "a".repeat(31);
        assert!(!setup_nonce_is_valid(&short_nonce));
    }
}

#[cfg(verus)]
mod verus_verification {
    use super::setup_nonce_byte_is_hex_spec;
    use vstd::prelude::*;

    verus! {
        proof fn setup_nonce_hex_alphabet_is_exact(byte: u8)
            ensures setup_nonce_byte_is_hex_spec(byte)
            == ((byte >= b'0' && byte <= b'9')
                || (byte >= b'a' && byte <= b'f')
                || (byte >= b'A' && byte <= b'F')),
        {
        }
    }
}

#[cfg(all(test, unix, not(any(kani, verus))))]
mod service_status_tests {
    use super::{runit_status_is_running, service_status_is_active};
    use gitrun_platform::ServiceManager;

    #[test]
    fn systemd_uses_active_state_instead_of_success_exit_code() {
        assert!(service_status_is_active(
            ServiceManager::Systemd,
            true,
            b"active\n"
        ));
        assert!(!service_status_is_active(
            ServiceManager::Systemd,
            true,
            b"inactive\n"
        ));
        assert!(!service_status_is_active(
            ServiceManager::Systemd,
            true,
            b"failed\n"
        ));
        assert!(!service_status_is_active(
            ServiceManager::Systemd,
            false,
            b"active\n"
        ));
    }

    #[test]
    fn openrc_requires_a_successful_status_command() {
        assert!(service_status_is_active(ServiceManager::OpenRc, true, b""));
        assert!(!service_status_is_active(
            ServiceManager::OpenRc,
            false,
            b""
        ));
    }

    #[test]
    fn runit_requires_a_run_status() {
        assert!(runit_status_is_running(
            b"run: /var/service/gitrun-control: (pid 123) 10s"
        ));
        assert!(!runit_status_is_running(
            b"down: /var/service/gitrun-control: 0s"
        ));
        assert!(!runit_status_is_running(
            b"fail: /var/service/gitrun-control: unable to change to service directory"
        ));
        assert!(!runit_status_is_running(
            b"down: /var/service/gitrun-control: 0s\nrun: /var/service/gitrun-control/log: (pid 42) 5s"
        ));
    }
}

#[cfg(kani)]
#[allow(dead_code)]
fn main() {}

#[cfg(verus)]
fn main() {}

#[cfg(test)]
mod control_manager_first_activation_tests {
    use super::{
        control_manager_first_activation_required, control_manager_migration_should_record,
    };

    #[test]
    fn activates_a_legacy_configured_host_when_the_scheduler_is_running() {
        assert!(control_manager_first_activation_required(
            true,
            false,
            Some("legacy"),
            false
        ));
    }

    #[test]
    fn preserves_a_previously_disabled_control_manager() {
        assert!(!control_manager_first_activation_required(
            true,
            false,
            Some("disabled"),
            false
        ));
        assert!(control_manager_migration_should_record(
            true,
            false,
            Some("disabled"),
            false
        ));
    }

    #[test]
    fn restores_a_previously_enabled_service_if_package_upgrade_removed_its_link() {
        assert!(control_manager_first_activation_required(
            true,
            false,
            Some("enabled"),
            false
        ));
    }

    #[test]
    fn does_not_restart_an_enabled_service_with_its_activation_link() {
        assert!(!control_manager_first_activation_required(
            true,
            false,
            Some("enabled"),
            true
        ));
    }

    #[test]
    fn defers_legacy_activation_until_the_scheduler_is_running() {
        assert!(!control_manager_first_activation_required(
            false,
            false,
            Some("legacy"),
            false
        ));
        assert!(!control_manager_migration_should_record(
            false,
            false,
            Some("legacy"),
            false
        ));
    }

    #[test]
    fn does_not_guess_when_the_package_pre_upgrade_hook_did_not_run() {
        assert!(!control_manager_first_activation_required(
            true, false, None, false
        ));
    }

    #[test]
    fn existing_migration_marker_prevents_reactivation() {
        assert!(!control_manager_first_activation_required(
            true,
            true,
            Some("legacy"),
            false
        ));
    }
}
