#![allow(unexpected_cfgs)]

//! Local IPC for the persistent, system-managed GitRun control service.
//!
//! The GUI and terminal UI remain unprivileged. The service exposes only the
//! typed operations already implemented by the dashboard backend; it does not
//! provide a shell, arbitrary executable launch, or arbitrary file access.

// Verus compiles this production module as a standalone verification crate and
// supplies synthetic cfg values outside Cargo's normal check-cfg registry.

#[cfg(verus)]
use vstd::prelude::verus_spec;

#[cfg(not(any(kani, verus)))]
use serde::{Deserialize, Serialize};
#[cfg(not(any(kani, verus)))]
use serde_json::Value;
#[cfg(not(any(kani, verus)))]
use std::io::{BufRead, BufReader, Read, Write};
#[cfg(not(any(kani, verus)))]
use std::path::Path;
#[cfg(not(any(kani, verus)))]
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(not(any(kani, verus)))]
static CONTROL_MANAGER_SHUTDOWN: AtomicBool = AtomicBool::new(false);

#[cfg(not(any(kani, verus)))]
extern "C" fn request_control_manager_shutdown(_signal: libc::c_int) {
    CONTROL_MANAGER_SHUTDOWN.store(true, Ordering::Relaxed);
}

#[cfg(not(any(kani, verus)))]
const SOCKET_PATH: &str = "/run/gitrun-control/manager.sock";
#[cfg(not(any(kani, verus)))]
const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

#[cfg(verus)]
mod action_allowlist_spec {
    use vstd::prelude::*;

    verus! {
        pub(super) open spec fn allowed(operation: &str, action: &str) -> bool {
            (operation@ == "read"@ && (
                action@ == "first_run"@
                || action@ == "overview"@
                || action@ == "health"@
                || action@ == "runners"@
                || action@ == "host_resources"@
                || action@ == "repository_activity"@
                || action@ == "repo_detail"@
                || action@ == "repo_bootstrap"@
                || action@ == "config"@
                || action@ == "runner_home_storage_status"@
                || action@ == "gitrun_settings"@
                || action@ == "security_summary"@
                || action@ == "vault_secrets"@
                || action@ == "gsr_status"@
                || action@ == "gsr_events"@
                || action@ == "service_logs"@
                || action@ == "zizmor"@
                || action@ == "logic_rules"@
                || action@ == "vm_configs"@
                || action@ == "hypervisor_decisions"@
                || action@ == "kitty"@
                || action@ == "repo_api_policies"@
                || action@ == "dock_requirements"@
                || action@ == "updates"@
                || action@ == "updater_settings"@
                || action@ == "updater_info"@
                || (cfg!(test) && action@ == "ipc_ping"@)
            )) || (operation@ == "write"@ && (
                action@ == "connect_repository"@
                || action@ == "vm_configs_replace"@
                || action@ == "fast_stop"@
                || action@ == "vault_set"@
                || action@ == "vault_delete"@
                || action@ == "zizmor_install"@
                || action@ == "zizmor_disable"@
                || action@ == "logic_rules_save"@
                || action@ == "vm_save"@
                || action@ == "vm_delete"@
                || action@ == "hypervisor_respond"@
                || action@ == "kitty_save"@
                || action@ == "gitrun_settings_save"@
                || action@ == "config_save"@
                || action@ == "dashboard_settings_save"@
                || action@ == "updater_settings_save"@
                || action@ == "updater_operation_record"@
                || action@ == "service_control"@
                || action@ == "maintenance_task"@
                || action@ == "json_recovery"@
                || (cfg!(test) && action@ == "ipc_test_write"@)
            ))
        }
    }
}

/// Fixed server-side action allowlist. The socket never becomes a generic
/// dispatcher for arbitrary backend strings.
#[cfg_attr(verus, verus_spec(returns action_allowlist_spec::allowed(operation, action)))]
#[cfg_attr(verus, verifier::allow_in_spec)]
fn action_is_allowed(operation: &str, action: &str) -> bool {
    // Runtime string equality is linked to the spec-level string-view
    // predicate by the Verus return specification.
    if operation == "read" {
        action == "first_run"
            || action == "overview"
            || action == "health"
            || action == "runners"
            || action == "host_resources"
            || action == "repository_activity"
            || action == "repo_detail"
            || action == "repo_bootstrap"
            || action == "config"
            || action == "runner_home_storage_status"
            || action == "gitrun_settings"
            || action == "security_summary"
            || action == "vault_secrets"
            || action == "gsr_status"
            || action == "gsr_events"
            || action == "service_logs"
            || action == "zizmor"
            || action == "logic_rules"
            || action == "vm_configs"
            || action == "hypervisor_decisions"
            || action == "kitty"
            || action == "repo_api_policies"
            || action == "dock_requirements"
            || action == "updates"
            || action == "updater_settings"
            || action == "updater_info"
            || (cfg!(test) && action == "ipc_ping")
    } else if operation == "write" {
        action == "connect_repository"
            || action == "vm_configs_replace"
            || action == "fast_stop"
            || action == "vault_set"
            || action == "vault_delete"
            || action == "zizmor_install"
            || action == "zizmor_disable"
            || action == "logic_rules_save"
            || action == "vm_save"
            || action == "vm_delete"
            || action == "hypervisor_respond"
            || action == "kitty_save"
            || action == "gitrun_settings_save"
            || action == "config_save"
            || action == "dashboard_settings_save"
            || action == "updater_settings_save"
            || action == "updater_operation_record"
            || action == "service_control"
            || action == "maintenance_task"
            || action == "json_recovery"
            || (cfg!(test) && action == "ipc_test_write")
    } else {
        false
    }
}
#[cfg(not(any(kani, verus)))]
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    operation: String,
    action: String,
    #[serde(default)]
    args: Value,
}

