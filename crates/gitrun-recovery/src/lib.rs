#[cfg(verus)]
use vstd::prelude::{verus_spec, verus_verify};

#[allow(unused_imports)]
use vstd::prelude::*;

pub mod json_recovery;
#[cfg(all(feature = "desktop", not(any(kani, verus))))]
pub mod ui;
#[cfg(not(any(kani, verus)))]
pub use json_recovery::{
    run_json_recovery_action, run_json_recovery_root_action, JsonRecoveryAction, JsonRecoveryReport,
};

#[cfg(not(any(kani, verus)))]
use gitrun_core::{Config, StateError, StateStore};
#[cfg(not(any(kani, verus)))]
use gitrun_setup::InstallationState;
#[cfg(not(any(kani, verus)))]
use serde::{Deserialize, Serialize};
#[cfg(not(any(kani, verus)))]
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(not(any(kani, verus)))]
const SYSTEMD_UNIT: &str = include_str!("../../../systemd/gitrun.service");
#[cfg(not(any(kani, verus)))]
const GSR_SYSTEMD_UNIT: &str = include_str!("../../../systemd/gitrun-gsr.service");
#[cfg(not(any(kani, verus)))]
const CONTROL_SYSTEMD_UNIT: &str = include_str!("../../../systemd/gitrun-control.service");
#[cfg(not(any(kani, verus)))]
const OPENRC_GITRUN: &str = include_str!("../../../packaging/openrc/gitrun");
#[cfg(not(any(kani, verus)))]
const OPENRC_GITRUN_GSR: &str = include_str!("../../../packaging/openrc/gitrun-gsr");
#[cfg(not(any(kani, verus)))]
const OPENRC_GITRUN_CONTROL: &str = include_str!("../../../packaging/openrc/gitrun-control");
#[cfg(not(any(kani, verus)))]
const RUNIT_GITRUN_RUN: &str = include_str!("../../../packaging/runit/gitrun/run");
#[cfg(not(any(kani, verus)))]
const RUNIT_GITRUN_LOG_RUN: &str = include_str!("../../../packaging/runit/gitrun/log/run");
#[cfg(not(any(kani, verus)))]
const RUNIT_GITRUN_GSR_RUN: &str = include_str!("../../../packaging/runit/gitrun-gsr/run");
#[cfg(not(any(kani, verus)))]
const RUNIT_GITRUN_GSR_LOG_RUN: &str = include_str!("../../../packaging/runit/gitrun-gsr/log/run");
#[cfg(not(any(kani, verus)))]
const RUNIT_GITRUN_CONTROL_RUN: &str = include_str!("../../../packaging/runit/gitrun-control/run");
#[cfg(not(any(kani, verus)))]
const RUNIT_GITRUN_CONTROL_LOG_RUN: &str =
    include_str!("../../../packaging/runit/gitrun-control/log/run");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(any(kani, verus)), derive(Serialize, Deserialize))]
#[cfg_attr(verus, verus_verify)]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

