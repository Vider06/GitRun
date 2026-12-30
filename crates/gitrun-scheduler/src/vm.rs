//! VM lifecycle and managed disk primitives for supported Linux hosts.
//!
//! KVM/libvirt is preferred when available, with VirtualBox as a conditional
//! fallback. These primitives do not make a VM's Docker daemon a supported
//! runner backend: Linux runners require the local GitRun API socket, which
//! is not forwarded into remote guests. Windows workloads are unsupported.

#[cfg(verus)]
use vstd::prelude::{verus_spec, verus_verify, SpecOrd};

#[cfg(not(any(kani, verus)))]
use serde::{Deserialize, Serialize};
#[cfg(not(any(kani, verus)))]
use std::collections::HashSet;
#[cfg(not(any(kani, verus)))]
use std::fs;
#[cfg(not(any(kani, verus)))]
use std::io::Read;
#[cfg(not(any(kani, verus)))]
use std::ffi::{OsStr, OsString};
#[cfg(not(any(kani, verus)))]
use std::path::{Path, PathBuf};
#[cfg(not(any(kani, verus)))]
use std::process::{Command, Output, Stdio};
#[cfg(not(any(kani, verus)))]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(not(any(kani, verus)))]
use std::thread;
#[cfg(not(any(kani, verus)))]
use std::time::{Duration, Instant};
#[cfg(not(any(kani, verus)))]
use thiserror::Error;

#[cfg(not(any(kani, verus)))]
const HYPERVISOR_COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
#[cfg(not(any(kani, verus)))]
const IMAGE_CLONE_TIMEOUT: Duration = Duration::from_secs(60 * 60);
#[cfg(not(any(kani, verus)))]
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Error)]
#[cfg(not(any(kani, verus)))]
pub enum VmError {
    #[error("{0:?} is not installed or not usable on this host")]
    HypervisorUnavailable(HypervisorKind),
    #[error("invalid VM configuration file: {0}")]
    Decode(#[from] serde_json::Error),
    #[error("invalid VM configuration: {0}")]
    InvalidConfig(String),
    #[error("hypervisor command failed: {0}")]
    Command(String),
    #[error("external tool '{0}' is not installed or not usable")]
    ToolUnavailable(String),
    #[error("hypervisor command timed out: {0}")]
    CommandTimeout(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("VM '{0}' did not report a usable IPv4 address within the startup timeout")]
    NoIpAddress(String),
}

#[cfg(not(any(kani, verus)))]
pub type Result<T> = std::result::Result<T, VmError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg(not(any(kani, verus)))]
pub enum HypervisorKind {
    Kvm,
    VirtualBox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg(not(any(kani, verus)))]
pub enum ActivationMode {
    /// VM starts on first use and remains running. Automatic idle shutdown is
    /// not implemented yet because the scheduler does not own a reliable
    /// cross-backend signal that every guest workload has finished.
    Standard,
    /// Explicitly opts into the experimental warm-VM behavior: after first
    /// startup the VM remains running rather than being stopped automatically.
    AlwaysOnExperimental,
    /// Reserved for runner-lifecycle integration. Validation rejects this
    /// mode until snapshot rollback is tied to an authoritative idle boundary.
    EphemeralSnapshotRollback,
    /// Reserved for runner-lifecycle integration. Validation rejects this
    /// mode until the scheduler can safely recreate VMs between workloads.
    EphemeralVm,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg(not(any(kani, verus)))]
pub struct VmConfig {
    /// VM definition name. Must be unique across both hypervisors — callers
    /// shouldn't assume which one owns a given name without checking
    /// `VmConfig::hypervisor`.
    pub name: String,
    /// Hypervisor used by direct VM lifecycle calls. The automatic
    /// `vm_resolution` flow starts with its KVM-preferred probing policy and
    /// records the actual hypervisor selected for this VM; this field is still
    /// part of the persisted VM definition and changes its configuration
    /// identity.
    pub hypervisor: HypervisorKind,
    /// Path to the base disk image to clone from when provisioning. The path
    /// must point to a regular file; hypervisor-specific image format
    /// compatibility is checked by the hypervisor tools during provisioning.
    pub base_disk_image: String,
    pub memory_mb: u32,
    pub cpus: u32,
    /// Port the Docker daemon inside the VM listens on (commonly 2376 for
    /// TLS-secured remote Docker).
    pub docker_port: u16,
    /// Directory containing ca.pem, cert.pem, and key.pem for authenticated
    /// Docker TLS to this VM's remote daemon. Provisioning fails closed when
    /// empty; serde default only keeps legacy config files parseable so the
    /// operator receives an explicit runtime configuration error.
    #[serde(default)]
    pub docker_tls_cert_dir: String,
    pub activation: ActivationMode,
    /// Legacy metadata retained for reading existing VM definitions. A true
    /// value is rejected because Windows workloads are unsupported by GitRun.
    pub is_windows: bool,
}


#[derive(Debug, Serialize, Deserialize)]
#[cfg(not(any(kani, verus)))]
struct ManagedDiskIdentity {
    version: u8,
    vm_name: String,
    configured_base_disk_image: String,
    resolved_base_disk_image_hex: String,
}

#[cfg(not(any(kani, verus)))]
const MAX_MANAGED_DISK_IDENTITY_BYTES: usize = 16 * 1024;

/// Loads VM definitions from `{state_dir}/vm-configs.json` — the same file
/// and format the dashboard's `list_vm_configs`/`save_vm_config` Tauri
/// commands already read and write (see
/// `gitrun-dashboard-tauri/src-tauri/src/lib.rs`). Mirrors
/// `logic_containers::load_rules` exactly: missing file means "no VMs
/// configured yet", not an error.
///
/// This used to be `Config::vm_definitions`, an env-var string parsed by a
/// hand-rolled `key:value,key:value` format — before it was noticed that
/// the dashboard already had a *different*, working, JSON-based way to
/// manage VM configs that the autoscaler was never reading, meaning
/// anything an operator configured through the dashboard would have been
/// silently invisible to the scheduler. Switched to share the dashboard's
/// file/format instead of inventing a second, disconnected one.
#[cfg(not(any(kani, verus)))]
pub fn load_vm_configs(state_dir: &Path) -> Result<Vec<VmConfig>> {
    let path = state_dir.join("vm-configs.json");
    let configs = match fs::read_to_string(&path) {
        Ok(raw) => serde_json::from_str(&raw)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error.into()),
    };
    validate_vm_configs(&configs)?;
    Ok(configs)
}

#[cfg(not(any(kani, verus)))]
fn validate_vm_configs(configs: &[VmConfig]) -> Result<()> {
    let mut names = HashSet::with_capacity(configs.len());
    let mut managed_disk_keys = HashSet::with_capacity(configs.len());
    let mut virtualbox_ports = HashSet::new();

    for config in configs {
        if config.is_windows {
            return Err(VmError::InvalidConfig(format!(
                "VM '{}' requests Windows workloads, but Windows is unsupported by GitRun",
                config.name
            )));
        }
        let name = config.name.trim();
        if !vm_name_shape_is_valid(
            !name.is_empty(),
            name == config.name,
            config.name.chars().any(char::is_control),
            config.name.contains('/') || config.name.contains('\\'),
        ) {
            return Err(VmError::InvalidConfig(format!(
                "VM name '{}' is empty, has surrounding whitespace, control characters, or path separators",
                config.name
            )));
        }
        if !names.insert(name.to_ascii_lowercase()) {
            return Err(VmError::InvalidConfig(format!(
                "duplicate VM name (case-insensitive): '{}'",
                config.name
            )));
        }

        let image = config.base_disk_image.trim();
        if image.is_empty() || image.chars().any(char::is_control) {
            return Err(VmError::InvalidConfig(format!(
                "VM '{}' has an invalid base disk image path",
                config.name
            )));
        }
        let safe_name = config
            .name
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
                    ch
                } else {
                    '_'
                }
            })
            .collect::<String>();
        let extension = match config.hypervisor {
            HypervisorKind::Kvm => "qcow2",
            HypervisorKind::VirtualBox => "vdi",
        };
        let disk_key = format!(
            "{}-{:016x}.{extension}",
            safe_name.to_ascii_lowercase(),
            stable_hash(&config.base_disk_image)
        );
        if !managed_disk_keys.insert(disk_key) {
            return Err(VmError::InvalidConfig(format!(
                "VM '{}' collides with another VM's sanitized managed disk path; rename the VM or use a distinct base disk image",
                config.name
            )));
        }
        match config.activation {
            ActivationMode::EphemeralSnapshotRollback => {
                return Err(VmError::InvalidConfig(format!(
                    "VM '{}' requests EphemeralSnapshotRollback, but snapshot reset is not yet wired to an authoritative runner-idle boundary; refusing to risk resetting an active workload",
                    config.name
                )));
            }
            ActivationMode::EphemeralVm => {
                return Err(VmError::InvalidConfig(format!(
                    "VM '{}' requests EphemeralVm, but per-runner VM recreation is not implemented",
                    config.name
                )));
            }
            ActivationMode::Standard | ActivationMode::AlwaysOnExperimental => {}
        }
        if config.memory_mb == 0 {
            return Err(VmError::InvalidConfig(format!(
                "VM '{}' must allocate at least 1 MiB",
                config.name
            )));
        }
        if config.cpus == 0 {
            return Err(VmError::InvalidConfig(format!(
                "VM '{}' must have at least 1 CPU",
                config.name
            )));
        }
        if config.docker_port == 0 {
            return Err(VmError::InvalidConfig(format!(
                "VM '{}' must use a non-zero Docker port",
                config.name
            )));
        }

        if config.docker_tls_cert_dir.trim().is_empty() {
            return Err(VmError::InvalidConfig(format!(
                "VM '{}' requires docker_tls_cert_dir for authenticated Docker TLS",
                config.name
            )));
        }
        if config.docker_tls_cert_dir.trim() != config.docker_tls_cert_dir {
            return Err(VmError::InvalidConfig(format!(
                "VM '{}' Docker TLS credential directory must not have surrounding whitespace",
                config.name
            )));
        }
        {
            // Validate and consume the exact same configured path. Never trim
            // here: Docker receives this original value as DOCKER_CERT_PATH.
            let cert_dir = Path::new(&config.docker_tls_cert_dir);
            if !cert_dir.is_absolute() {
                return Err(VmError::InvalidConfig(format!(
                    "VM '{}' Docker TLS credential directory must be an absolute path",
                    config.name
                )));
            }
            for name in ["ca.pem", "cert.pem", "key.pem"] {
                let path = cert_dir.join(name);
                let metadata = fs::symlink_metadata(&path).map_err(|error| {
                    VmError::InvalidConfig(format!(
                        "VM '{}' Docker TLS credential is missing or unreadable: {} ({error})",
                        config.name,
                        path.display()
                    ))
                })?;
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    return Err(VmError::InvalidConfig(format!(
                        "VM '{}' Docker TLS credential must be a regular, non-symlink file: {}",
                        config.name,
                        path.display()
                    )));
                }
                if name == "key.pem" {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let mode = metadata.permissions().mode() & 0o777;
                        if mode & 0o077 != 0 {
                            return Err(VmError::InvalidConfig(format!(
                                "VM '{}' Docker TLS private key must not be group/world-accessible (mode {mode:o})",
                                config.name
                            )));
                        }
                    }
                }
            }
        }

        if matches!(config.hypervisor, HypervisorKind::VirtualBox)
            && !virtualbox_ports.insert(config.docker_port)
        {
            return Err(VmError::InvalidConfig(format!(
                "duplicate VirtualBox host Docker port: {}",
                config.docker_port
            )));
        }
    }

    Ok(())
}
/// Validates one VM definition before it enters an asynchronous lifecycle
/// operation. Kept crate-visible so the resolver can reject bad dashboard
/// configuration before creating background state or waiting for operator input.
#[cfg_attr(verus, verus_verify(dual_spec, closed))]
#[cfg_attr(
    verus,
    verus_spec(
        returns nonempty && already_trimmed && !has_control && !has_path_separator
    )
)]
pub(crate) fn vm_name_shape_is_valid(
    nonempty: bool,
    already_trimmed: bool,
    has_control: bool,
    has_path_separator: bool,
) -> bool {
    nonempty && already_trimmed && !has_control && !has_path_separator
}