#[cfg(not(any(kani, verus)))]
#[derive(Debug, Serialize, Deserialize)]
struct Reply {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[cfg(not(any(kani, verus)))]
impl Reply {
    fn success(result: Value) -> Self {
        Self {
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    fn failure(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            result: None,
            error: Some(error.into()),
        }
    }
}

/// Whether this installation routes protected control operations through the
/// persistent service instead of invoking the privileged CLI fallback.
#[cfg(not(any(kani, verus)))]
pub fn enabled() -> bool {
    if !cfg!(target_os = "linux")
        || !Path::new("/etc/gitrun/gitrun.env").is_file()
        || super::trusted_system_cli_path().is_none()
    {
        return false;
    }

    let Some(manager) = gitrun_platform::detect_service_manager() else {
        return false;
    };
    gitrun_platform::service_is_installed(manager, gitrun_platform::ManagedService::ControlManager)
}

/// Send one bounded, structured request to the system control service.
#[cfg(not(any(kani, verus)))]
pub fn request(operation: &str, action: &str, args: Value) -> Result<Value, String> {
    request_at(Path::new(SOCKET_PATH), operation, action, args)
}

/// Internal transport seam used by IPC contract tests. Production callers
/// always use the fixed system socket through `request`.
#[allow(dead_code)]
#[derive(Debug, Default)]
#[cfg(not(any(kani, verus)))]
struct IpcTiming {
    connect: std::time::Duration,
    forward: std::time::Duration,
    backward: std::time::Duration,
}

#[cfg(not(any(kani, verus)))]
fn request_at(
    socket_path: &Path,
    operation: &str,
    action: &str,
    args: Value,
) -> Result<Value, String> {
    request_at_timed(socket_path, operation, action, args).map(|(reply, _)| reply)
}

#[cfg(not(any(kani, verus)))]
fn request_at_timed(
    socket_path: &Path,
    operation: &str,
    action: &str,
    args: Value,
) -> Result<(Value, IpcTiming), String> {
    if !matches!(operation, "read" | "write") {
        return Err("unsupported control-manager operation".into());
    }
    if action.is_empty() || action.len() > 80 || action.chars().any(char::is_control) {
        return Err("invalid control-manager action".into());
    }

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::net::UnixStream;
        use std::time::Duration;

        let connect_started = std::time::Instant::now();
        let mut stream = UnixStream::connect(socket_path).map_err(|error| {
            format!(
                "GitRun Control Manager is unavailable at {}: {error}. Check that the GitRun Control Manager service is installed and active.",
                socket_path.display()
            )
        })?;
        let connect_elapsed = connect_started.elapsed();
        stream
            .set_read_timeout(Some(Duration::from_secs(180)))
            .map_err(|error| format!("unable to set control-manager read timeout: {error}"))?;
        stream
            .set_write_timeout(Some(Duration::from_secs(10)))
            .map_err(|error| format!("unable to set control-manager write timeout: {error}"))?;

        let request = Request {
            operation: operation.to_owned(),
            action: action.to_owned(),
            args,
        };
        let mut bytes = serde_json::to_vec(&request)
            .map_err(|error| format!("encode control-manager request: {error}"))?;
        if bytes.len() > MAX_MESSAGE_BYTES {
            return Err("control-manager request exceeds the 1 MiB limit".into());
        }
        bytes.push(b'\n');
        let forward_started = std::time::Instant::now();
        stream
            .write_all(&bytes)
            .map_err(|error| format!("send control-manager request: {error}"))?;
        let forward_elapsed = forward_started.elapsed();

        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        let backward_started = std::time::Instant::now();
        let read = reader
            .by_ref()
            .take((MAX_MESSAGE_BYTES + 1) as u64)
            .read_line(&mut line)
            .map_err(|error| format!("read control-manager response: {error}"))?;
        let backward_elapsed = backward_started.elapsed();
        if read == 0 || read > MAX_MESSAGE_BYTES {
            return Err("invalid or oversized control-manager response".into());
        }
        let reply: Reply = serde_json::from_str(&line)
            .map_err(|error| format!("decode control-manager response: {error}"))?;
        let value = if reply.ok {
            reply
                .result
                .ok_or_else(|| "control-manager returned no result".to_owned())?
        } else {
            return Err(reply
                .error
                .unwrap_or_else(|| "control-manager operation failed".into()));
        };
        Ok((
            value,
            IpcTiming {
                connect: connect_elapsed,
                forward: forward_elapsed,
                backward: backward_elapsed,
            },
        ))
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = (socket_path, operation, action, args);
        Err("the persistent GitRun Control Manager is currently Linux-only".into())
    }
}

/// Entry point for the internal control-manager command, launched by the active Linux service manager.
#[cfg(not(any(kani, verus)))]
pub fn serve() -> i32 {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
        use std::os::unix::net::UnixListener;

        if !is_root() {
            eprintln!("gitrun control-manager: refusing to run without root privileges");
            return 77;
        }

        // Apply the same no-new-privileges and restrictive umask baseline
        // regardless of whether systemd, OpenRC or runit launched the process.
        if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
            eprintln!("gitrun control-manager: unable to enforce no-new-privileges");
            return 1;
        }
        unsafe {
            libc::umask(0o007);
        }