#[cfg_attr(verus, verus_verify(dual_spec, closed))]
#[cfg_attr(verus, verus_spec(returns severity == Severity::Critical))]
pub(crate) fn recovery_severity_is_critical(severity: Severity) -> bool {
    matches!(severity, Severity::Critical)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub struct RecoveryIssue {
    pub code: String,
    pub severity: Severity,
    pub title: String,
    pub detail: String,
    pub repairable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg(not(any(kani, verus)))]
pub struct UpdateStatus {
    pub checked: bool,
    pub available: bool,
    pub current_version: String,
    pub target_version: Option<String>,
    pub applied: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub struct RecoveryReport {
    pub healthy: bool,
    pub version: String,
    pub config_path: Option<String>,
    pub gitrun_binary: Option<String>,
    pub config_ok: bool,
    pub state_ok: bool,
    pub docker_ok: bool,
    pub service_unit_ok: bool,
    pub update: UpdateStatus,
    pub issues: Vec<RecoveryIssue>,
}

#[cfg(not(any(kani, verus)))]
impl RecoveryReport {
    pub fn has_critical(&self) -> bool {
        self.issues
            .iter()
            .any(|issue| recovery_severity_is_critical(issue.severity))
    }
}

#[cfg(not(any(kani, verus)))]
pub fn inspect() -> RecoveryReport {
    let version = current_version();
    let config_path = configured_config_file();
    let mut issues = Vec::new();

    let config = match config_path.as_deref() {
        Some(path) => match Config::from_env_file(path) {
            Ok(config) => Some(config),
            Err(error) => {
                issues.push(RecoveryIssue {
                    code: "config-invalid".into(),
                    severity: Severity::Critical,
                    title: "Configuration is invalid".into(),
                    detail: error.to_string(),
                    repairable: true,
                });
                None
            }
        },
        None => None,
    };

    if config_path.is_none() {
        issues.push(RecoveryIssue {
            code: "config-missing".into(),
            severity: Severity::Warning,
            title: "GitRun is not configured yet".into(),
            detail: "No persistent gitrun.env was found.".into(),
            repairable: true,
        });
    }

    if matches!(
        gitrun_setup::installation_state(),
        InstallationState::Incomplete
    ) {
        issues.push(RecoveryIssue {
            code: "setup-incomplete".into(),
            severity: Severity::Critical,
            title: "GitRun setup is incomplete".into(),
            detail: "The setup completion flag does not match the installed configuration. Recovery is required before GitRun can start normally.".into(),
            repairable: true,
        });
    }

    let binary = find_gitrun_binary();
    if binary.is_none() {
        issues.push(RecoveryIssue {
            code: "binary-missing".into(),
            severity: Severity::Critical,
            title: "GitRun executable is missing".into(),
            detail: "The installed GitRun CLI could not be found.".into(),
            repairable: true,
        });
    } else if config.is_some() {
        let path = binary.as_deref().expect("binary already checked");
        if let Err(error) =
            gitrun_updater::health_check_installed_binary(path, config_path.as_deref())
        {
            issues.push(RecoveryIssue {
                code: "binary-unhealthy".into(),
                severity: Severity::Critical,
                title: "GitRun executable failed its health check".into(),
                detail: error.to_string(),
                repairable: true,
            });
        }
    }

    let state_dir = config
        .as_ref()
        .map(|value| PathBuf::from(&value.state_dir))
        .unwrap_or_else(|| PathBuf::from("/var/lib/gitrun"));
    let store = StateStore::new(&state_dir);

    let state_ok = match store.read_health() {
        Ok(Some(report)) if !report.healthy => {
            issues.push(RecoveryIssue {
                code: "previous-health-failed".into(),
                severity: Severity::Warning,
                title: "GitRun recorded an unhealthy previous startup".into(),
                detail: report.message,
                repairable: false,
            });
            true
        }
        Ok(Some(_)) | Ok(None) => true,
        Err(error) if is_protected_state_permission(&error) => {
            issues.push(RecoveryIssue {
                code: "health-state-protected".into(),
                severity: Severity::Info,
                title: "Health state is protected".into(),
                detail: "The desktop user cannot read the root-owned health record; its contents were not inspected. This is expected for a privileged system installation.".into(),
                repairable: false,
            });
            // Lack of desktop read access is not evidence of corruption or a
            // failed scheduler preflight. Root-side startup checks read it.
            true
        }
        Err(error) => {
            issues.push(RecoveryIssue {
                code: "health-corrupt".into(),
                severity: Severity::Critical,
                title: "Health state cannot be read".into(),
                detail: error.to_string(),
                repairable: true,
            });
            false
        }
    };

    match store.read_last_crash() {
        Ok(Some(crash)) if !crash.trim().is_empty() => {
            issues.push(RecoveryIssue {
                code: "previous-crash".into(),
                severity: if state_ok {
                    Severity::Info
                } else {
                    Severity::Warning
                },
                title: "A previous GitRun failure was recorded".into(),
                detail: crash.trim().to_owned(),
                repairable: false,
            });
        }
        Ok(Some(_)) | Ok(None) => {}
        Err(error) if is_protected_state_permission(&error) => {
            issues.push(RecoveryIssue {
                code: "crash-record-protected".into(),
                severity: Severity::Info,
                title: "Previous crash record is protected".into(),
                detail: "The desktop user cannot read the root-owned crash record; its contents were not inspected. Review it from an administrator shell if needed.".into(),
                repairable: false,
            });
        }
        Err(error) => {
            issues.push(RecoveryIssue {
                code: "crash-log-unreadable".into(),
                severity: Severity::Warning,
                title: "Previous crash record cannot be read".into(),
                detail: error.to_string(),
                repairable: false,
            });
        }
    }

    let docker_ok = command_succeeds("docker", &["info"]);
    if !docker_ok {
        issues.push(RecoveryIssue {
            code: "docker-unavailable".into(),
            severity: Severity::Warning,
            title: "Docker is unavailable".into(),
            detail: "Runner management will not work until Docker is reachable.".into(),
            repairable: false,
        });
    }

    let service_unit_ok = service_unit_is_valid();
    if !service_unit_ok {
        issues.push(RecoveryIssue {
            code: "service-invalid".into(),
            severity: Severity::Warning,
            title: "GitRun system service is missing or stale".into(),
            detail: "The scheduler, GSR, and Control Manager systemd units must all match the packaged runtime contract; use Repair service to restore them.".into(),
            repairable: true,
        });
    }

    if let Some(config) = &config {
        if config.repositories.is_empty() {
            issues.push(RecoveryIssue {
                code: "repositories-empty".into(),
                severity: Severity::Warning,
                title: "No repositories are configured".into(),
                detail: "The dashboard can start, but the scheduler has nothing to reconcile."
                    .into(),
                repairable: true,
            });
        }
    }

    RecoveryReport {
        healthy: !issues
            .iter()
            .any(|issue| issue.severity == Severity::Critical),
        version,
        config_path: config_path.map(|path| path.display().to_string()),
        gitrun_binary: binary.map(|path| path.display().to_string()),
        config_ok: config.is_some(),
        state_ok,
        docker_ok,
        service_unit_ok,
        update: UpdateStatus::default(),
        issues,
    }
}

#[cfg(not(any(kani, verus)))]
pub fn startup(target: StartupTarget) -> Result<RecoveryReport, String> {
    let mut report = inspect();

    if target == StartupTarget::Scheduler {
        if !report.config_ok {
            report.issues.push(RecoveryIssue {
                code: "scheduler-config-required".into(),
                severity: Severity::Critical,
                title: "Scheduler cannot start without valid configuration".into(),
                detail: "Run the GitRun setup flow first.".into(),
                repairable: true,
            });
        }
        if !report.docker_ok {
            report.issues.push(RecoveryIssue {
                code: "scheduler-docker-required".into(),
                severity: Severity::Critical,
                title: "Scheduler cannot start without Docker".into(),
                detail: "Docker must be reachable before runner reconciliation can begin.".into(),
                repairable: false,
            });
        }
    }

    if report.config_ok && report.gitrun_binary.is_some() {
        match run_gtuu() {
            Ok(gtuu) => {
                let target_changed = gtuu
                    .target_version
                    .as_deref()
                    .map(|value| value != report.version)
                    .unwrap_or(false);
                let applied = gtuu.gitrun_updated;
                report.update = UpdateStatus {
                    checked: true,
                    available: target_changed && !applied,
                    current_version: if applied {
                        gtuu.target_version
                            .clone()
                            .unwrap_or(gtuu.current_version.clone())
                    } else {
                        gtuu.current_version.clone()
                    },
                    target_version: gtuu.target_version.clone(),
                    applied,
                    error: gtuu
                        .gitrun_update_error
                        .clone()
                        .or(gtuu.runner_image_error.clone())
                        .or(gtuu.containers_error.clone()),
                };

                if let Some(error) = gtuu.gitrun_update_error {
                    report.issues.push(RecoveryIssue {
                        code: "gtuu-gitrun".into(),
                        severity: Severity::Warning,
                        title: "GitRun update check failed".into(),
                        detail: error,
                        repairable: true,
                    });
                }
                if let Some(error) = gtuu.runner_image_error {
                    report.issues.push(RecoveryIssue {
                        code: "gtuu-runner-image".into(),
                        severity: Severity::Warning,
                        title: "Runner image update failed".into(),
                        detail: error,
                        repairable: true,
                    });
                }
                if let Some(error) = gtuu.containers_error {
                    report.issues.push(RecoveryIssue {
                        code: "gtuu-containers".into(),
                        severity: Severity::Warning,
                        title: "GTUU could not reconcile runner containers".into(),
                        detail: error,
                        repairable: true,
                    });
                }
            }
            Err(error) => {
                report.update.checked = true;
                report.update.error = Some(error.clone());
                report.issues.push(RecoveryIssue {
                    code: "gtuu-failed".into(),
                    severity: Severity::Warning,
                    title: "GTUU could not complete".into(),
                    detail: error,
                    repairable: true,
                });
            }
        }
    }

    report.healthy = !report.has_critical();
    Ok(report)
}

#[cfg(not(any(kani, verus)))]
pub fn run_gtuu() -> Result<gitrun_scheduler::GtuuStartupReport, String> {
    // GTUU may reconcile host Docker containers and install privileged system
    // updates. Hidden CLI command names are not an authorization boundary.
    if !is_root() {
        return Err("GTUU requires root privileges".into());
    }
    gitrun_scheduler::gtuu_startup::run_gtuu_startup_once().map_err(|error| error.to_string())
}

#[cfg(not(any(kani, verus)))]
pub fn find_gitrun_binary() -> Option<PathBuf> {
    let candidates = [
        std::env::var("GITRUN_BINARY_PATH").ok().map(PathBuf::from),
        Some(PathBuf::from("/usr/local/bin/gitrun")),
        Some(PathBuf::from("/usr/bin/gitrun")),
        std::env::current_exe().ok().and_then(|path| {
            path.parent().map(|dir| {
                dir.join(if cfg!(windows) {
                    "gitrun.exe"
                } else {
                    "gitrun"
                })
            })
        }),
    ];
    candidates.into_iter().flatten().find(|path| path.is_file())
}

// This resolver is deliberately separate from find_gitrun_binary(): that
// function supports development/test overrides and must never select the
// executable used for a privileged pkexec handoff.
#[cfg(not(any(kani, verus)))]
fn installed_gitrun_candidates() -> [PathBuf; 2] {
    [
        PathBuf::from("/usr/local/bin/gitrun"),
        PathBuf::from("/usr/bin/gitrun"),
    ]
}

#[cfg(all(unix, not(any(kani, verus))))]
fn is_trusted_root_executable(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    metadata.is_file()
        && metadata.uid() == 0
        && metadata.mode() & 0o111 != 0
        && metadata.mode() & 0o022 == 0
}

#[cfg(all(not(unix), not(any(kani, verus))))]
fn is_trusted_root_executable(_path: &Path) -> bool {
    false
}

#[cfg(not(any(kani, verus)))]
fn find_trusted_installed_gitrun_binary() -> Option<PathBuf> {
    installed_gitrun_candidates()
        .into_iter()
        .find(|path| is_trusted_root_executable(path))
        .and_then(|path| fs::canonicalize(path).ok())
}

#[cfg(not(any(kani, verus)))]
fn find_trusted_pkexec() -> Option<PathBuf> {
    let path = PathBuf::from("/usr/bin/pkexec");
    is_trusted_root_executable(&path)
        .then(|| fs::canonicalize(path).ok())
        .flatten()
}

#[cfg(not(any(kani, verus)))]
pub fn configured_config_file() -> Option<PathBuf> {
    std::env::var("GITRUN_CONFIG_FILE")
        .ok()
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .or_else(|| {
            let path = PathBuf::from("/etc/gitrun/gitrun.env");
            path.is_file().then_some(path)
        })
        .or_else(|| {
            let path = PathBuf::from("config/gitrun.env");
            path.is_file().then_some(path)
        })
}

#[cfg(not(any(kani, verus)))]
pub fn current_version() -> String {
    std::env::var("GITRUN_VERSION")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/usr/share/gitrun/version.txt")
                .ok()
                .map(|value| value.trim().to_owned())
        })
        .or_else(|| {
            fs::read_to_string("version.txt")
                .ok()
                .map(|value| value.trim().to_owned())
        })
        .unwrap_or_else(|| "0.0.0".into())
}