#[cfg_attr(verus, verus_verify(dual_spec, closed))]
#[cfg_attr(verus, verus_spec(returns length > 0 && length <= 128))]
pub(crate) fn snapshot_name_length_is_valid(length: usize) -> bool {
    length > 0 && length <= 128
}

#[cfg(not(any(kani, verus)))]
pub(crate) fn validate_vm_config(config: &VmConfig) -> Result<()> {
    validate_vm_configs(std::slice::from_ref(config))
}

/// Saves VM definitions to `{state_dir}/vm-configs.json`, same atomic
/// write-then-rename pattern as `logic_containers::save_rules`. Not
/// currently called from `gitrun-scheduler` itself (the dashboard is the
/// only writer today, via its own `save_vm_config` command) — provided
/// here so any other future caller (e.g. `gitrun setup`, or a CLI command)
/// has a single correct implementation to share rather than reinventing
/// the atomic-write dance.
#[cfg(not(any(kani, verus)))]
pub fn save_vm_configs(state_dir: &Path, configs: &[VmConfig]) -> Result<()> {
    validate_vm_configs(configs)?;

    let path = state_dir.join("vm-configs.json");
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| VmError::InvalidConfig("invalid VM configuration file name".into()))?;
    let tmp = parent.join(format!(
        ".{file_name}.tmp-{}-{sequence}",
        std::process::id()
    ));

    let serialized = serde_json::to_string_pretty(configs)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // VM definitions can contain host filesystem paths and private TLS
        // credential locations. Never create the staged replacement using a
        // permissive inherited umask when this is called by a privileged helper.
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    use std::io::Write;
    file.write_all(serialized.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    drop(file);

    if let Err(error) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(error.into());
    }

    #[cfg(unix)]
    {
        fs::File::open(parent)?.sync_all()?;
    }

    Ok(())
}

#[cfg(not(any(kani, verus)))]
pub fn find_vm_config<'a>(definitions: &'a [VmConfig], name: &str) -> Option<&'a VmConfig> {
    definitions.iter().find(|v| v.name == name)
}

/// What to do about hypervisor availability for a *new* VM. This is the
/// single place implementing the operator's "KVM not supported, want to try
/// VirtualBox instead?" framing — the dashboard/CLI calls
/// `resolve_hypervisor_choice()` and acts on the result, rather than any
/// caller hardcoding a hypervisor or silently switching between them.
#[cfg(not(any(kani, verus)))]
pub enum HypervisorChoice {
    /// KVM is available and should be used without asking.
    UseKvm,
    /// Both KVM and VirtualBox could plausibly be made available, but KVM
    /// isn't usable right now — the operator should be asked before falling
    /// back, per the "want to try VirtualBox instead?" framing, rather than
    /// silently switching hypervisors underneath them.
    AskToFallBackToVirtualBox,
    /// Neither is available right now (and KVM looks installable with just
    /// a package, so that's the more helpful thing to surface first rather
    /// than immediately pushing VirtualBox).
    NeitherAvailable,
}

/// Checks the host and returns what choice should be presented/acted on.
/// Does not install anything or make the decision itself.
#[cfg(not(any(kani, verus)))]
pub fn resolve_hypervisor_choice() -> HypervisorChoice {
    if is_kvm_available() {
        return HypervisorChoice::UseKvm;
    }
    if is_virtualbox_installed() {
        return HypervisorChoice::AskToFallBackToVirtualBox;
    }
    if kvm_device_exists() {
        // /dev/kvm exists but virsh isn't installed — KVM is plausible with
        // just a package install; don't push VirtualBox as the first
        // suggestion in that case.
        HypervisorChoice::NeitherAvailable
    } else {
        HypervisorChoice::AskToFallBackToVirtualBox
    }
}

#[cfg(not(any(kani, verus)))]
fn kvm_device_exists() -> bool {
    std::path::Path::new("/dev/kvm").exists()
}

#[cfg(not(any(kani, verus)))]
fn is_kvm_available() -> bool {
    kvm_device_exists()
        && run(HypervisorKind::Kvm, &["list", "--all", "--name"])
            .map(|output| output.status.success())
            .unwrap_or(false)
}

#[cfg(not(any(kani, verus)))]
pub fn is_virtualbox_installed() -> bool {
    run_tool("VBoxManage", &["--version"])
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// Human-readable, non-executed guidance for installing a hypervisor.
/// Deliberately text, not an automated installer: the correct package
/// manager invocation depends on the host distro, and — for VirtualBox
/// specifically — installing it can involve accepting a license for the
/// Extension Pack that GitRun should not silently accept on the operator's
/// behalf. A security/licensing-relevant action like this should be an
/// explicit, visible step, not something buried in a background
/// provisioning routine (same reasoning as `docs/SECURITY_MODEL.md`).
#[cfg(not(any(kani, verus)))]
pub fn install_instructions(kind: HypervisorKind) -> &'static str {
    match kind {
        HypervisorKind::Kvm => {
            "Install libvirt + virsh + qemu-img (e.g. `apt install qemu-kvm libvirt-daemon-system libvirt-clients qemu-utils` on Debian/Ubuntu), \
             ensure /dev/kvm exists (check with `ls /dev/kvm`; if missing, verify virtualization is enabled in \
             the host's BIOS/hypervisor settings), and add the GitRun service user to the `libvirt` group."
        }
        HypervisorKind::VirtualBox => {
            "Install VirtualBox from your distro's package manager or Oracle's .deb/.rpm (headless use does not \
             require the Extension Pack, which has separate licensing terms for commercial use — review those \
             terms before installing it if GitRun will run in a commercial setting)."
        }
    }
}

#[cfg(not(any(kani, verus)))]
fn run(kind: HypervisorKind, args: &[&str]) -> Result<Output> {
    let program = match kind {
        HypervisorKind::Kvm => "virsh",
        HypervisorKind::VirtualBox => "VBoxManage",
    };
    run_tool(program, args).map_err(|error| match error {
        VmError::ToolUnavailable(_) => VmError::HypervisorUnavailable(kind),
        other => other,
    })
}

#[cfg(not(any(kani, verus)))]
fn run_tool(program: &str, args: &[&str]) -> Result<Output> {
    run_tool_with_timeout(program, args, HYPERVISOR_COMMAND_TIMEOUT)
}

#[cfg(not(any(kani, verus)))]
fn run_tool_with_timeout<S: AsRef<OsStr>>(
    program: &str,
    args: &[S],
    timeout: Duration,
) -> Result<Output> {
    let mut child = Command::new(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                VmError::ToolUnavailable(program.to_owned())
            } else {
                VmError::Io(error)
            }
        })?;

    let stdout = child.stdout.take().map(|mut pipe| {
        thread::spawn(move || {
            let mut buffer = Vec::new();
            let _ = pipe.read_to_end(&mut buffer);
            buffer
        })
    });
    let stderr = child.stderr.take().map(|mut pipe| {
        thread::spawn(move || {
            let mut buffer = Vec::new();
            let _ = pipe.read_to_end(&mut buffer);
            buffer
        })
    });

    let rendered_args = args
        .iter()
        .map(|argument| argument.as_ref().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    let deadline = Instant::now()
        .checked_add(timeout)
        .unwrap_or_else(Instant::now);

    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout.map(|handle| handle.join());
                let _ = stderr.map(|handle| handle.join());
                return Err(VmError::CommandTimeout(format!(
                    "{program} {rendered_args}"
                )));
            }
            None => thread::sleep(Duration::from_millis(50)),
        }
    };

    let stdout = stdout
        .map(|handle| handle.join().unwrap_or_default())
        .unwrap_or_default();
    let stderr = stderr
        .map(|handle| handle.join().unwrap_or_default())
        .unwrap_or_default();

    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