        let directory = Path::new("/run/gitrun-control");
        let directory_meta = match std::fs::symlink_metadata(directory) {
            Ok(metadata) => metadata,
            Err(error) => {
                eprintln!(
                    "gitrun control-manager: service-manager runtime directory is unavailable: {error}"
                );
                return 1;
            }
        };
        if directory_meta.file_type().is_symlink()
            || !directory_meta.is_dir()
            || directory_meta.uid() != 0
            || directory_meta.permissions().mode() & 0o022 != 0
        {
            eprintln!("gitrun control-manager: refusing an unsafe runtime directory");
            return 1;
        }

        let socket = Path::new(SOCKET_PATH);
        if let Ok(metadata) = std::fs::symlink_metadata(socket) {
            if !metadata.file_type().is_socket() || metadata.uid() != 0 {
                eprintln!("gitrun control-manager: refusing to replace an untrusted socket path");
                return 1;
            }
            if let Err(error) = std::fs::remove_file(socket) {
                eprintln!("gitrun control-manager: cannot remove stale socket: {error}");
                return 1;
            }
        }

        let listener = match UnixListener::bind(socket) {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("gitrun control-manager: cannot bind local socket: {error}");
                return 1;
            }
        };
        if let Err(error) = std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o660))
        {
            eprintln!("gitrun control-manager: cannot secure socket permissions: {error}");
            let _ = std::fs::remove_file(socket);
            return 1;
        }
        let socket_meta = match std::fs::symlink_metadata(socket) {
            Ok(metadata) => metadata,
            Err(error) => {
                eprintln!("gitrun control-manager: cannot verify local socket: {error}");
                return 1;
            }
        };
        if !socket_meta.file_type().is_socket()
            || socket_meta.uid() != 0
            || socket_meta.gid() != directory_meta.gid()
            || socket_meta.permissions().mode() & 0o777 != 0o660
        {
            eprintln!("gitrun control-manager: socket ownership or mode verification failed");
            let _ = std::fs::remove_file(socket);
            return 1;
        }

        // Service managers stop this daemon with SIGTERM. A blocking
        // listener.incoming() loop would be terminated immediately by the
        // default signal action, leaving a stale socket inode in /run.
        // Poll non-blockingly so shutdown can close the listener and unlink
        // the endpoint before the service manager removes RuntimeDirectory.
        CONTROL_MANAGER_SHUTDOWN.store(false, Ordering::Relaxed);
        for signal in [libc::SIGTERM, libc::SIGINT] {
            let previous = unsafe {
                libc::signal(
                    signal,
                    request_control_manager_shutdown as *const () as libc::sighandler_t,
                )
            };
            if previous == libc::SIG_ERR {
                eprintln!("gitrun control-manager: unable to install signal handler for {signal}");
                return 1;
            }
        }
        if let Err(error) = listener.set_nonblocking(true) {
            eprintln!("gitrun control-manager: cannot enable nonblocking IPC accept: {error}");
            let _ = std::fs::remove_file(socket);
            return 1;
        }

        eprintln!("gitrun control-manager: listening on {SOCKET_PATH}");
        while !CONTROL_MANAGER_SHUTDOWN.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = std::thread::spawn(move || serve_client(stream));
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => {
                    eprintln!("gitrun control-manager: failed to accept local connection: {error}");
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        }

        drop(listener);
        match std::fs::remove_file(socket) {
            Ok(()) => {
                eprintln!("gitrun control-manager: stopped and removed IPC socket");
                0
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
            Err(error) => {
                eprintln!(
                    "gitrun control-manager: cannot remove IPC socket during shutdown: {error}"
                );
                1
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("gitrun control-manager is supported only on Linux");
        2
    }
}

#[cfg(all(target_os = "linux", not(any(kani, verus))))]
fn is_root() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status.lines().find_map(|line| {
                let values = line.strip_prefix("Uid:")?;
                values.split_whitespace().nth(1)?.parse::<u32>().ok()
            })
        })
        .is_some_and(|uid| uid == 0)
}