#[cfg(not(any(kani, verus)))]
fn is_protected_state_permission(error: &StateError) -> bool {
    matches!(
        error,
        StateError::Io(io_error) if io_error.kind() == std::io::ErrorKind::PermissionDenied
    )
}

#[cfg(not(any(kani, verus)))]
fn unit_matches_contract(installed: &str, packaged: &str) -> bool {
    let normalized_lines = |content: &str| -> Vec<String> {
        content
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(str::to_owned)
            .collect()
    };
    normalized_lines(installed) == normalized_lines(packaged)
}

#[cfg(not(any(kani, verus)))]
pub fn service_unit_is_valid() -> bool {
    use gitrun_platform::{ManagedService, ServiceManager};

    let Some(manager) = gitrun_platform::detect_service_manager() else {
        return false;
    };
    if ![
        ManagedService::Scheduler,
        ManagedService::Gsr,
        ManagedService::ControlManager,
    ]
    .into_iter()
    .all(|service| gitrun_platform::service_is_installed(manager, service))
    {
        return false;
    }

    match manager {
        ServiceManager::Systemd => {
            let scheduler_valid = fs::read_to_string("/etc/systemd/system/gitrun.service")
                .map(|content| unit_matches_contract(&content, SYSTEMD_UNIT))
                .unwrap_or(false);
            let gsr_valid = fs::read_to_string("/etc/systemd/system/gitrun-gsr.service")
                .map(|content| unit_matches_contract(&content, GSR_SYSTEMD_UNIT))
                .unwrap_or(false);
            let control_valid =
                fs::read_to_string("/etc/systemd/system/gitrun-control.service")
                    .map(|content| unit_matches_contract(&content, CONTROL_SYSTEMD_UNIT))
                    .unwrap_or(false);
            scheduler_valid && gsr_valid && control_valid
        }
        ServiceManager::OpenRc => [
            ("/etc/init.d/gitrun", OPENRC_GITRUN),
            ("/etc/init.d/gitrun-gsr", OPENRC_GITRUN_GSR),
            ("/etc/init.d/gitrun-control", OPENRC_GITRUN_CONTROL),
        ]
        .into_iter()
        .all(|(path, expected)| installed_service_resource_matches(path, expected)),
        ServiceManager::Runit => [
            ("/etc/sv/gitrun/run", RUNIT_GITRUN_RUN),
            ("/etc/sv/gitrun/log/run", RUNIT_GITRUN_LOG_RUN),
            ("/etc/sv/gitrun-gsr/run", RUNIT_GITRUN_GSR_RUN),
            ("/etc/sv/gitrun-gsr/log/run", RUNIT_GITRUN_GSR_LOG_RUN),
            ("/etc/sv/gitrun-control/run", RUNIT_GITRUN_CONTROL_RUN),
            (
                "/etc/sv/gitrun-control/log/run",
                RUNIT_GITRUN_CONTROL_LOG_RUN,
            ),
        ]
        .into_iter()
        .all(|(path, expected)| installed_service_resource_matches(path, expected)),
    }
}