#[cfg(not(any(kani, verus)))]
fn run_checked(kind: HypervisorKind, args: &[&str]) -> Result<String> {
    let output = run(kind, args)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(VmError::Command(if stderr.is_empty() {
            format!("{kind:?} command '{}' failed", args.join(" "))
        } else {
            stderr
        }));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(not(any(kani, verus)))]
fn run_tool_checked_with_timeout<S: AsRef<OsStr>>(
    program: &str,
    args: &[S],
    timeout: Duration,
) -> Result<()> {
    let output = run_tool_with_timeout(program, args, timeout)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let rendered_args = args
            .iter()
            .map(|argument| argument.as_ref().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        return Err(VmError::Command(if stderr.is_empty() {
            format!("{program} command '{rendered_args}' failed")
        } else {
            stderr
        }));
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn stable_hash(input: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[cfg(all(not(any(kani, verus)), unix))]
fn managed_disk_directory_at(home: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

    let home_metadata = fs::symlink_metadata(home)?;
    if !home_metadata.is_dir()
        || home_metadata.file_type().is_symlink()
        || home_metadata.mode() & 0o022 != 0
    {
        return Err(VmError::InvalidConfig(
            "VM disk storage requires a non-writable, non-symlink service home".into(),
        ));
    }
    // HOME is an operator-controlled service setting, but it must still
    // resolve to the account running this process rather than another user's
    // otherwise-private directory.
    let effective_uid = unsafe { libc::geteuid() };
    let owner = home_metadata.uid();
    if owner != effective_uid {
        return Err(VmError::InvalidConfig(
            "VM disk storage home is not owned by the GitRun service account".into(),
        ));
    }
    let mut current = fs::canonicalize(home)?;
    if current.to_str().is_none() {
        return Err(VmError::InvalidConfig(
            "VM disk storage HOME must be UTF-8 for libvirt XML paths".into(),
        ));
    }
    for (index, component) in [".local", "share", "gitrun", "vm-disks"].iter().enumerate() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if !metadata.is_dir()
                    || metadata.file_type().is_symlink()
                    || metadata.uid() != owner
                    || metadata.mode() & 0o022 != 0
                    || (index >= 2 && metadata.mode() & 0o077 != 0)
                {
                    return Err(VmError::InvalidConfig(format!(
                        "VM disk storage directory is not private and service-owned: {}",
                        current.display()
                    )));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut builder = fs::DirBuilder::new();
                builder.recursive(false).mode(0o700);
                match builder.create(&current) {
                    Ok(()) => {
                        fs::set_permissions(&current, fs::Permissions::from_mode(0o700))?;
                    }
                    Err(create_error)
                        if create_error.kind() == std::io::ErrorKind::AlreadyExists =>
                    {
                        // Another VM worker may have created this component
                        // after our initial metadata probe. Re-validate the
                        // resulting inode exactly as on the normal path.
                        let metadata = fs::symlink_metadata(&current)?;
                        if !metadata.is_dir()
                            || metadata.file_type().is_symlink()
                            || metadata.uid() != owner
                            || metadata.mode() & 0o022 != 0
                            || (index >= 2 && metadata.mode() & 0o077 != 0)
                        {
                            return Err(VmError::InvalidConfig(format!(
                                "VM disk storage directory is not private and service-owned: {}",
                                current.display()
                            )));
                        }
                    }
                    Err(create_error) => return Err(create_error.into()),
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(current)
}

#[cfg(not(any(kani, verus)))]
fn service_home_directory(home: Option<OsString>, effective_uid: u32) -> Result<PathBuf> {
    let home = match home {
        Some(home) if !home.as_os_str().is_empty() => PathBuf::from(home),
        _ if effective_uid == 0 => PathBuf::from("/root"),
        _ => {
            return Err(VmError::InvalidConfig(
                "VM disk storage requires HOME for a non-root service account".into(),
            ));
        }
    };
    if !home.is_absolute() {
        return Err(VmError::InvalidConfig(
            "VM disk storage HOME must be an absolute path".into(),
        ));
    }
    Ok(home)
}

#[cfg(all(not(any(kani, verus)), unix))]
fn managed_disk_directory() -> Result<PathBuf> {
    let home = service_home_directory(
        std::env::var_os("HOME"),
        unsafe { libc::geteuid() },
    )?;
    managed_disk_directory_at(&home)
}

#[cfg(not(any(kani, verus)))]
fn managed_disk_file_stem#[cfg(not(any(kani, verus)))]
fn managed_disk_file_stem(config: &VmConfig) -> String {
    let safe_name = config
        .name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
                ch
            } else {
                '_'
            }
        })
        .collect::<String>();
    // Leave ample room for the base-image digest, extension, and the
    // ".gitrun.json" identity-record suffix on 255-byte component filesystems.
    let bounded_name = if safe_name.len() > 80 {
        format!(
            "{}-{:016x}",
            safe_name.chars().take(48).collect::<String>(),
            stable_hash(&config.name)
        )
    } else {
        safe_name
    };
    format!(
        "{bounded_name}-{:016x}",
        stable_hash(&config.base_disk_image)
    )
}

#[cfg(all(test, not(any(kani, verus)), unix))]
fn managed_disk_path_at(config: &VmConfig, extension: &str, home: &Path) -> Result<PathBuf> {
    Ok(managed_disk_directory_at(home)?
        .join(format!("{}.{extension}", managed_disk_file_stem(config))))
}

#[cfg(all(not(any(kani, verus)), not(unix)))]
fn managed_disk_directory() -> Result<PathBuf> {
    Err(VmError::InvalidConfig(
        "secure managed VM disk storage is currently supported only on Unix hosts".into(),
    ))
}

#[cfg(not(any(kani, verus)))]
fn managed_disk_path(config: &VmConfig, extension: &str) -> Result<PathBuf> {
    Ok(managed_disk_directory()?.join(format!("{}.{extension}", managed_disk_file_stem(config))))
}

#[cfg(not(any(kani, verus)))]
fn legacy_managed_disk_path(config: &VmConfig, extension: &str) -> PathBuf {
    let base = Path::new(&config.base_disk_image);
    let parent = base.parent().unwrap_or_else(|| Path::new("."));
    let stem = base
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("disk");
    let safe_name = config
        .name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
                ch
            } else {
                '_'
            }
        })
        .collect::<String>();
    let hash = stable_hash(&config.base_disk_image);
    parent.join(format!("{stem}-gitrun-{safe_name}-{hash:016x}.{extension}"))
}

#[cfg(not(any(kani, verus)))]
fn reject_unmigrated_legacy_disk(config: &VmConfig, extension: &str, managed: &Path) -> Result<()> {
    let legacy = legacy_managed_disk_path(config, extension);
    if legacy == managed {
        return Ok(());
    }
    match fs::symlink_metadata(&legacy) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            Err(VmError::InvalidConfig(format!(
                "VM '{}' has a legacy managed disk at {}; move or securely migrate it to {} before provisioning to preserve guest data",
                config.name,
                legacy.display(),
                managed.display()
            )))
        }
        Ok(_) => Err(VmError::InvalidConfig(format!(
            "VM '{}' legacy disk path is not a regular file: {}",
            config.name,
            legacy.display()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(not(any(kani, verus)))]
fn canonical_base_disk_image(config: &VmConfig) -> Result<PathBuf> {
    let canonical = fs::canonicalize(&config.base_disk_image).map_err(|error| {
        VmError::InvalidConfig(format!(
            "VM '{}' base disk image cannot be resolved: {error}",
            config.name
        ))
    })?;
    if !fs::metadata(&canonical)?.is_file() {
        return Err(VmError::InvalidConfig(format!(
            "VM '{}' base disk image is not a regular file: {}",
            config.name, config.base_disk_image
        )));
    }
    Ok(canonical)
}

#[cfg(not(any(kani, verus)))]
fn xml_escape_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&apos;")
        .replace('"', "&quot;")
}

#[cfg(not(any(kani, verus)))]
fn ensure_clone_path_safe_for_base(
    config: &VmConfig,
    clone: &Path,
    base_canonical: &Path,
) -> Result<()> {
    let parent = clone
        .parent()
        .ok_or_else(|| VmError::InvalidConfig("managed disk path has no parent".into()))?;
    let parent_canonical = fs::canonicalize(parent)?;
    let clone_file_name = clone
        .file_name()
        .ok_or_else(|| VmError::InvalidConfig("managed disk path has no file name".into()))?;
    let clone_canonical = parent_canonical.join(clone_file_name);

    if clone_canonical.as_path() == base_canonical {
        return Err(VmError::InvalidConfig(format!(
            "VM '{}' managed disk path would overwrite its base image",
            config.name
        )));
    }

    let directory_metadata = fs::symlink_metadata(parent)?;
    let clone_metadata = match fs::symlink_metadata(clone) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    #[cfg(unix)]
    if let Some(metadata) = clone_metadata.as_ref() {
        use std::os::unix::fs::MetadataExt;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.uid() != directory_metadata.uid()
            || metadata.mode() & 0o022 != 0
        {
            return Err(VmError::InvalidConfig(format!(
                "VM '{}' managed disk is not a regular, service-owned, non-writable file: {}",
                config.name,
                clone.display()
            )));
        }
    }
    #[cfg(not(unix))]
    if clone_metadata
        .as_ref()
        .is_some_and(|metadata| !metadata.is_file())
    {
        return Err(VmError::InvalidConfig(format!(
            "VM '{}' managed disk is not a regular file: {}",
            config.name,
            clone.display()
        )));
    }

    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn ensure_clone_path_safe(config: &VmConfig, clone: &Path) -> Result<()> {
    let base_canonical = canonical_base_disk_image(config)?;
    ensure_clone_path_safe_for_base(config, clone, &base_canonical)
}

#[cfg(not(any(kani, verus)))]
#[cfg(not(any(kani, verus)))]
fn managed_disk_manifest_path(disk: &Path) -> PathBuf {
    let mut name = disk.as_os_str().to_os_string();
    name.push(".gitrun.json");
    PathBuf::from(name)
}

#[cfg(not(any(kani, verus)))]
fn resolved_base_disk_path_identity(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        encode_hex(path.as_os_str().as_bytes())
    }
    #[cfg(not(unix))]
    {
        encode_hex(path.to_string_lossy().as_bytes())
    }
}

#[cfg(not(any(kani, verus)))]
fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    encoded
}