#[cfg(all(target_os = "linux", not(any(kani, verus))))]
fn serve_client(mut stream: std::os::unix::net::UnixStream) {
    use std::time::Duration;

    if let Err(error) = stream.set_read_timeout(Some(Duration::from_secs(10))) {
        eprintln!("gitrun control-manager: cannot configure request timeout: {error}");
        return;
    }
    if let Err(error) = stream.set_write_timeout(Some(Duration::from_secs(180))) {
        eprintln!("gitrun control-manager: cannot configure response timeout: {error}");
        return;
    }

    let reply = (|| -> Result<Reply, String> {
        let mut line = String::new();
        let read = BufReader::new(stream.try_clone().map_err(|error| error.to_string())?)
            .take((MAX_MESSAGE_BYTES + 1) as u64)
            .read_line(&mut line)
            .map_err(|error| format!("read request: {error}"))?;
        if read == 0 || read > MAX_MESSAGE_BYTES {
            return Err("request was empty or exceeded the 1 MiB limit".into());
        }
        let request: Request = serde_json::from_str(&line)
            .map_err(|error| format!("invalid control-manager request: {error}"))?;
        if !matches!(request.operation.as_str(), "read" | "write") {
            return Err("unsupported control-manager operation".into());
        }
        if !action_is_allowed(&request.operation, &request.action) {
            return Err(format!(
                "unsupported control-manager action: {}",
                request.action
            ));
        }
        if request.action.is_empty()
            || request.action.len() > 80
            || request.action.chars().any(char::is_control)
        {
            return Err("invalid control-manager action".into());
        }

        #[cfg(test)]
        let dispatch_started = std::time::Instant::now();
        let result = match request.operation.as_str() {
            #[cfg(test)]
            "read" if request.action == "ipc_ping" => Ok(serde_json::json!({
                "channel": "unix-domain-socket",
                "echo": request.args,
                "server_elapsed_us": dispatch_started.elapsed().as_micros() as u64,
                "protocol": "newline-delimited-json"
            })),
            "read" => super::management_read(&request.action, request.args),
            #[cfg(test)]
            "write" if request.action == "ipc_test_write" => Ok(serde_json::json!({
                "channel": "unix-domain-socket",
                "echo": request.args,
                "server_elapsed_us": dispatch_started.elapsed().as_micros() as u64,
                "protocol": "newline-delimited-json"
            })),
            "write" => {
                if needs_confirmation(&request.action, &request.args)
                    && !request
                        .args
                        .get("confirmed")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                {
                    return Err(format!(
                        "operation {} requires explicit confirmation",
                        request.action
                    ));
                }
                if request.action == "maintenance_task" {
                    schedule_maintenance_task(
                        request
                            .args
                            .get("task")
                            .and_then(Value::as_str)
                            .ok_or("maintenance task name is required")?,
                    )
                } else {
                    super::management_write(&request.action, request.args)
                }
            }
            _ => unreachable!("operation was validated above"),
        };
        Ok(Reply::success(result?))
    })()
    .unwrap_or_else(Reply::failure);

    match serde_json::to_vec(&reply) {
        Ok(mut bytes) => {
            bytes.push(b'\n');
            if let Err(error) = stream.write_all(&bytes) {
                eprintln!("gitrun control-manager: failed to return response: {error}");
            }
        }
        Err(error) => {
            eprintln!("gitrun control-manager: failed to encode response: {error}");
        }
    }
}

/// Start one fixed, allowlisted maintenance command in a transient system
/// service. This deliberately does not forward caller-provided arguments,
/// paths, or environment variables to a root process.
#[cfg(all(target_os = "linux", not(any(kani, verus))))]
fn schedule_maintenance_task(task: &str) -> Result<Value, String> {
    use std::process::Command;

    let (arguments, label): (&[&str], &str) = match task {
        "update" => (&["--no-cat", "update"], "signed GitRun update"),
        "update_containers" => (
            &["--no-cat", "update", "--only-containers"],
            "permanent runner update",
        ),
        "reinstall_latest" => (
            &["--no-cat", "--reinstall-latest-root"],
            "verified GitRun reinstall",
        ),
        "reinstall_saved" => (
            &["--no-cat", "--reinstall-existing-root"],
            "GitRun runtime rebuild",
        ),
        "uninstall" => (&["--no-cat", "--uninstall-root"], "GitRun uninstall"),
        _ => return Err("unsupported Control Manager maintenance task".into()),
    };

    let manager = gitrun_platform::detect_service_manager()
        .ok_or("no supported active service manager was detected")?;
    let executable = super::trusted_system_cli_path()
        .ok_or("trusted system GitRun CLI was not found; refusing maintenance task")?;

    match manager {
        gitrun_platform::ServiceManager::Systemd => {
            let manager_command = gitrun_platform::trusted_service_manager_binary(manager)
                .ok_or("trusted systemctl executable was not found")?;
            let active = Command::new(manager_command)
                .args(["is-active", "--quiet", "gitrun-control-maintenance.service"])
                .status()
                .map_err(|error| format!("unable to inspect maintenance task state: {error}"))?;
            if active.success() {
                return Err(
                    "another GitRun Control Manager maintenance task is already running".into(),
                );
            }

            // reset-failed clears a previous failed transient unit; it does not
            // change any installed service or retry an earlier command.
            let manager_command = gitrun_platform::trusted_service_manager_binary(manager)
                .ok_or("trusted systemctl executable was not found")?;
            let _ = Command::new(manager_command)
                .args(["reset-failed", "gitrun-control-maintenance.service"])
                .status();

            let systemd_run = Path::new("/usr/bin/systemd-run");
            let output = Command::new(systemd_run)
                .args([
                    "--system",
                    "--unit=gitrun-control-maintenance",
                    "--collect",
                    "--no-block",
                    "--property=Type=oneshot",
                    "--property=TimeoutStartSec=0",
                    "--description",
                ])
                .arg(format!("GitRun Control Manager: {label}"))
                .arg(executable)
                .args(arguments)
                .output()
                .map_err(|error| format!("unable to schedule {label}: {error}"))?;
            if !output.status.success() {
                let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                return Err(if detail.is_empty() {
                    format!(
                        "systemd could not schedule {label} (status {})",
                        output.status
                    )
                } else {
                    format!("systemd could not schedule {label}: {detail}")
                });
            }

            Ok(serde_json::json!({
                "scheduled": true,
                "task": task,
                "label": label,
                "unit": "gitrun-control-maintenance.service",
                "message": format!("{label} was handed to systemd. Follow its journal for progress and final status.")
            }))
        }
        gitrun_platform::ServiceManager::OpenRc | gitrun_platform::ServiceManager::Runit => {
            schedule_detached_maintenance_task(task, arguments, label, &executable)
        }
    }
}