#[cfg(not(any(kani, verus)))]
fn installed_service_resource_matches(path: &str, expected: &str) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let path = Path::new(path);
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    !metadata.file_type().is_symlink()
        && metadata.is_file()
        && metadata.uid() == 0
        && metadata.permissions().mode() & 0o022 == 0
        && fs::read_to_string(path).is_ok_and(|content| content == expected)
}

#[cfg(not(any(kani, verus)))]
pub fn repair_service_unit() -> Result<(), String> {
    if !cfg!(target_os = "linux") {
        return Err("system service repair currently targets Linux".into());
    }
    if !is_root() {
        return Err("service repair requires root privileges".into());
    }

    // Validate both privileged destinations before changing either one.
    gitrun_setup::validate_system_state_directory(Path::new("/etc/systemd/system"))
        .map_err(|error| format!("systemd unit directory is not trusted: {error}"))?;

    // Older installers left the state directory desktop-user-owned and the
    // system config writable by that account. Migrate only the directory entry
    // and the explicit settings/config files; never recursively chown state.
    gitrun_setup::repair_installed_runtime_permissions(Path::new("/etc/gitrun/gitrun.env"))
        .map_err(|error| format!("repair legacy runtime ownership: {error}"))?;

    let path = Path::new("/etc/systemd/system/gitrun.service");
    let gsr_path = Path::new("/etc/systemd/system/gitrun-gsr.service");
    let control_path = Path::new("/etc/systemd/system/gitrun-control.service");
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    let temp = path.with_file_name(format!(
        "gitrun.service.tmp.{}.{}",
        std::process::id(),
        nonce
    ));
    fs::write(&temp, SYSTEMD_UNIT).map_err(|error| error.to_string())?;
    set_file_mode(&temp, 0o644)?;
    fs::rename(&temp, path).map_err(|error| error.to_string())?;

    let gsr_temp = gsr_path.with_file_name(format!(
        "gitrun-gsr.service.tmp.{}.{}",
        std::process::id(),
        nonce
    ));
    fs::write(&gsr_temp, GSR_SYSTEMD_UNIT).map_err(|error| error.to_string())?;
    set_file_mode(&gsr_temp, 0o644)?;
    fs::rename(&gsr_temp, gsr_path).map_err(|error| error.to_string())?;

    let control_temp = control_path.with_file_name(format!(
        "gitrun-control.service.tmp.{}.{}",
        std::process::id(),
        nonce
    ));
    fs::write(&control_temp, CONTROL_SYSTEMD_UNIT).map_err(|error| error.to_string())?;
    set_file_mode(&control_temp, 0o644)?;
    fs::rename(&control_temp, control_path).map_err(|error| error.to_string())?;

    run_systemctl("daemon-reload", "gitrun-control.service")?;
    // The local IPC service must be active before the scheduler and UIs depend
    // on its socket. Older installations may predate this unit entirely.
    run_systemctl("enable", "gitrun-control.service")?;
    run_systemctl("restart", "gitrun-control.service")?;
    run_systemctl("enable", "gitrun.service")?;
    run_systemctl("restart", "gitrun.service")?;
    run_systemctl("enable", "gitrun-gsr.service")?;
    run_systemctl("restart", "gitrun-gsr.service")
}