#[cfg(not(any(kani, verus)))]
fn verify_managed_disk_identity_for_base(
    config: &VmConfig,
    disk: &Path,
    resolved_base_image: &Path,
) -> Result<()> {
    use std::io::Read;

    let manifest = managed_disk_manifest_path(disk);
    let metadata = fs::symlink_metadata(&manifest).map_err(|error| {
        VmError::InvalidConfig(format!(
            "VM '{}' managed disk has no trusted identity record: {} ({error})",
            config.name,
            manifest.display()
        ))
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(VmError::InvalidConfig(format!(
            "VM '{}' managed disk identity record is not a regular file: {}",
            config.name,
            manifest.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let parent = fs::metadata(disk.parent().ok_or_else(|| {
            VmError::InvalidConfig("managed disk path has no parent".into())
        })?)?;
        if metadata.nlink() != 1
            || metadata.uid() != parent.uid()
            || metadata.mode() & 0o077 != 0
        {
            return Err(VmError::InvalidConfig(format!(
                "VM '{}' managed disk identity record is not private, single-link, and service-owned",
                config.name
            )));
        }
    }

    let mut bytes = Vec::new();
    fs::File::open(&manifest)?
        .take((MAX_MANAGED_DISK_IDENTITY_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_MANAGED_DISK_IDENTITY_BYTES {
        return Err(VmError::InvalidConfig(
            "managed VM disk identity record exceeds the size limit".into(),
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
        VmError::InvalidConfig(format!("invalid managed VM disk identity record: {error}"))
    })?;
    if value
        .as_array()
        .is_some_and(|legacy_record| legacy_record.len() == 2)
    {
        return Err(VmError::InvalidConfig(format!(
            "VM '{}' managed disk identity predates resolved base-image binding; refusing automatic reuse and preserving the disk for manual migration",
            config.name
        )));
    }
    let recorded: ManagedDiskIdentity = serde_json::from_value(value).map_err(|error| {
        VmError::InvalidConfig(format!("invalid managed VM disk identity record: {error}"))
    })?;
    if recorded.version != 1
        || recorded.vm_name != config.name
        || recorded.configured_base_disk_image != config.base_disk_image
        || recorded.resolved_base_disk_image_hex
            != resolved_base_disk_path_identity(resolved_base_image)
    {
        return Err(VmError::InvalidConfig(format!(
            "VM '{}' managed disk identity does not match the configured VM and resolved base image",
            config.name
        )));
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn verify_managed_disk_identity(config: &VmConfig, disk: &Path) -> Result<()> {
    let resolved_base_image = canonical_base_disk_image(config)?;
    verify_managed_disk_identity_for_base(config, disk, &resolved_base_image)
}

#[cfg(not(any(kani, verus)))]
fn write_managed_disk_identity_for_base(
    config: &VmConfig,
    disk: &Path,
    resolved_base_image: &Path,
) -> Result<()> {
    use std::io::Write;

    let manifest = managed_disk_manifest_path(disk);
    let identity = ManagedDiskIdentity {
        version: 1,
        vm_name: config.name.clone(),
        configured_base_disk_image: config.base_disk_image.clone(),
        resolved_base_disk_image_hex: resolved_base_disk_path_identity(resolved_base_image),
    };
    let bytes = serde_json::to_vec(&identity)?;
    if bytes.len() > MAX_MANAGED_DISK_IDENTITY_BYTES {
        return Err(VmError::InvalidConfig(
            "managed VM disk identity record exceeds the size limit".into(),
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&manifest)?;
    let result = file.write_all(&bytes).and_then(|_| file.sync_all());
    if let Err(error) = result {
        drop(file);
        let _ = fs::remove_file(&manifest);
        return Err(error.into());
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn write_managed_disk_identity(config: &VmConfig, disk: &Path) -> Result<()> {
    let resolved_base_image = canonical_base_disk_image(config)?;
    write_managed_disk_identity_for_base(config, disk, &resolved_base_image)
}

#[cfg(not(any(kani, verus)))]
fn ensure_base_disk(config: &VmConfig) -> Result<PathBuf> {
    canonical_base_disk_image(config)
}

#[cfg(not(any(kani, verus)))]
#[cfg(not(any(kani, verus)))]
struct ManagedDiskCloneLock {
    #[cfg(unix)]
    file: fs::File,
}

#[cfg(not(any(kani, verus)))]
impl Drop for ManagedDiskCloneLock {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            unsafe {
                libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
            }
        }
    }
}

#[cfg(not(any(kani, verus)))]
fn lock_managed_disk_clone(path: &Path) -> Result<ManagedDiskCloneLock> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                VmError::InvalidConfig("managed VM disk filename is not valid UTF-8".into())
            })?;
        let lock_path = path.with_file_name(format!(".{file_name}.lock"));
        let mut options = fs::OpenOptions::new();
        options
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        let file = options.open(&lock_path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.nlink() != 1
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.permissions().mode() & 0o077 != 0
        {
            return Err(VmError::InvalidConfig(format!(
                "managed VM disk lock {} must be a private, service-owned regular file",
                lock_path.display()
            )));
        }

        loop {
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0 {
                break;
            }
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error.into());
        }
        Ok(ManagedDiskCloneLock { file })
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(VmError::InvalidConfig(
            "managed VM disk cloning requires the supported Unix host runtime".into(),
        ))
    }
}

#[cfg(not(any(kani, verus)))]
fn reject_orphaned_disk_manifest(path: &Path) -> Result<()> {
    let manifest = managed_disk_manifest_path(path);
    match fs::symlink_metadata(&manifest) {
        Ok(_) => Err(VmError::InvalidConfig(format!(
            "managed VM disk identity record exists without its disk: {}",
            manifest.display()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(not(any(kani, verus)))]
fn create_kvm_disk_clone(config: &VmConfig) -> Result<(PathBuf, bool)> {
    let base_image = ensure_base_disk(config)?;
    let clone = managed_disk_path(config, "qcow2")?;
    ensure_clone_path_safe_for_base(config, &clone, &base_image)?;
    if !clone.exists() {
        reject_unmigrated_legacy_disk(config, "qcow2", &clone)?;
    }
    if clone.exists() {
        if !clone.is_file() {
            return Err(VmError::InvalidConfig(format!(
                "VM '{}' managed disk path is not a regular file: {}",
                config.name,
                clone.display()
            )));
        }
        verify_managed_disk_identity_for_base(config, &clone, &base_image)?;
        return Ok((clone, false));
    }
    reject_orphaned_disk_manifest(&clone)?;

    let args: [&OsStr; 6] = [
        OsStr::new("create"),
        OsStr::new("-f"),
        OsStr::new("qcow2"),
        OsStr::new("-b"),
        base_image.as_os_str(),
        clone.as_os_str(),
    ];
    if let Err(error) =
        run_tool_checked_with_timeout("qemu-img", &args, IMAGE_CLONE_TIMEOUT)
    {
        cleanup_created_disk(&clone, true);
        return Err(error);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(error) = fs::set_permissions(&clone, fs::Permissions::from_mode(0o600)) {
            cleanup_created_disk(&clone, true);
            return Err(error.into());
        }
    }
    if let Err(error) = ensure_clone_path_safe_for_base(config, &clone, &base_image) {
        cleanup_created_disk(&clone, true);
        return Err(error);
    }
    if let Err(error) = write_managed_disk_identity_for_base(config, &clone, &base_image) {
        cleanup_created_disk(&clone, true);
        return Err(error);
    }
    Ok((clone, true))
}

#[cfg(not(any(kani, verus)))]
fn create_virtualbox_disk_clone(config: &VmConfig) -> Result<(PathBuf, bool)> {
    let base_image = ensure_base_disk(config)?;
    let clone = managed_disk_path(config, "vdi")?;
    ensure_clone_path_safe_for_base(config, &clone, &base_image)?;
    if !clone.exists() {
        reject_unmigrated_legacy_disk(config, "vdi", &clone)?;
    }
    if clone.exists() {
        if !clone.is_file() {
            return Err(VmError::InvalidConfig(format!(
                "VM '{}' managed disk path is not a regular file: {}",
                config.name,
                clone.display()
            )));
        }
        verify_managed_disk_identity_for_base(config, &clone, &base_image)?;
        return Ok((clone, false));
    }
    reject_orphaned_disk_manifest(&clone)?;

    let args: [&OsStr; 5] = [
        OsStr::new("clonemedium"),
        base_image.as_os_str(),
        clone.as_os_str(),
        OsStr::new("--format"),
        OsStr::new("VDI"),
    ];
    if let Err(error) =
        run_tool_checked_with_timeout("VBoxManage", &args, IMAGE_CLONE_TIMEOUT)
    {
        cleanup_created_disk(&clone, true);
        return Err(error);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(error) = fs::set_permissions(&clone, fs::Permissions::from_mode(0o600)) {
            cleanup_created_disk(&clone, true);
            return Err(error.into());
        }
    }
    if let Err(error) = ensure_clone_path_safe_for_base(config, &clone, &base_image) {
        cleanup_created_disk(&clone, true);
        return Err(error);
    }
    if let Err(error) = write_managed_disk_identity_for_base(config, &clone, &base_image) {
        cleanup_created_disk(&clone, true);
        return Err(error);
    }
    Ok((clone, true))
}

#[cfg(not(any(kani, verus)))]
#[cfg(not(any(kani, verus)))]
fn cleanup_created_disk(path: &Path, created: bool) {
    if !created {
        return;
    }
    let manifest = managed_disk_manifest_path(path);
    match fs::remove_file(&manifest) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            eprintln!(
                "gitrun-autoscaler: preserving newly created VM disk {} because its identity record {} could not be removed: {error}",
                path.display(),
                manifest.display()
            );
            return;
        }
    }
    let _ = fs::remove_file(path);
}

/// Creates a VM from `config` if it doesn't already exist, using whichever
/// hypervisor `config.hypervisor` names. Idempotent: safe to call on every
/// GitRun startup for every configured VM.
#[cfg(not(any(kani, verus)))]
pub fn ensure_vm(config: &VmConfig) -> Result<()> {
    match config.hypervisor {
        HypervisorKind::Kvm => ensure_vm_kvm(config),
        HypervisorKind::VirtualBox => ensure_vm_virtualbox(config),
    }
}

#[cfg(not(any(kani, verus)))]
fn ensure_vm_kvm(config: &VmConfig) -> Result<()> {
    validate_vm_configs(std::slice::from_ref(config))?;
    if vm_exists(HypervisorKind::Kvm, &config.name)? {
        return Ok(());
    }

    let disk_path = managed_disk_path(config, "qcow2")?;
    let _clone_lock = lock_managed_disk_clone(&disk_path)?;
    // Another worker may have completed VM creation while this worker waited
    // for the per-disk lock. Recheck before attempting registration.
    if vm_exists(HypervisorKind::Kvm, &config.name)? {
        return Ok(());
    }

    let (disk, created_disk) = create_kvm_disk_clone(config)?;
    let xml = format!(
        r#"<domain type='kvm'>
  <name>{name}</name>
  <memory unit='MiB'>{memory_mb}</memory>
  <vcpu>{cpus}</vcpu>
  <os><type arch='x86_64'>hvm</type></os>
  <devices>
    <disk type='file' device='disk'>
      <driver name='qemu' type='qcow2'/>
      <source file='{disk}'/>
      <target dev='vda' bus='virtio'/>
    </disk>
    <interface type='network'>
      <source network='default'/>
      <model type='virtio'/>
    </interface>
    <graphics type='none'/>
  </devices>
</domain>"#,
        name = xml_escape_attr(&config.name),
        memory_mb = config.memory_mb,
        cpus = config.cpus,
        disk = xml_escape_attr(&disk.to_string_lossy()),
    );

    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let tmp_path = std::env::temp_dir().join(format!(
        "gitrun-vm-{}-{}-{}.xml",
        std::process::id(),
        sequence,
        stable_hash(&config.name)
    ));
    let mut file = match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
    {
        Ok(file) => file,
        Err(error) => {
            cleanup_created_disk(&disk, created_disk);
            return Err(error.into());
        }
    };
    use std::io::Write;
    if let Err(error) = file.write_all(xml.as_bytes()).and_then(|_| file.sync_all()) {
        let _ = fs::remove_file(&tmp_path);
        cleanup_created_disk(&disk, created_disk);
        return Err(error.into());
    }
    drop(file);

    let path_str = tmp_path.to_string_lossy().into_owned();
    let result = run_checked(HypervisorKind::Kvm, &["define", &path_str]);
    let _ = fs::remove_file(&tmp_path);

    if let Err(error) = result {
        // A timeout/non-zero exit does not prove that libvirt rejected the
        // definition. Preserve the backing disk unless a fresh query confirms
        // that no VM was created.
        match vm_exists(HypervisorKind::Kvm, &config.name) {
            Ok(false) => cleanup_created_disk(&disk, created_disk),
            Ok(true) => {
                return Err(VmError::Command(format!(
                    "{error}; VM '{}' exists despite the failed define command, so its backing disk was preserved",
                    config.name
                )));
            }
            Err(check_error) => {
                return Err(VmError::Command(format!(
                    "{error}; could not verify VM cleanup ({check_error}), so its backing disk was preserved"
                )));
            }
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn ensure_vm_virtualbox(config: &VmConfig) -> Result<()> {
    validate_vm_configs(std::slice::from_ref(config))?;
    if vm_exists(HypervisorKind::VirtualBox, &config.name)? {
        return Ok(());
    }

    let disk_path = managed_disk_path(config, "vdi")?;
    let _clone_lock = lock_managed_disk_clone(&disk_path)?;
    // Another worker may have completed VM creation while this worker waited
    // for the per-disk lock. Recheck before attempting registration.
    if vm_exists(HypervisorKind::VirtualBox, &config.name)? {
        return Ok(());
    }

    let (disk, created_disk) = create_virtualbox_disk_clone(config)?;
    let mut vm_created = false;
    let result = (|| -> Result<()> {
        run_checked(
            HypervisorKind::VirtualBox,
            &[
                "createvm",
                "--name",
                &config.name,
                "--ostype",
                "Other_64",
                "--register",
            ],
        )?;
        vm_created = true;

        run_checked(
            HypervisorKind::VirtualBox,
            &[
                "modifyvm",
                &config.name,
                "--memory",
                &config.memory_mb.to_string(),
                "--cpus",
                &config.cpus.to_string(),
                "--nic1",
                "nat",
                "--natpf1",
                &format!(
                    "docker,tcp,127.0.0.1,{},,{}",
                    config.docker_port, config.docker_port
                ),
            ],
        )?;

        run_checked(
            HypervisorKind::VirtualBox,
            &[
                "storagectl",
                &config.name,
                "--name",
                "SATA",
                "--add",
                "sata",
                "--controller",
                "IntelAhci",
            ],
        )?;

        let disk_str = disk.to_string_lossy().into_owned();
        run_checked(
            HypervisorKind::VirtualBox,
            &[
                "storageattach",
                &config.name,
                "--storagectl",
                "SATA",
                "--port",
                "0",
                "--type",
                "hdd",
                "--medium",
                &disk_str,
            ],
        )?;

        Ok(())
    })();

    if let Err(error) = result {
        if vm_created {
            let unregister_args = if created_disk {
                vec!["unregistervm", config.name.as_str(), "--delete"]
            } else {
                vec!["unregistervm", config.name.as_str()]
            };
            if let Err(rollback_error) = run_checked(HypervisorKind::VirtualBox, &unregister_args) {
                // Do not remove a disk that a still-registered VM may use.
                return Err(VmError::Command(format!(
                    "{error}; VirtualBox rollback failed ({rollback_error}); backing disk was preserved"
                )));
            }
        }
        cleanup_created_disk(&disk, created_disk);
        return Err(error);
    }

    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn vm_exists(kind: HypervisorKind, name: &str) -> Result<bool> {
    match kind {
        HypervisorKind::Kvm => {
            let output = run_checked(kind, &["list", "--all", "--name"])?;
            Ok(output.lines().any(|line| line.trim() == name))
        }
        HypervisorKind::VirtualBox => {
            let output = run_checked(kind, &["list", "vms"])?;
            Ok(output
                .lines()
                .any(|line| line.starts_with(&format!("\"{name}\""))))
        }
    }
}

#[cfg(not(any(kani, verus)))]
pub fn is_running(kind: HypervisorKind, name: &str) -> Result<bool> {
    match kind {
        HypervisorKind::Kvm => {
            let output = run_checked(kind, &["list", "--name"])?; // running domains only
            Ok(output.lines().any(|line| line.trim() == name))
        }
        HypervisorKind::VirtualBox => {
            let output = run_checked(kind, &["list", "runningvms"])?;
            Ok(output
                .lines()
                .any(|line| line.starts_with(&format!("\"{name}\""))))
        }
    }
}

#[cfg(not(any(kani, verus)))]
pub fn start(kind: HypervisorKind, name: &str) -> Result<()> {
    if is_running(kind, name)? {
        return Ok(());
    }
    match kind {
        HypervisorKind::Kvm => run_checked(kind, &["start", name])?,
        HypervisorKind::VirtualBox => run_checked(kind, &["startvm", name, "--type", "headless"])?,
    };
    Ok(())
}

#[cfg(not(any(kani, verus)))]
pub fn stop(kind: HypervisorKind, name: &str) -> Result<()> {
    if !is_running(kind, name)? {
        return Ok(());
    }
    match kind {
        HypervisorKind::Kvm => run_checked(kind, &["shutdown", name])?,
        HypervisorKind::VirtualBox => run_checked(kind, &["controlvm", name, "acpipowerbutton"])?,
    };
    Ok(())
}

/// Starts a VM, runs the supplied lifecycle closure, then stops it and optionally
/// restores its clean snapshot before the next workload can be admitted.
#[cfg(not(any(kani, verus)))]
pub fn with_vm_lifecycle<F>(
    config: &VmConfig,
    clean_snapshot: Option<&str>,
    workload: F,
) -> Result<()>
where
    F: FnOnce() -> Result<()>,
{
    start(config.hypervisor, &config.name)?;
    let workload_result = workload();
    let stop_result = stop(config.hypervisor, &config.name);

    let rollback_result = match clean_snapshot {
        Some(snapshot) if stop_result.is_ok() => {
            restore_snapshot(config.hypervisor, &config.name, snapshot)
        }
        Some(_) => Err(VmError::Command(
            "cannot restore ephemeral VM snapshot because graceful shutdown failed".into(),
        )),
        None => Ok(()),
    };

    // Reset after both success and failure: a failed workload is precisely
    // the case where stale guest state must not leak into the next job.
    workload_result.and(stop_result).and(rollback_result)
}

/// Forcefully stops a VM that didn't respond to a graceful shutdown request
/// within a reasonable time. Callers should attempt `stop` first and only
/// escalate to this after a timeout.
/// Creates a named VM snapshot. Callers should snapshot a known-good,
/// stopped or quiesced guest according to the hypervisor's guarantees.
#[cfg(not(any(kani, verus)))]
pub fn create_snapshot(kind: HypervisorKind, name: &str, snapshot: &str) -> Result<()> {
    validate_snapshot_name(snapshot)?;
    match kind {
        HypervisorKind::Kvm => {
            run_checked(kind, &["snapshot-create-as", name, snapshot, "--atomic"])?;
        }
        HypervisorKind::VirtualBox => {
            run_checked(kind, &["snapshot", name, "take", snapshot])?;
        }
    }
    Ok(())
}

/// Restores a previously-created snapshot. The caller must own the VM
/// lifecycle and must not restore a VM that has an active runner workload.
#[cfg(not(any(kani, verus)))]
pub fn restore_snapshot(kind: HypervisorKind, name: &str, snapshot: &str) -> Result<()> {
    validate_snapshot_name(snapshot)?;
    match kind {
        HypervisorKind::Kvm => {
            run_checked(kind, &["snapshot-revert", name, "--snapshotname", snapshot])?;
        }
        HypervisorKind::VirtualBox => {
            run_checked(kind, &["snapshot", name, "restore", snapshot])?;
        }
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn validate_snapshot_name(value: &str) -> Result<()> {
    if value.trim().is_empty()
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
        || !snapshot_name_length_is_valid(value.len())
    {
        return Err(VmError::InvalidConfig("invalid snapshot name".into()));
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
pub fn force_stop(kind: HypervisorKind, name: &str) -> Result<()> {
    match kind {
        HypervisorKind::Kvm => run_checked(kind, &["destroy", name])?,
        HypervisorKind::VirtualBox => run_checked(kind, &["controlvm", name, "poweroff"])?,
    };
    Ok(())
}

/// Polls for the VM's guest-reported IP address, used to build the remote
/// Docker host address once the VM is up. KVM requires the guest agent
/// (`qemu-guest-agent`) running inside the guest; VirtualBox requires Guest
/// Additions — both are the standard mechanism for each hypervisor and are
/// not installed by this module (part of preparing `base_disk_image`).
#[cfg(not(any(kani, verus)))]
pub fn wait_for_ip(kind: HypervisorKind, name: &str, timeout: Duration) -> Result<String> {
    let deadline = Instant::now()
        .checked_add(timeout)
        .unwrap_or_else(Instant::now);
    let mut last_error = None;

    loop {
        if Instant::now() >= deadline {
            break;
        }

        let probe = match kind {
            HypervisorKind::Kvm => {
                run_checked(kind, &["domifaddr", name]).map(|output| extract_kvm_ip(&output))
            }
            HypervisorKind::VirtualBox => run_checked(
                kind,
                &[
                    "guestproperty",
                    "get",
                    name,
                    "/VirtualBox/GuestInfo/Net/0/V4/IP",
                ],
            )
            .map(|output| extract_virtualbox_ip(&output)),
        };

        match probe {
            Ok(Some(ip)) if is_usable_guest_ip(&ip) => return Ok(ip),
            Ok(Some(ip)) => {
                last_error = Some(VmError::Command(format!(
                    "VM '{name}' reported an unusable IPv4 address: {ip}"
                )));
            }
            Ok(None) => {}
            Err(error) => last_error = Some(error),
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        thread::sleep(remaining.min(Duration::from_secs(2)));
    }

    match last_error {
        Some(error) => Err(error),
        None => Err(VmError::NoIpAddress(name.to_owned())),
    }
}

/// Parses `virsh domifaddr`'s table output for the first IPv4 address, e.g.:
/// ```text
///  Name       MAC address          Protocol     Address
/// -------------------------------------------------------------------------------
///  vnet0      52:54:00:aa:bb:cc    ipv4         192.168.122.45/24
/// ```
#[cfg(not(any(kani, verus)))]
fn extract_kvm_ip(output: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let cidr = line.split_whitespace().last()?;
        let ip = cidr.split('/').next()?;
        ip.parse::<std::net::Ipv4Addr>().ok().map(|_| ip.to_owned())
    })
}

#[cfg(not(any(kani, verus)))]
fn extract_virtualbox_ip(output: &str) -> Option<String> {
    output
        .strip_prefix("Value: ")
        .map(str::trim)
        .filter(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok())
        .map(str::to_owned)
}

#[cfg(not(any(kani, verus)))]
fn is_usable_guest_ip(ip: &str) -> bool {
    let Ok(ip) = ip.parse::<std::net::Ipv4Addr>() else {
        return false;
    };
    !ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_multicast()
        && !ip.is_link_local()
        && !ip.is_broadcast()
}

/// Builds the Docker endpoint for a VM's Docker daemon.
/// KVM uses the guest IP directly. VirtualBox uses the host-side NAT
/// forwarding rule configured by `ensure_vm_virtualbox`.
#[cfg(not(any(kani, verus)))]
pub fn docker_host_address(kind: HypervisorKind, ip: &str, docker_port: u16) -> String {
    match kind {
        HypervisorKind::Kvm => format!("tcp://{ip}:{docker_port}"),
        HypervisorKind::VirtualBox => format!("tcp://127.0.0.1:{docker_port}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vm_config_rejects_unsupported_windows_workloads() {
        let config = sample_vm("unsupported-windows-vm", "/vms/base.qcow2");
        let cert_dir = PathBuf::from(&config.docker_tls_cert_dir);
        let mut config = config;
        config.is_windows = true;
        let error = validate_vm_configs(&[config]).unwrap_err();
        assert!(error.to_string().contains("Windows is unsupported by GitRun"));
        let _ = std::fs::remove_dir_all(cert_dir);
    }

    #[test]
    fn activation_mode_variants_are_distinct() {
        assert_ne!(
            ActivationMode::Standard,
            ActivationMode::AlwaysOnExperimental
        );
    }

    fn sample_vm(name: &str, disk: &str) -> VmConfig {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_CERT_DIR: AtomicU64 = AtomicU64::new(0);
        let cert_dir = std::env::temp_dir().join(format!(
            "gitrun-vm-test-certs-{}-{}",
            std::process::id(),
            NEXT_CERT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&cert_dir).unwrap();
        for file in ["ca.pem", "cert.pem", "key.pem"] {
            std::fs::write(cert_dir.join(file), "test certificate fixture").unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                cert_dir.join("key.pem"),
                std::fs::Permissions::from_mode(0o600),
            )
            .unwrap();
        }
        VmConfig {
            name: name.to_owned(),
            hypervisor: HypervisorKind::Kvm,
            base_disk_image: disk.to_owned(),
            memory_mb: 4096,
            cpus: 2,
            docker_port: 2376,
            activation: ActivationMode::Standard,
            is_windows: false,
            docker_tls_cert_dir: cert_dir.to_string_lossy().into_owned(),
        }
    }

    fn temp_state_dir(label: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("gitrun-vm-test-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[cfg(unix)]
    #[test]
    fn managed_vm_disks_use_private_service_storage_not_base_image_siblings() {
        use std::os::unix::fs::PermissionsExt;

        let home = temp_state_dir("managed-disk-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        let base_dir = temp_state_dir("managed-disk-base");
        std::fs::create_dir_all(&base_dir).unwrap();
        let base = base_dir.join("windows.qcow2");
        std::fs::write(&base, b"authorized base image").unwrap();
        let config = sample_vm("trusted-vm", base.to_str().unwrap());

        let managed = managed_disk_path_at(&config, "qcow2", &home).unwrap();
        assert_ne!(managed.parent(), base.parent());
        assert_eq!(
            managed.parent().unwrap(),
            home.join(".local/share/gitrun/vm-disks")
        );
        assert_eq!(
            std::fs::metadata(managed.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );

        let _ = std::fs::remove_dir_all(home);
        let _ = std::fs::remove_dir_all(base_dir);
    }

    #[cfg(unix)]
    #[test]
    fn long_vm_names_leave_room_for_identity_record_suffix() {
        use std::os::unix::fs::PermissionsExt;

        let home = temp_state_dir("managed-disk-long-name");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        let name = "long-vm-name-".repeat(40);
        let config = sample_vm(&name, "/vms/base.qcow2");
        let disk = managed_disk_path_at(&config, "qcow2", &home).unwrap();
        let disk_name = disk.file_name().unwrap().to_string_lossy();
        let manifest = managed_disk_manifest_path(&disk);
        let manifest_name = manifest.file_name().unwrap().to_string_lossy();
        assert!(disk_name.len() <= 255);
        assert!(manifest_name.len() <= 255);
        assert!(manifest_name.ends_with(".gitrun.json"));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn root_vm_service_home_falls_back_when_home_is_missing() {
        assert_eq!(
            service_home_directory(None, 0).unwrap(),
            PathBuf::from("/root")
        );
    }

    #[test]
    fn non_root_vm_service_requires_an_absolute_home() {
        assert!(service_home_directory(None, 1000).is_err());
        assert!(service_home_directory(Some(OsString::from("relative")), 1000).is_err());
        assert_eq!(
            service_home_directory(Some(OsString::from("/srv/gitrun")), 1000).unwrap(),
            PathBuf::from("/srv/gitrun")
        );
    }

    #[cfg(unix)]
    #[test]
    fn managed_vm_disk_directory_rejects_non_utf8_home_paths() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        use std::os::unix::fs::PermissionsExt;

        let root = temp_state_dir("vm-non-utf8-home");
        let mut raw = root.as_os_str().as_bytes().to_vec();
        raw.push(0xff);
        let home = PathBuf::from(OsString::from_vec(raw));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(matches!(
            managed_disk_directory_at(&home),
            Err(VmError::InvalidConfig(message)) if message.contains("must be UTF-8")
        ));
        let _ = std::fs::remove_dir_all(home);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn managed_vm_disk_storage_rejects_symlinked_storage_components() {
        use std::os::unix::fs::PermissionsExt;

        let home = temp_state_dir("managed-disk-symlink-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        let outside = temp_state_dir("managed-disk-outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, home.join(".local")).unwrap();

        assert!(matches!(
            managed_disk_directory_at(&home),
            Err(VmError::InvalidConfig(message)) if message.contains("not private and service-owned")
        ));

        let _ = std::fs::remove_dir_all(home);
        let _ = std::fs::remove_dir_all(outside);
    }

    #[cfg(unix)]
    #[test]
    fn managed_vm_disk_identity_binds_vm_name_and_resolved_base_image() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let home = temp_state_dir("managed-disk-identity-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        let base_dir = temp_state_dir("managed-disk-identity-base");
        std::fs::create_dir_all(&base_dir).unwrap();
        let base_a = base_dir.join("base-a.qcow2");
        let base_b = base_dir.join("base-b.qcow2");
        let base_link = base_dir.join("base.qcow2");
        std::fs::write(&base_a, b"authorized base A").unwrap();
        std::fs::write(&base_b, b"authorized base B").unwrap();
        symlink(&base_a, &base_link).unwrap();

        let config = sample_vm("identity-vm", base_link.to_str().unwrap());
        let disk = managed_disk_path_at(&config, "qcow2", &home).unwrap();
        std::fs::write(&disk, b"managed disk").unwrap();
        std::fs::set_permissions(&disk, std::fs::Permissions::from_mode(0o600)).unwrap();
        let resolved_a = canonical_base_disk_image(&config).unwrap();

        assert!(verify_managed_disk_identity_for_base(&config, &disk, &resolved_a).is_err());
        write_managed_disk_identity_for_base(&config, &disk, &resolved_a).unwrap();
        assert!(verify_managed_disk_identity_for_base(&config, &disk, &resolved_a).is_ok());

        let mut different_vm = config.clone();
        different_vm.name = "different-vm".into();
        assert!(verify_managed_disk_identity_for_base(&different_vm, &disk, &resolved_a).is_err());

        let mut different_base = config.clone();
        different_base.base_disk_image.push_str(".replacement");
        assert!(verify_managed_disk_identity_for_base(&different_base, &disk, &resolved_a).is_err());

        std::fs::remove_file(&base_link).unwrap();
        symlink(&base_b, &base_link).unwrap();
        let resolved_b = canonical_base_disk_image(&config).unwrap();
        assert_ne!(resolved_a, resolved_b);
        assert!(verify_managed_disk_identity_for_base(&config, &disk, &resolved_b).is_err());
        assert!(disk.exists(), "a mismatched base identity must preserve the guest disk");

        let _ = std::fs::remove_dir_all(home);
        let _ = std::fs::remove_dir_all(base_dir);
    }

    #[cfg(unix)]
    #[test]
    fn managed_vm_disk_identity_rejects_legacy_records_without_removing_disk() {
        use std::os::unix::fs::PermissionsExt;

        let home = temp_state_dir("legacy-managed-disk-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        let base_dir = temp_state_dir("legacy-managed-disk-base");
        std::fs::create_dir_all(&base_dir).unwrap();
        let base = base_dir.join("base.qcow2");
        std::fs::write(&base, b"base").unwrap();
        let config = sample_vm("legacy-vm", base.to_str().unwrap());
        let disk = managed_disk_path_at(&config, "qcow2", &home).unwrap();
        std::fs::write(&disk, b"guest data").unwrap();
        std::fs::set_permissions(&disk, std::fs::Permissions::from_mode(0o600)).unwrap();
        let manifest = managed_disk_manifest_path(&disk);
        let legacy = serde_json::to_vec(&(config.name.as_str(), config.base_disk_image.as_str()))
            .unwrap();
        std::fs::write(&manifest, legacy).unwrap();
        std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o600)).unwrap();

        let resolved = canonical_base_disk_image(&config).unwrap();
        let error = verify_managed_disk_identity_for_base(&config, &disk, &resolved).unwrap_err();
        assert!(
            error.to_string().contains("predates resolved base-image binding"),
            "unexpected legacy identity error: {error}"
        );
        assert!(disk.exists(), "legacy guest disk must be preserved for manual migration");

        let _ = std::fs::remove_dir_all(home);
        let _ = std::fs::remove_dir_all(base_dir);
    }

    #[cfg(unix)]
    #[test]
    fn run_tool_preserves_non_utf8_path_arguments() {
        use std::os::unix::ffi::OsStringExt;

        let root = temp_state_dir("vm-non-utf8-arguments");
        std::fs::create_dir_all(&root).unwrap();
        let base = root.join(OsString::from_vec(b"base-\xff.qcow2".to_vec()));
        let clone = root.join(OsString::from_vec(b"clone-\xfe.qcow2".to_vec()));
        std::fs::write(&base, b"base").unwrap();
        std::fs::write(&clone, b"clone").unwrap();

        let args: [&OsStr; 5] = [
            OsStr::new("-c"),
            OsStr::new("test -f \"$1\" && test -f \"$2\""),
            OsStr::new("gitrun-vm-path-test"),
            base.as_os_str(),
            clone.as_os_str(),
        ];
        run_tool_checked_with_timeout("/bin/sh", &args, Duration::from_secs(5)).unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn managed_vm_disk_reuse_rejects_group_or_world_writable_files() {
        use std::os::unix::fs::PermissionsExt;

        let home = temp_state_dir("managed-disk-reuse-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        let base_dir = temp_state_dir("managed-disk-reuse-base");
        std::fs::create_dir_all(&base_dir).unwrap();
        let base = base_dir.join("base.qcow2");
        std::fs::write(&base, b"base").unwrap();
        let config = sample_vm("reuse-vm", base.to_str().unwrap());
        let managed = managed_disk_path_at(&config, "qcow2", &home).unwrap();
        std::fs::write(&managed, b"untrusted disk").unwrap();
        std::fs::set_permissions(&managed, std::fs::Permissions::from_mode(0o666)).unwrap();

        assert!(matches!(
            ensure_clone_path_safe(&config, &managed),
            Err(VmError::InvalidConfig(message)) if message.contains("service-owned, non-writable")
        ));

        let _ = std::fs::remove_dir_all(home);
        let _ = std::fs::remove_dir_all(base_dir);
    }

    #[test]
    fn load_vm_configs_on_missing_file_is_an_empty_list_not_an_error() {
        let dir = temp_state_dir("missing");
        assert_eq!(load_vm_configs(&dir).unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_then_load_round_trips_vm_configs() {
        let dir = temp_state_dir("roundtrip");
        let configs = vec![
            sample_vm("vm-runner-1", "/vms/win.qcow2"),
            sample_vm("linux-iso", "/vms/base.qcow2"),
        ];
        save_vm_configs(&dir, &configs).unwrap();
        let loaded = load_vm_configs(&dir).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].name, "vm-runner-1");
        assert_eq!(loaded[1].base_disk_image, "/vms/base.qcow2");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn saved_vm_config_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_state_dir("private-permissions");
        save_vm_configs(&dir, &[sample_vm("private-vm", "/vms/base.qcow2")]).unwrap();
        let mode = std::fs::metadata(dir.join("vm-configs.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_vm_configs_reads_the_exact_json_the_dashboard_writes() {
        // Locks in that this is the SAME file/format the Tauri dashboard's
        // `save_vm_config` command uses (`{state_dir}/vm-configs.json`, a
        // plain JSON array) — this test would catch either side drifting.
        let dir = temp_state_dir("dashboard-format");
        save_vm_configs(&dir, &[sample_vm("a", "/a.qcow2")]).unwrap();
        let raw = std::fs::read_to_string(dir.join("vm-configs.json")).unwrap();
        let parsed: Vec<VmConfig> = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "a");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn legacy_managed_disk_is_detected_before_a_fresh_clone_can_replace_it() {
        let dir = temp_state_dir("legacy-disk-detection");
        std::fs::create_dir_all(&dir).unwrap();
        let base = dir.join("base.qcow2");
        std::fs::write(&base, b"base").unwrap();
        let mut config = sample_vm("legacy-vm", &base.to_string_lossy());
        let legacy = legacy_managed_disk_path(&config, "qcow2");
        std::fs::write(&legacy, b"guest changes").unwrap();
        let managed = dir.join("private").join("legacy-vm.qcow2");

        let error = reject_unmigrated_legacy_disk(&config, "qcow2", &managed).unwrap_err();
        assert!(error.to_string().contains("securely migrate it"));
        assert_eq!(std::fs::read(&legacy).unwrap(), b"guest changes");
        config.name = "different-vm".into();
        assert!(reject_unmigrated_legacy_disk(&config, "qcow2", &managed).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn disk_rollback_preserves_disk_when_identity_record_cannot_be_removed() {
        let dir = temp_state_dir("disk-rollback-sidecar-error");
        std::fs::create_dir_all(&dir).unwrap();
        let disk = dir.join("runner.qcow2");
        std::fs::write(&disk, b"guest data").unwrap();
        std::fs::create_dir(managed_disk_manifest_path(&disk)).unwrap();

        cleanup_created_disk(&disk, true);
        assert!(disk.is_file());
        assert!(managed_disk_manifest_path(&disk).is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_vm_config_looks_up_by_name() {
        let defs = vec![sample_vm("a", "/a.qcow2"), sample_vm("b", "/b.qcow2")];
        assert_eq!(
            find_vm_config(&defs, "b").unwrap().base_disk_image,
            "/b.qcow2"
        );
        assert!(find_vm_config(&defs, "missing").is_none());
    }

    #[test]
    fn docker_host_address_builds_expected_tcp_address() {
        assert_eq!(
            docker_host_address(HypervisorKind::Kvm, "192.168.56.10", 2376),
            "tcp://192.168.56.10:2376"
        );
        assert_eq!(
            docker_host_address(HypervisorKind::VirtualBox, "10.0.2.15", 2376),
            "tcp://127.0.0.1:2376"
        );
    }

    #[test]
    fn hypervisor_choice_probe_does_not_panic() {
        let _ = resolve_hypervisor_choice();
    }

    #[test]
    fn vm_configs_without_docker_tls_credentials_are_rejected() {
        let mut config = sample_vm("missing-tls", "/vms/base.qcow2");
        config.docker_tls_cert_dir.clear();
        assert!(matches!(
            validate_vm_configs(&[config]),
            Err(VmError::InvalidConfig(message)) if message.contains("requires docker_tls_cert_dir")
        ));
    }

    #[test]
    fn vm_configs_reject_docker_tls_paths_with_surrounding_whitespace() {
        let config = sample_vm("padded-tls-path", "/vms/base.qcow2");
        let exact_path = config.docker_tls_cert_dir.clone();

        for padded_path in [
            format!(" {exact_path}"),
            format!("{exact_path} "),
            format!("\t{exact_path}"),
        ] {
            let mut padded = config.clone();
            padded.docker_tls_cert_dir = padded_path;
            assert!(
                matches!(
                    validate_vm_configs(&[padded]),
                    Err(VmError::InvalidConfig(message))
                        if message.contains("must not have surrounding whitespace")
                ),
                "padded credential path must be rejected before file checks"
            );
        }

        let mut exact = config;
        exact.docker_tls_cert_dir = exact_path;
        assert!(validate_vm_configs(&[exact]).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn managed_disk_clone_lock_serializes_workers_for_the_same_destination() {
        let directory = temp_state_dir("managed-disk-clone-lock");
        std::fs::create_dir_all(&directory).unwrap();
        let disk = directory.join("shared.vdi");
        let first = lock_managed_disk_clone(&disk).unwrap();
        let worker_disk = disk.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _second = lock_managed_disk_clone(&worker_disk).unwrap();
            sender.send(()).unwrap();
        });

        assert!(
            receiver
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err(),
            "a second worker acquired the same destination lock concurrently"
        );
        drop(first);
        receiver
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("second worker should proceed after the first releases the lock");
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn vm_configs_reject_names_that_sanitize_to_the_same_managed_disk_path() {
        let first = sample_vm("build vm", "/vms/base.qcow2");
        let second = sample_vm("build_vm", "/vms/base.qcow2");
        assert!(matches!(
            validate_vm_configs(&[first, second]),
            Err(VmError::InvalidConfig(message)) if message.contains("sanitized managed disk path")
        ));
    }

    #[test]
    fn invalid_vm_configs_are_rejected() {
        let mut config = sample_vm("valid", "/vms/base.qcow2");
        config.cpus = 0;
        assert!(matches!(
            validate_vm_configs(&[config]),
            Err(VmError::InvalidConfig(_))
        ));

        let config = sample_vm("bad/name", "/vms/base.qcow2");
        assert!(matches!(
            validate_vm_configs(&[config]),
            Err(VmError::InvalidConfig(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn vm_rejects_group_or_world_readable_docker_private_key() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_state_dir("tls-key-permissions");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["ca.pem", "cert.pem", "key.pem"] {
            std::fs::write(dir.join(name), "test").unwrap();
        }
        std::fs::set_permissions(dir.join("key.pem"), std::fs::Permissions::from_mode(0o644))
            .unwrap();

        let mut config = sample_vm("vm-runner", "/vms/base.qcow2");
        config.docker_tls_cert_dir = dir.to_string_lossy().into_owned();
        assert!(matches!(
            validate_vm_configs(&[config.clone()]),
            Err(VmError::InvalidConfig(message)) if message.contains("private key")
        ));

        std::fs::set_permissions(dir.join("key.pem"), std::fs::Permissions::from_mode(0o600))
            .unwrap();
        assert!(validate_vm_configs(&[config]).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsupported_ephemeral_activation_modes_fail_closed() {
        for activation in [
            ActivationMode::EphemeralSnapshotRollback,
            ActivationMode::EphemeralVm,
        ] {
            let mut config = sample_vm("runner", "/vms/base.qcow2");
            config.activation = activation;
            assert!(
                matches!(
                    validate_vm_configs(&[config]),
                    Err(VmError::InvalidConfig(_))
                ),
                "activation mode {activation:?} must not silently run as a persistent VM"
            );
        }
    }

    #[test]
    fn duplicate_names_and_virtualbox_ports_are_rejected() {
        let mut first = sample_vm("Runner", "/vms/a.qcow2");
        first.hypervisor = HypervisorKind::VirtualBox;
        let mut second = sample_vm("runner", "/vms/b.qcow2");
        second.hypervisor = HypervisorKind::VirtualBox;
        assert!(matches!(
            validate_vm_configs(&[first.clone(), second]),
            Err(VmError::InvalidConfig(_))
        ));

        let mut third = sample_vm("runner-b", "/vms/b.qcow2");
        third.hypervisor = HypervisorKind::VirtualBox;
        assert!(matches!(
            validate_vm_configs(&[first, third]),
            Err(VmError::InvalidConfig(_))
        ));
    }

    #[test]
    fn xml_attribute_values_are_escaped() {
        assert_eq!(
            xml_escape_attr("disk'&\"< >"),
            "disk&apos;&amp;&quot;&lt; &gt;"
        );
    }

    #[test]
    fn guest_ip_validation_rejects_host_local_addresses() {
        assert!(!is_usable_guest_ip("127.0.0.1"));
        assert!(!is_usable_guest_ip("0.0.0.0"));
        assert!(!is_usable_guest_ip("224.0.0.1"));
        assert!(is_usable_guest_ip("192.168.122.45"));
    }

    #[test]
    fn extract_kvm_ip_parses_domifaddr_table() {
        let sample = " Name       MAC address          Protocol     Address\n-------------------------------------------------------------------------------\n vnet0      52:54:00:aa:bb:cc    ipv4         192.168.122.45/24\n";
        assert_eq!(extract_kvm_ip(sample), Some("192.168.122.45".to_owned()));
    }

    #[test]
    fn extract_virtualbox_ip_parses_guest_property() {
        assert_eq!(
            extract_virtualbox_ip("Value: 10.0.2.15\n"),
            Some("10.0.2.15".to_owned())
        );
        assert_eq!(extract_virtualbox_ip("No value set!"), None);
    }

    #[test]
    fn extract_kvm_ip_returns_none_for_empty_output() {
        assert_eq!(extract_kvm_ip(""), None);
        assert_eq!(extract_kvm_ip(" Name  MAC  Protocol  Address\n---\n"), None);
    }

    #[test]
    fn install_instructions_are_nonempty_for_both_kinds() {
        assert!(!install_instructions(HypervisorKind::Kvm).is_empty());
        assert!(!install_instructions(HypervisorKind::VirtualBox).is_empty());
    }
}

#[cfg(kani)]
mod kani_verification {
    use super::{snapshot_name_length_is_valid, vm_name_shape_is_valid};

    #[kani::proof]
    fn vm_name_shape_is_fail_closed_for_all_boolean_inputs() {
        let nonempty: bool = kani::any();
        let already_trimmed: bool = kani::any();
        let has_control: bool = kani::any();
        let has_path_separator: bool = kani::any();
        assert_eq!(
            vm_name_shape_is_valid(nonempty, already_trimmed, has_control, has_path_separator),
            nonempty && already_trimmed && !has_control && !has_path_separator
        );
    }

    #[kani::proof]
    fn snapshot_name_length_is_bounded_for_all_usize_values() {
        let length: usize = kani::any();
        assert_eq!(
            snapshot_name_length_is_valid(length),
            length > 0 && length <= 128
        );
    }
}

#[cfg(verus)]
mod verus_verification {
    use super::{snapshot_name_length_is_valid, vm_name_shape_is_valid};
    use vstd::prelude::*;

    verus! {
        proof fn vm_name_shape_is_fail_closed_for_all_boolean_inputs(
            nonempty: bool,
            already_trimmed: bool,
            has_control: bool,
            has_path_separator: bool,
        )
            ensures
                vm_name_shape_is_valid(nonempty, already_trimmed, has_control, has_path_separator)
                    == (nonempty && already_trimmed && !has_control && !has_path_separator),
        {
        }

        proof fn snapshot_name_length_is_bounded_for_all_usize_values(length: usize)
            ensures
                snapshot_name_length_is_valid(length) == (length > 0 && length <= 128),
        {
        }
    }
}

#[cfg(kani)]
fn main() {}

#[cfg(verus)]
fn main() {}