#[cfg(all(target_os = "linux", not(any(kani, verus))))]
fn schedule_detached_maintenance_task(
    task: &str,
    arguments: &[&str],
    label: &str,
    executable: &Path,
) -> Result<Value, String> {
    use std::fs::{self, OpenOptions};
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let runtime_dir = Path::new("/run");
    let runtime_meta = fs::symlink_metadata(runtime_dir)
        .map_err(|error| format!("cannot inspect maintenance runtime directory: {error}"))?;
    if runtime_meta.file_type().is_symlink()
        || !runtime_meta.is_dir()
        || runtime_meta.uid() != 0
        || runtime_meta.permissions().mode() & 0o022 != 0
    {
        return Err("refusing an unsafe maintenance runtime directory".into());
    }

    // The inherited flock remains held by the detached task after the
    // Control Manager returns to its IPC loop, preventing duplicate work.
    let lock_path = Path::new("/run/gitrun-control-maintenance.lock");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(lock_path)
        .map_err(|error| format!("cannot open maintenance lock: {error}"))?;
    let lock_meta = lock
        .metadata()
        .map_err(|error| format!("cannot inspect maintenance lock: {error}"))?;
    if !lock_meta.is_file()
        || lock_meta.uid() != 0
        || lock_meta.nlink() != 1
        || lock_meta.permissions().mode() & 0o022 != 0
    {
        return Err("refusing an unsafe maintenance lock file".into());
    }
    lock.set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(|error| format!("cannot secure maintenance lock: {error}"))?;
    let lock_fd = lock.as_raw_fd();
    if unsafe { libc::flock(lock_fd, libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::WouldBlock {
            return Err(
                "another GitRun Control Manager maintenance task is already running".into(),
            );
        }
        return Err(format!("cannot acquire maintenance lock: {error}"));
    }
    // Never place privileged maintenance output in the configurable/user-owned
    // GitRun log directory. /var/log is the trusted root-owned ancestor.
    let log_parent = Path::new("/var/log");
    let parent_meta = fs::symlink_metadata(log_parent)
        .map_err(|error| format!("cannot inspect maintenance log parent: {error}"))?;
    if parent_meta.file_type().is_symlink()
        || !parent_meta.is_dir()
        || parent_meta.uid() != 0
        || parent_meta.permissions().mode() & 0o022 != 0
    {
        return Err("refusing an unsafe maintenance log parent".into());
    }
    let log_dir = log_parent.join("gitrun-control-maintenance");
    match fs::DirBuilder::new().mode(0o700).create(&log_dir) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(format!("cannot create maintenance log directory: {error}")),
    }
    let log_dir_meta = fs::symlink_metadata(&log_dir)
        .map_err(|error| format!("cannot inspect maintenance log directory: {error}"))?;
    if log_dir_meta.file_type().is_symlink()
        || !log_dir_meta.is_dir()
        || log_dir_meta.uid() != 0
        || log_dir_meta.permissions().mode() & 0o022 != 0
    {
        return Err("refusing an unsafe maintenance log directory".into());
    }
    fs::set_permissions(&log_dir, fs::Permissions::from_mode(0o700))
        .map_err(|error| format!("cannot secure maintenance log directory: {error}"))?;
    let log_path = log_dir.join("maintenance.log");
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&log_path)
        .map_err(|error| format!("cannot open maintenance log: {error}"))?;
    let log_meta = log
        .metadata()
        .map_err(|error| format!("cannot inspect maintenance log: {error}"))?;
    if !log_meta.is_file()
        || log_meta.uid() != 0
        || log_meta.nlink() != 1
        || log_meta.permissions().mode() & 0o022 != 0
    {
        return Err("refusing an unsafe maintenance log file".into());
    }
    log.set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(|error| format!("cannot secure maintenance log: {error}"))?;

    let stderr = log
        .try_clone()
        .map_err(|error| format!("cannot duplicate maintenance log handle: {error}"))?;
    let mut command = Command::new(executable);
    command
        .args(arguments)
        .env("GITRUN_MAINTENANCE_LOCK_FD", lock_fd.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(stderr));
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            // Keep the descriptor close-on-exec in the parent. Only this
            // detached child inherits it; the CLI restores CLOEXEC as soon
            // as it starts, before launching any service or helper process.
            let flags = libc::fcntl(lock_fd, libc::F_GETFD);
            if flags < 0 || libc::fcntl(lock_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command
        .spawn()
        .map_err(|error| format!("unable to launch detached {label}: {error}"))?;
    let pid = child.id();
    let child_slot = std::sync::Arc::new(std::sync::Mutex::new(Some(child)));
    let reaper_slot = std::sync::Arc::clone(&child_slot);
    if let Err(error) = std::thread::Builder::new()
        .name("gitrun-maintenance-reaper".into())
        .spawn(move || {
            if let Ok(mut slot) = reaper_slot.lock() {
                if let Some(mut child) = slot.take() {
                    let _ = child.wait();
                }
            }
        })
    {
        if let Ok(mut slot) = child_slot.lock() {
            if let Some(mut child) = slot.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        return Err(format!("unable to start maintenance child reaper: {error}"));
    }

    Ok(serde_json::json!({
        "scheduled": true,
        "task": task,
        "label": label,
        "pid": pid,
        "unit": "detached-process",
        "log_path": log_path.display().to_string(),
        "message": format!("{label} was launched as a detached root process. Output is written to {}.", log_path.display())
    }))
}

#[cfg(all(not(target_os = "linux"), not(any(kani, verus))))]
fn schedule_maintenance_task(_task: &str) -> Result<Value, String> {
    Err("GitRun Control Manager maintenance tasks are Linux-only".into())
}

#[cfg(all(target_os = "linux", not(any(kani, verus))))]
fn needs_confirmation(action: &str, args: &Value) -> bool {
    match action {
        "vault_delete" | "vm_delete" | "zizmor_install" | "zizmor_disable" => true,
        "gitrun_settings_save" | "dashboard_settings_save" => {
            args.get("confirm_socket_opt_out").and_then(Value::as_bool) == Some(true)
        }
        "maintenance_task" | "json_recovery" => true,
        "service_control" => matches!(
            args.get("action").and_then(Value::as_str),
            Some("stop" | "restart")
        ),
        "fast_stop" => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maintenance_tasks_are_allowlisted() {
        assert!(schedule_maintenance_task("arbitrary-command").is_err());
    }

    #[test]
    fn server_action_allowlist_rejects_unrecognized_operations() {
        assert!(action_is_allowed("read", "overview"));
        assert!(action_is_allowed("write", "service_control"));
        assert!(!action_is_allowed("write", "run_shell"));
        assert!(!action_is_allowed("read", "../../etc/shadow"));
        assert!(!action_is_allowed("delete", "vault_delete"));
    }

    #[test]
    fn request_schema_rejects_unknown_fields() {
        let raw = r#"{"operation":"read","action":"config","args":{},"executable":"/bin/sh"}"#;
        assert!(serde_json::from_str::<Request>(raw).is_err());
    }

    #[test]
    fn confirmation_gate_covers_destructive_operations() {
        assert!(needs_confirmation("vault_delete", &serde_json::json!({})));
        assert!(needs_confirmation("vm_delete", &serde_json::json!({})));
        assert!(needs_confirmation("fast_stop", &serde_json::json!({})));
        assert!(needs_confirmation(
            "service_control",
            &serde_json::json!({"action":"restart"})
        ));
        assert!(!needs_confirmation(
            "service_control",
            &serde_json::json!({"action":"start"})
        ));
    }

    #[test]
    fn privileged_socket_policy_change_requires_confirmation() {
        assert!(needs_confirmation(
            "gitrun_settings_save",
            &serde_json::json!({"confirm_socket_opt_out":true})
        ));
        assert!(!needs_confirmation(
            "gitrun_settings_save",
            &serde_json::json!({"confirm_socket_opt_out":false})
        ));
        assert!(needs_confirmation(
            "dashboard_settings_save",
            &serde_json::json!({"confirm_socket_opt_out":true})
        ));
        assert!(!needs_confirmation(
            "dashboard_settings_save",
            &serde_json::json!({"confirm_socket_opt_out":false})
        ));
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn unix_ipc_round_trip_reports_channel_echo_and_latency() {
        use std::os::unix::net::UnixListener;
        use std::time::{Instant, SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock must be after the Unix epoch")
            .as_nanos();
        let socket_path = std::env::temp_dir().join(format!(
            "gitrun-control-ipc-test-{}-{nonce}.sock",
            std::process::id()
        ));
        let listener = UnixListener::bind(&socket_path).expect("bind isolated IPC test socket");
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept IPC test client");
            serve_client(stream);
        });

        let payload = serde_json::json!({
            "origin": "gitrun-manage",
            "probe": "read-only-ipc-contract",
            "sequence": 1
        });
        let started = Instant::now();
        let (reply, timing) = request_at_timed(&socket_path, "read", "ipc_ping", payload.clone())
            .expect("IPC ping must complete");
        let round_trip = started.elapsed();
        server.join().expect("IPC test server must finish");
        let _ = std::fs::remove_file(&socket_path);

        assert_eq!(reply["channel"], "unix-domain-socket");
        assert_eq!(reply["protocol"], "newline-delimited-json");
        assert_eq!(reply["echo"], payload);
        assert!(reply["server_elapsed_us"].as_u64().is_some());
        assert!(round_trip < std::time::Duration::from_secs(5));

        eprintln!(
            "IPC contract: channel=unix-domain-socket protocol=newline-delimited-json connect_ms={:.3} forward_ms={:.3} backward_ms={:.3} round_trip_ms={:.3} server_elapsed_us={}",
            timing.connect.as_secs_f64() * 1_000.0,
            timing.forward.as_secs_f64() * 1_000.0,
            timing.backward.as_secs_f64() * 1_000.0,
            round_trip.as_secs_f64() * 1_000.0,
            reply["server_elapsed_us"].as_u64().unwrap_or_default()
        );
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn unix_ipc_rejects_unallowlisted_and_unconfirmed_commands() {
        use std::os::unix::net::UnixListener;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock must be after the Unix epoch")
            .as_nanos();
        let socket_path = std::env::temp_dir().join(format!(
            "gitrun-control-ipc-deny-test-{}-{nonce}.sock",
            std::process::id()
        ));
        let listener = UnixListener::bind(&socket_path).expect("bind isolated IPC test socket");
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (stream, _) = listener.accept().expect("accept IPC test client");
                serve_client(stream);
            }
        });

        let denied = request_at(
            &socket_path,
            "write",
            "run_shell",
            serde_json::json!({"command":"true"}),
        )
        .expect_err("arbitrary shell actions must be rejected");
        assert!(denied.contains("unsupported control-manager action"));

        let unconfirmed = request_at(
            &socket_path,
            "write",
            "maintenance_task",
            serde_json::json!({"task":"update"}),
        )
        .expect_err("maintenance actions must require explicit confirmation");
        assert!(unconfirmed.contains("requires explicit confirmation"));

        server.join().expect("IPC denial server must finish");
        let _ = std::fs::remove_file(&socket_path);
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn unix_ipc_dispatches_safe_test_write_in_both_directions() {
        use std::os::unix::net::UnixListener;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock must be after the Unix epoch")
            .as_nanos();
        let socket_path = std::env::temp_dir().join(format!(
            "gitrun-control-ipc-write-test-{}-{nonce}.sock",
            std::process::id()
        ));
        let listener = UnixListener::bind(&socket_path).expect("bind isolated IPC test socket");
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept IPC test client");
            serve_client(stream);
        });

        let payload = serde_json::json!({
            "origin": "dashboard-adapter",
            "probe": "harmless-test-write",
            "sequence": 2
        });
        let reply = request_at(&socket_path, "write", "ipc_test_write", payload.clone())
            .expect("test-only write probe must complete");
        server.join().expect("IPC write test server must finish");
        let _ = std::fs::remove_file(&socket_path);

        assert_eq!(reply["channel"], "unix-domain-socket");
        assert_eq!(reply["protocol"], "newline-delimited-json");
        assert_eq!(reply["echo"], payload);
        assert!(reply["server_elapsed_us"].as_u64().is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn unix_ipc_dispatches_a_real_read_through_shared_management_backend() {
        use std::os::unix::net::UnixListener;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock must be after the Unix epoch")
            .as_nanos();
        let socket_path = std::env::temp_dir().join(format!(
            "gitrun-control-ipc-backend-test-{}-{nonce}.sock",
            std::process::id()
        ));
        let listener = UnixListener::bind(&socket_path).expect("bind isolated IPC test socket");
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept IPC test client");
            serve_client(stream);
        });

        let reply = request_at(&socket_path, "read", "first_run", serde_json::json!({}))
            .expect("real read-only backend operation must complete");
        server.join().expect("backend IPC server must finish");
        let _ = std::fs::remove_file(&socket_path);

        assert!(reply.is_boolean(), "first_run must return a boolean result");
    }
}