#[cfg(not(any(kani, verus)))]
pub fn is_root_for_ui() -> bool {
    is_root()
}

#[cfg(not(any(kani, verus)))]
pub fn restart_service() -> Result<(), String> {
    if is_root() {
        return repair_service_unit();
    }

    let gitrun = find_trusted_installed_gitrun_binary()
        .ok_or("trusted installed GitRun executable was not found for privileged service repair")?;
    let pkexec = find_trusted_pkexec().ok_or("trusted /usr/bin/pkexec executable was not found")?;
    let status = Command::new(pkexec)
        .arg(gitrun)
        .arg("--no-cat")
        .arg("repair-service")
        .status()
        .map_err(|error| format!("unable to request privileged service repair: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("privileged service repair exited with {status}"))
    }
}

#[cfg(not(any(kani, verus)))]
fn run_systemctl(action: &str, unit: &str) -> Result<(), String> {
    let systemctl = Path::new("/usr/bin/systemctl");
    if !is_trusted_root_executable(systemctl) {
        return Err("trusted /usr/bin/systemctl executable was not found".into());
    }
    let mut command = Command::new(systemctl);
    command.arg(action);
    if action != "daemon-reload" {
        command.arg(unit);
    }
    let output = command
        .output()
        .map_err(|error| format!("unable to start systemctl: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

#[cfg(not(any(kani, verus)))]
fn command_succeeds(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

#[cfg(not(any(kani, verus)))]
fn is_root() -> bool {
    Command::new("/usr/bin/id")
        .arg("-u")
        .output()
        .map(|output| {
            output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "0"
        })
        .unwrap_or(false)
}

#[cfg(not(any(kani, verus)))]
pub fn launch_dashboard() -> Result<std::process::ExitStatus, String> {
    let binary = find_gitrun_binary().ok_or("GitRun executable was not found")?;
    Command::new(binary)
        .args(["--no-cat", "dashboard"])
        .status()
        .map_err(|error| format!("unable to launch GitRun dashboard: {error}"))
}

#[cfg(not(any(kani, verus)))]
pub fn launch_scheduler() -> Result<std::process::ExitStatus, String> {
    let binary = find_gitrun_binary().ok_or("GitRun CLI executable was not found")?;
    Command::new(binary)
        .args(["--no-cat", "scheduler"])
        .status()
        .map_err(|error| format!("unable to launch GitRun scheduler: {error}"))
}

#[cfg(not(any(kani, verus)))]
pub fn mark_startup_healthy() -> Result<(), String> {
    let config_path = configured_config_file();
    let state_dir = config_path
        .as_deref()
        .and_then(|path| Config::from_env_file(path).ok())
        .map(|config| PathBuf::from(config.state_dir))
        .unwrap_or_else(|| PathBuf::from("/var/lib/gitrun"));
    StateStore::new(state_dir)
        .write_health(true, "GitRun startup preflight passed")
        .map_err(|error| error.to_string())
}

#[cfg(not(any(kani, verus)))]
pub fn record_failure(message: &str) -> Result<(), String> {
    let config_path = configured_config_file();
    let state_dir = config_path
        .as_deref()
        .and_then(|path| Config::from_env_file(path).ok())
        .map(|config| PathBuf::from(config.state_dir))
        .unwrap_or_else(|| PathBuf::from("/var/lib/gitrun"));
    let store = StateStore::new(state_dir);
    store
        .write_health(false, message)
        .map_err(|error| error.to_string())?;
    store
        .record_crash(message)
        .map_err(|error| error.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub enum StartupTarget {
    Scheduler,
    Dashboard,
}

#[cfg(all(unix, not(any(kani, verus))))]
fn set_file_mode(path: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|error| error.to_string())
}

#[cfg(all(not(unix), not(any(kani, verus))))]
fn set_file_mode(_path: &Path, _mode: u32) -> Result<(), String> {
    Ok(())
}

#[cfg(all(test, not(any(kani, verus))))]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn root_detector_matches_effective_uid() {
        let status = fs::read_to_string("/proc/self/status")
            .expect("Linux test process status must be readable");
        let effective_uid = status
            .lines()
            .find(|line| line.starts_with("Uid:"))
            .and_then(|line| line.split_whitespace().nth(2))
            .and_then(|value| value.parse::<u32>().ok())
            .expect("effective UID must be present in /proc/self/status");
        assert_eq!(is_root(), effective_uid == 0);
    }

    #[test]
    fn gtuu_refuses_unprivileged_invocation_before_startup_side_effects() {
        if is_root() {
            // Do not run lifecycle/update operations from a unit test when the
            // test harness itself happens to be root.
            return;
        }
        assert_eq!(
            run_gtuu().expect_err("unprivileged GTUU must fail closed"),
            "GTUU requires root privileges"
        );
    }

    #[test]
    fn privileged_repair_candidates_ignore_environment_and_adjacent_executables() {
        let candidates = installed_gitrun_candidates();
        assert_eq!(
            candidates,
            [
                PathBuf::from("/usr/local/bin/gitrun"),
                PathBuf::from("/usr/bin/gitrun"),
            ]
        );
    }

    #[test]
    fn permission_denied_for_root_only_state_is_not_treated_as_corruption() {
        assert!(is_protected_state_permission(&StateError::Io(
            std::io::Error::from(std::io::ErrorKind::PermissionDenied)
        )));
        assert!(!is_protected_state_permission(&StateError::Io(
            std::io::Error::from(std::io::ErrorKind::NotFound)
        )));
    }

    #[test]
    fn service_unit_contract_rejects_legacy_units_missing_hardening() {
        assert!(unit_matches_contract(SYSTEMD_UNIT, SYSTEMD_UNIT));
        assert!(unit_matches_contract(GSR_SYSTEMD_UNIT, GSR_SYSTEMD_UNIT));
        assert!(unit_matches_contract(
            CONTROL_SYSTEMD_UNIT,
            CONTROL_SYSTEMD_UNIT
        ));

        let legacy_scheduler = r#"[Unit]
Description=GitRun Rust scheduler
Requires=docker.service
After=docker.service
Wants=network-online.target
After=network-online.target

[Service]
Type=simple
ExecStart=/usr/local/bin/gitrun scheduler
Restart=on-failure
RestartSec=5
TimeoutStopSec=60
KillMode=control-group
EnvironmentFile=/etc/gitrun/gitrun.env

[Install]
WantedBy=multi-user.target
"#;
        assert!(!unit_matches_contract(legacy_scheduler, SYSTEMD_UNIT));
        assert!(!unit_matches_contract(SYSTEMD_UNIT, GSR_SYSTEMD_UNIT));

        let overridden = SYSTEMD_UNIT.replace(
            "NoNewPrivileges=yes",
            "NoNewPrivileges=yes\nNoNewPrivileges=no",
        );
        assert!(!unit_matches_contract(&overridden, SYSTEMD_UNIT));
    }

    #[test]
    fn critical_report_is_detected() {
        let report = RecoveryReport {
            healthy: false,
            version: "0.4.0".into(),
            config_path: None,
            gitrun_binary: None,
            config_ok: false,
            state_ok: false,
            docker_ok: false,
            service_unit_ok: false,
            update: UpdateStatus::default(),
            issues: vec![RecoveryIssue {
                code: "test".into(),
                severity: Severity::Critical,
                title: "critical".into(),
                detail: "test".into(),
                repairable: true,
            }],
        };
        assert!(report.has_critical());
    }

    #[test]
    fn warning_only_report_is_not_critical() {
        let report = RecoveryReport {
            healthy: true,
            version: "0.4.0".into(),
            config_path: None,
            gitrun_binary: None,
            config_ok: true,
            state_ok: true,
            docker_ok: true,
            service_unit_ok: true,
            update: UpdateStatus::default(),
            issues: vec![RecoveryIssue {
                code: "test".into(),
                severity: Severity::Warning,
                title: "warning".into(),
                detail: "test".into(),
                repairable: true,
            }],
        };
        assert!(!report.has_critical());
    }
}

#[cfg(kani)]
mod kani_verification {
    use super::{recovery_severity_is_critical, Severity};

    #[kani::proof]
    fn recovery_critical_severity_classification_is_exact() {
        assert!(!recovery_severity_is_critical(Severity::Info));
        assert!(!recovery_severity_is_critical(Severity::Warning));
        assert!(recovery_severity_is_critical(Severity::Critical));
    }
}

#[cfg(verus)]
mod verus_verification {
    use super::{recovery_severity_is_critical, Severity};
    use vstd::prelude::*;

    verus! {
        proof fn recovery_critical_severity_classification_is_exact() {
            assert(!recovery_severity_is_critical(Severity::Info));
            assert(!recovery_severity_is_critical(Severity::Warning));
            assert(recovery_severity_is_critical(Severity::Critical));
        }
    }
}

#[cfg(kani)]
fn main() {}

#[cfg(verus)]
fn main() {}