#[cfg(kani)]
mod kani_verification {
    #[kani::proof]
    fn control_manager_action_allowlist_is_closed() {
        assert!(super::action_is_allowed("read", "first_run"));
        assert!(super::action_is_allowed("read", "overview"));
        assert!(super::action_is_allowed("read", "health"));
        assert!(super::action_is_allowed("read", "runners"));
        assert!(super::action_is_allowed("read", "host_resources"));
        assert!(super::action_is_allowed("read", "repository_activity"));
        assert!(super::action_is_allowed("read", "repo_detail"));
        assert!(super::action_is_allowed("read", "repo_bootstrap"));
        assert!(super::action_is_allowed("read", "config"));
        assert!(super::action_is_allowed("read", "gitrun_settings"));
        assert!(super::action_is_allowed("read", "security_summary"));
        assert!(super::action_is_allowed("read", "vault_secrets"));
        assert!(super::action_is_allowed("read", "gsr_status"));
        assert!(super::action_is_allowed("read", "gsr_events"));
        assert!(super::action_is_allowed("read", "service_logs"));
        assert!(super::action_is_allowed("read", "zizmor"));
        assert!(super::action_is_allowed("read", "logic_rules"));
        assert!(super::action_is_allowed("read", "vm_configs"));
        assert!(super::action_is_allowed("read", "hypervisor_decisions"));
        assert!(super::action_is_allowed("read", "kitty"));
        assert!(super::action_is_allowed("read", "repo_api_policies"));
        assert!(super::action_is_allowed("read", "dock_requirements"));
        assert!(super::action_is_allowed("read", "updates"));
        assert!(super::action_is_allowed("read", "updater_settings"));
        assert!(super::action_is_allowed("read", "updater_info"));
        assert!(super::action_is_allowed("write", "connect_repository"));
        assert!(super::action_is_allowed("write", "vm_configs_replace"));
        assert!(super::action_is_allowed("write", "fast_stop"));
        assert!(super::action_is_allowed("write", "vault_set"));
        assert!(super::action_is_allowed("write", "vault_delete"));
        assert!(super::action_is_allowed("write", "zizmor_install"));
        assert!(super::action_is_allowed("write", "zizmor_disable"));
        assert!(super::action_is_allowed("write", "logic_rules_save"));
        assert!(super::action_is_allowed("write", "vm_save"));
        assert!(super::action_is_allowed("write", "vm_delete"));
        assert!(super::action_is_allowed("write", "hypervisor_respond"));
        assert!(super::action_is_allowed("write", "kitty_save"));
        assert!(super::action_is_allowed("write", "gitrun_settings_save"));
        assert!(super::action_is_allowed("write", "config_save"));
        assert!(super::action_is_allowed("write", "dashboard_settings_save"));
        assert!(super::action_is_allowed("write", "updater_settings_save"));
        assert!(super::action_is_allowed(
            "write",
            "updater_operation_record"
        ));
        assert!(super::action_is_allowed("write", "service_control"));
        assert!(super::action_is_allowed("write", "maintenance_task"));
        assert!(super::action_is_allowed("write", "json_recovery"));
        assert!(!super::action_is_allowed("read", "vault_delete"));
        assert!(!super::action_is_allowed("write", "overview"));
        assert!(!super::action_is_allowed("delete", "vault_delete"));
        assert!(!super::action_is_allowed("read", "run_shell"));
        assert!(!super::action_is_allowed("write", "../../etc/shadow"));
        assert!(!super::action_is_allowed("read", "ipc_ping"));
        assert!(!super::action_is_allowed("write", "ipc_test_write"));
        assert!(!super::action_is_allowed("unknown", "overview"));
    }
}

#[cfg(verus)]
mod verus_verification {
    use vstd::prelude::*;

    verus! {
        proof fn control_manager_action_allowlist_is_closed() {
        assert(super::action_is_allowed("read", "first_run"));
        assert(super::action_is_allowed("read", "overview"));
        assert(super::action_is_allowed("read", "health"));
        assert(super::action_is_allowed("read", "runners"));
        assert(super::action_is_allowed("read", "host_resources"));
        assert(super::action_is_allowed("read", "repository_activity"));
        assert(super::action_is_allowed("read", "repo_detail"));
        assert(super::action_is_allowed("read", "repo_bootstrap"));
        assert(super::action_is_allowed("read", "config"));
        assert(super::action_is_allowed("read", "gitrun_settings"));
        assert(super::action_is_allowed("read", "security_summary"));
        assert(super::action_is_allowed("read", "vault_secrets"));
        assert(super::action_is_allowed("read", "gsr_status"));
        assert(super::action_is_allowed("read", "gsr_events"));
        assert(super::action_is_allowed("read", "service_logs"));
        assert(super::action_is_allowed("read", "zizmor"));
        assert(super::action_is_allowed("read", "logic_rules"));
        assert(super::action_is_allowed("read", "vm_configs"));
        assert(super::action_is_allowed("read", "hypervisor_decisions"));
        assert(super::action_is_allowed("read", "kitty"));
        assert(super::action_is_allowed("read", "repo_api_policies"));
        assert(super::action_is_allowed("read", "dock_requirements"));
        assert(super::action_is_allowed("read", "updates"));
        assert(super::action_is_allowed("read", "updater_settings"));
        assert(super::action_is_allowed("read", "updater_info"));
        assert(super::action_is_allowed("write", "connect_repository"));
        assert(super::action_is_allowed("write", "vm_configs_replace"));
        assert(super::action_is_allowed("write", "fast_stop"));
        assert(super::action_is_allowed("write", "vault_set"));
        assert(super::action_is_allowed("write", "vault_delete"));
        assert(super::action_is_allowed("write", "zizmor_install"));
        assert(super::action_is_allowed("write", "zizmor_disable"));
        assert(super::action_is_allowed("write", "logic_rules_save"));
        assert(super::action_is_allowed("write", "vm_save"));
        assert(super::action_is_allowed("write", "vm_delete"));
        assert(super::action_is_allowed("write", "hypervisor_respond"));
        assert(super::action_is_allowed("write", "kitty_save"));
        assert(super::action_is_allowed("write", "gitrun_settings_save"));
        assert(super::action_is_allowed("write", "config_save"));
        assert(super::action_is_allowed("write", "dashboard_settings_save"));
        assert(super::action_is_allowed("write", "updater_settings_save"));
        assert(super::action_is_allowed("write", "updater_operation_record"));
        assert(super::action_is_allowed("write", "service_control"));
        assert(super::action_is_allowed("write", "maintenance_task"));
        assert(super::action_is_allowed("write", "json_recovery"));
        assert(!super::action_is_allowed("read", "vault_delete"));
        assert(!super::action_is_allowed("write", "overview"));
        assert(!super::action_is_allowed("delete", "vault_delete"));
        assert(!super::action_is_allowed("read", "run_shell"));
        assert(!super::action_is_allowed("write", "../../etc/shadow"));
        assert(!super::action_is_allowed("read", "ipc_ping"));
        assert(!super::action_is_allowed("write", "ipc_test_write"));
        assert(!super::action_is_allowed("unknown", "overview"));
        }
    }
}

#[cfg(kani)]
#[allow(dead_code)]
fn main() {}

#[cfg(verus)]
#[allow(dead_code)]
fn main() {}
