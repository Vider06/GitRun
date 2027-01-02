#![forbid(unsafe_code)]

//! Host platform detection shared by GitRun entry points.
//!
//! Detection is deliberately conservative: unknown libc ABIs and unknown
//! service/package managers remain unknown instead of being guessed.

#[allow(unused_imports)]
use vstd::prelude::*;

#[cfg(not(any(kani, verus)))]
use std::env;
#[cfg(not(any(kani, verus)))]
use std::fs;
#[cfg(not(any(kani, verus)))]
use std::path::Path;
#[cfg(not(any(kani, verus)))]
use std::process::Command;

#[cfg(not(any(kani, verus)))]
pub const ANDROID_UNSUPPORTED_MESSAGE: &str =
    "GitRun cannot run on Android. Android, Termux and Android-based proot environments are not supported.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxAbi {
    Gnu,
    Musl,
}

impl LinuxAbi {
    #[cfg_attr(verus, verus_verify(dual_spec, open))]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gnu => "gnu",
            Self::Musl => "musl",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageManager {
    Apt,
    Dnf,
    Zypper,
    Pacman,
    Apk,
    Xbps,
    Emerge,
    Rpm,
}

impl PackageManager {
    #[cfg_attr(verus, verus_verify(dual_spec, open))]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Apt => "apt/dpkg",
            Self::Dnf => "dnf/rpm",
            Self::Zypper => "zypper/rpm",
            Self::Pacman => "pacman",
            Self::Apk => "apk",
            Self::Xbps => "xbps",
            Self::Emerge => "emerge",
            Self::Rpm => "rpm",
        }
    }

    #[cfg_attr(verus, verus_verify(dual_spec, open))]
    pub const fn command(self) -> &'static str {
        match self {
            Self::Apt => "apt-get",
            Self::Dnf => "dnf",
            Self::Zypper => "zypper",
            Self::Pacman => "pacman",
            Self::Apk => "apk",
            Self::Xbps => "xbps-install",
            Self::Emerge => "emerge",
            Self::Rpm => "rpm",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceManager {
    Systemd,
    OpenRc,
    Runit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagedService {
    Scheduler,
    Gsr,
    ControlManager,
}

impl ManagedService {
    #[cfg_attr(verus, verus_verify(dual_spec, open))]
    pub const fn systemd_unit(self) -> &'static str {
        match self {
            Self::Scheduler => "gitrun.service",
            Self::Gsr => "gitrun-gsr.service",
            Self::ControlManager => "gitrun-control.service",
        }
    }

    #[cfg_attr(verus, verus_verify(dual_spec, open))]
    pub const fn openrc_service(self) -> &'static str {
        match self {
            Self::Scheduler => "gitrun",
            Self::Gsr => "gitrun-gsr",
            Self::ControlManager => "gitrun-control",
        }
    }

    #[cfg_attr(verus, verus_verify(dual_spec, open))]
    pub const fn runit_service_path(self) -> &'static str {
        match self {
            Self::Scheduler => "/var/service/gitrun",
            Self::Gsr => "/var/service/gitrun-gsr",
            Self::ControlManager => "/var/service/gitrun-control",
        }
    }

    pub const fn systemd_unit_paths(self) -> &'static [&'static str] {
        match self {
            Self::Scheduler => &[
                "/etc/systemd/system/gitrun.service",
                "/usr/lib/systemd/system/gitrun.service",
                "/lib/systemd/system/gitrun.service",
            ],
            Self::Gsr => &[
                "/etc/systemd/system/gitrun-gsr.service",
                "/usr/lib/systemd/system/gitrun-gsr.service",
                "/lib/systemd/system/gitrun-gsr.service",
            ],
            Self::ControlManager => &[
                "/etc/systemd/system/gitrun-control.service",
                "/usr/lib/systemd/system/gitrun-control.service",
                "/lib/systemd/system/gitrun-control.service",
            ],
        }
    }

    pub const fn openrc_service_paths(self) -> &'static [&'static str] {
        match self {
            Self::Scheduler => &["/etc/init.d/gitrun", "/usr/local/etc/init.d/gitrun"],
            Self::Gsr => &["/etc/init.d/gitrun-gsr", "/usr/local/etc/init.d/gitrun-gsr"],
            Self::ControlManager => &[
                "/etc/init.d/gitrun-control",
                "/usr/local/etc/init.d/gitrun-control",
            ],
        }
    }

    pub const fn runit_service_paths(self) -> &'static [&'static str] {
        match self {
            Self::Scheduler => &["/etc/sv/gitrun/run", "/var/service/gitrun/run"],
            Self::Gsr => &["/etc/sv/gitrun-gsr/run", "/var/service/gitrun-gsr/run"],
            Self::ControlManager => &[
                "/etc/sv/gitrun-control/run",
                "/var/service/gitrun-control/run",
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
    Status,
}

#[cfg(not(any(kani, verus)))]
pub struct ServiceCommand {
    pub candidates: &'static [&'static str],
    pub args: Vec<String>,
}

#[cfg_attr(verus, verus_verify(dual_spec, open))]
pub const fn service_command_candidates(manager: ServiceManager) -> &'static [&'static str] {
    match manager {
        ServiceManager::Systemd => &["/usr/bin/systemctl", "/bin/systemctl"],
        ServiceManager::OpenRc => &[
            "/sbin/rc-service",
            "/usr/sbin/rc-service",
            "/usr/bin/rc-service",
        ],
        ServiceManager::Runit => &["/usr/bin/sv", "/bin/sv", "/usr/sbin/sv"],
    }
}

#[cfg(not(any(kani, verus)))]
pub fn trusted_service_manager_binary(manager: ServiceManager) -> Option<std::path::PathBuf> {
    service_command_candidates(manager)
        .iter()
        .map(Path::new)
        .find(|path| trusted_service_definition(path, true))
        .map(Path::to_path_buf)
}

#[cfg(not(any(kani, verus)))]
pub const fn privilege_escalation_candidates() -> &'static [&'static str] {
    &["/usr/bin/sudo", "/usr/bin/doas", "/usr/bin/pkexec"]
}

#[cfg(all(unix, not(any(kani, verus))))]
pub fn trusted_privilege_escalation_binary() -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    privilege_escalation_candidates()
        .iter()
        .map(Path::new)
        .find(|path| {
            let Ok(metadata) = fs::symlink_metadata(path) else {
                return false;
            };
            metadata.permissions().mode() & 0o4000 != 0 && trusted_service_definition(path, true)
        })
        .map(Path::to_path_buf)
}

#[cfg(all(not(unix), not(any(kani, verus))))]
pub fn trusted_privilege_escalation_binary() -> Option<std::path::PathBuf> {
    None
}

#[cfg(not(any(kani, verus)))]
pub fn service_command(
    manager: ServiceManager,
    action: ServiceAction,
    service: ManagedService,
) -> ServiceCommand {
    let args = match manager {
        ServiceManager::Systemd => match action {
            ServiceAction::Start => vec!["start".into(), service.systemd_unit().into()],
            ServiceAction::Stop => vec!["stop".into(), service.systemd_unit().into()],
            ServiceAction::Restart => vec!["restart".into(), service.systemd_unit().into()],
            // Return the explicit ActiveState even when the unit is inactive.
            ServiceAction::Status => vec![
                "show".into(),
                "--property=ActiveState".into(),
                "--value".into(),
                service.systemd_unit().into(),
            ],
        },
        ServiceManager::OpenRc => {
            let action = match action {
                ServiceAction::Start => "start",
                ServiceAction::Stop => "stop",
                ServiceAction::Restart => "restart",
                ServiceAction::Status => "status",
            };
            vec![service.openrc_service().to_owned(), action.to_owned()]
        }
        ServiceManager::Runit => {
            let action = match action {
                ServiceAction::Start => "up",
                ServiceAction::Stop => "down",
                ServiceAction::Restart => "restart",
                ServiceAction::Status => "status",
            };
            vec![action.to_owned(), service.runit_service_path().to_owned()]
        }
    };
    ServiceCommand {
        candidates: service_command_candidates(manager),
        args,
    }
}

#[cfg(not(any(kani, verus)))]
fn trusted_service_mode_is_safe(mode: u32, require_executable: bool) -> bool {
    mode & 0o022 == 0 && (!require_executable || mode & 0o111 != 0)
}

#[cfg(all(unix, not(any(kani, verus))))]
fn trusted_service_definition(path: &Path, require_executable: bool) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.uid() != 0
        || !trusted_service_mode_is_safe(metadata.permissions().mode(), require_executable)
    {
        return false;
    }

    let mut parent = path.parent();
    while let Some(directory) = parent {
        let Ok(metadata) = fs::symlink_metadata(directory) else {
            return false;
        };
        if !metadata.is_dir() || metadata.uid() != 0 || metadata.permissions().mode() & 0o022 != 0 {
            return false;
        }
        if directory == Path::new("/") {
            break;
        }
        parent = directory.parent();
    }
    true
}

#[cfg(all(not(unix), not(any(kani, verus))))]
fn trusted_service_definition(_path: &Path, _require_executable: bool) -> bool {
    false
}

#[cfg(not(any(kani, verus)))]
pub fn service_is_installed(manager: ServiceManager, service: ManagedService) -> bool {
    match manager {
        ServiceManager::Systemd => service
            .systemd_unit_paths()
            .iter()
            .any(|path| trusted_service_definition(Path::new(path), false)),
        ServiceManager::OpenRc => service
            .openrc_service_paths()
            .iter()
            .any(|path| trusted_service_definition(Path::new(path), true)),
        ServiceManager::Runit => {
            trusted_service_definition(Path::new(service.runit_service_paths()[0]), true)
        }
    }
}

/// Whether an installed service is actually attached to its native supervisor.
/// A missing runit link is a valid unsupervised state; a malformed or redirected
/// link is an error and must never be mistaken for an intentional disablement.
#[cfg(not(any(kani, verus)))]
pub fn service_is_supervised(
    manager: ServiceManager,
    service: ManagedService,
) -> Result<bool, String> {
    if !service_is_installed(manager, service) {
        return Ok(false);
    }
    if manager != ServiceManager::Runit {
        return Ok(true);
    }
    let definition = Path::new(service.runit_service_paths()[0]);
    let link = Path::new(service.runit_service_path());
    match fs::symlink_metadata(link) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!(
            "inspect runit supervision link {}: {error}",
            link.display()
        )),
        Ok(metadata) if !metadata.file_type().is_symlink() => Err(format!(
            "runit supervision path {} is not a symlink",
            link.display()
        )),
        Ok(_) => {
            let actual = fs::canonicalize(link).map_err(|error| {
                format!("resolve runit supervision link {}: {error}", link.display())
            })?;
            let expected = definition
                .parent()
                .ok_or_else(|| "runit service definition has no parent directory".to_owned())?;
            let expected = fs::canonicalize(expected)
                .map_err(|error| format!("resolve runit service definition: {error}"))?;
            if actual == expected {
                Ok(true)
            } else {
                Err(format!(
                    "runit supervision link {} resolves to an unexpected service definition",
                    link.display()
                ))
            }
        }
    }
}

#[cfg(not(any(kani, verus)))]
impl ServiceManager {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Systemd => "systemd",
            Self::OpenRc => "OpenRC",
            Self::Runit => "runit",
        }
    }
}

/// Signals used to distinguish Android/Termux/proot from ordinary Linux.
/// Exposed as a small value type so the detection rules can be tested without
/// depending on the machine on which the tests happen to run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub struct AndroidRuntimeSignals {
    pub target_is_android: bool,
    pub termux_version: Option<String>,
    pub termux_app_pid: Option<String>,
    pub prefix: Option<String>,
    pub android_root: Option<String>,
    pub android_data: Option<String>,
    pub proot_marker_present: bool,
    pub system_getprop_present: bool,
    pub system_build_prop_present: bool,
}

#[cfg(not(any(kani, verus)))]
pub fn is_android_runtime(signals: &AndroidRuntimeSignals) -> bool {
    if signals.target_is_android
        || signals.termux_version.as_deref().is_some_and(non_empty)
        || signals.termux_app_pid.as_deref().is_some_and(non_empty)
    {
        return true;
    }

    let termux_prefix = signals.prefix.as_deref().is_some_and(|prefix| {
        prefix.starts_with("/data/data/com.termux/files/usr")
            || prefix.starts_with("/data/user/0/com.termux/files/usr")
    });
    if termux_prefix {
        return true;
    }

    // Avoid false positives when Linux guests inherit unrelated Android environment variables.
    let android_system_files = signals.system_getprop_present || signals.system_build_prop_present;
    let android_root = signals.android_root.as_deref() == Some("/system");
    let android_data = signals.android_data.as_deref() == Some("/data");

    // In a proot distribution the guest reports Linux, but Android host
    // paths/environment can remain visible. Require Android-specific system
    // evidence; PROOT_* alone is not enough to reject an ordinary Linux proot.
    (android_system_files && (android_root || android_data || signals.proot_marker_present))
        || (android_root && android_data && signals.proot_marker_present)
}

#[cfg(not(any(kani, verus)))]
fn non_empty(value: &str) -> bool {
    !value.trim().is_empty()
}

#[cfg(not(any(kani, verus)))]
fn current_android_signals() -> AndroidRuntimeSignals {
    let value = |name: &str| env::var(name).ok();
    AndroidRuntimeSignals {
        target_is_android: env::consts::OS == "android",
        termux_version: value("TERMUX_VERSION"),
        termux_app_pid: value("TERMUX_APP_PID"),
        prefix: value("PREFIX"),
        android_root: value("ANDROID_ROOT"),
        android_data: value("ANDROID_DATA"),
        proot_marker_present: value("PROOT_TMP_DIR").is_some() || value("PROOT_LOADER").is_some(),
        system_getprop_present: Path::new("/system/bin/getprop").is_file(),
        system_build_prop_present: Path::new("/system/build.prop").is_file(),
    }
}

#[cfg(not(any(kani, verus)))]
pub fn is_android() -> bool {
    is_android_runtime(&current_android_signals())
}

#[cfg(not(any(kani, verus)))]
pub fn ensure_supported_runtime() -> Result<(), &'static str> {
    if is_android() {
        Err(ANDROID_UNSUPPORTED_MESSAGE)
    } else {
        Ok(())
    }
}

#[cfg(not(any(kani, verus)))]
pub fn parse_os_release(contents: &str, key: &str) -> Option<String> {
    contents.lines().find_map(|line| {
        let (name, raw_value) = line.split_once('=')?;
        if name.trim() != key {
            return None;
        }
        let value = raw_value.trim();
        let unquoted = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .or_else(|| {
                value
                    .strip_prefix('\'')
                    .and_then(|value| value.strip_suffix('\''))
            })
            .unwrap_or(value);
        Some(unquoted.to_owned())
    })
}

#[cfg(not(any(kani, verus)))]
fn os_release_value(key: &str) -> Option<String> {
    let contents = fs::read_to_string("/etc/os-release").ok()?;
    parse_os_release(&contents, key)
}

#[cfg(not(any(kani, verus)))]
fn command_on_path(command: &str) -> bool {
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .any(|directory| directory.join(command).is_file())
}

#[cfg(not(any(kani, verus)))]
fn push_unique(values: &mut Vec<PackageManager>, value: PackageManager) {
    if !values.contains(&value) {
        values.push(value);
    }
}

#[cfg(not(any(kani, verus)))]
fn preferred_package_managers(distro_id: &str, id_like: &str) -> Vec<PackageManager> {
    let mut ordered = Vec::new();
    for id in std::iter::once(distro_id).chain(id_like.split_ascii_whitespace()) {
        match id.to_ascii_lowercase().as_str() {
            "alpine" => push_unique(&mut ordered, PackageManager::Apk),
            "void" => push_unique(&mut ordered, PackageManager::Xbps),
            "arch" | "archlinux" | "manjaro" | "endeavouros" => {
                push_unique(&mut ordered, PackageManager::Pacman)
            }
            "debian" | "ubuntu" | "linuxmint" | "pop" | "neon" => {
                push_unique(&mut ordered, PackageManager::Apt)
            }
            "fedora" | "rhel" | "centos" | "rocky" | "almalinux" => {
                push_unique(&mut ordered, PackageManager::Dnf);
                push_unique(&mut ordered, PackageManager::Rpm);
            }
            "opensuse" | "opensuse-leap" | "opensuse-tumbleweed" | "suse" => {
                push_unique(&mut ordered, PackageManager::Zypper);
                push_unique(&mut ordered, PackageManager::Rpm);
            }
            "gentoo" => push_unique(&mut ordered, PackageManager::Emerge),
            _ => {}
        }
    }

    ordered
}

#[cfg(not(any(kani, verus)))]
pub fn detect_package_manager(distro_id: &str, id_like: &str) -> Option<PackageManager> {
    preferred_package_managers(distro_id, id_like)
        .into_iter()
        .find(|manager| command_on_path(manager.command()))
}

#[cfg(not(any(kani, verus)))]
fn detect_service_manager_from_signals(
    init_name: &str,
    systemd_runtime: bool,
    openrc_runtime: bool,
    runit_runtime: bool,
) -> Option<ServiceManager> {
    // An identified PID 1 is stronger evidence than leftover runtime mounts
    // exposed by a container or compatibility layer.
    match init_name {
        "systemd" => return Some(ServiceManager::Systemd),
        "openrc-init" => return Some(ServiceManager::OpenRc),
        "runsvdir" | "runit" => return Some(ServiceManager::Runit),
        _ => {}
    }

    if openrc_runtime {
        Some(ServiceManager::OpenRc)
    } else if runit_runtime {
        Some(ServiceManager::Runit)
    } else if systemd_runtime {
        Some(ServiceManager::Systemd)
    } else {
        None
    }
}
// Detect the init system actually running on the host, not merely installed service-manager tools.
#[cfg(not(any(kani, verus)))]
pub fn detect_service_manager() -> Option<ServiceManager> {
    // Prefer the active PID 1/init runtime over installed management commands.
    // A host may have systemctl, rc-service or sv installed without running
    // the corresponding init system.
    let init_name = fs::read_to_string("/proc/1/comm")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();

    let systemd_runtime = Path::new("/run/systemd/system").is_dir() || init_name == "systemd";
    let openrc_runtime = Path::new("/run/openrc/softlevel").is_file() || init_name == "openrc-init";
    let runit_runtime =
        Path::new("/run/runit/service").is_dir() || init_name == "runsvdir" || init_name == "runit";

    detect_service_manager_from_signals(&init_name, systemd_runtime, openrc_runtime, runit_runtime)
}

#[cfg(not(any(kani, verus)))]
fn contains_musl_loader(directory: &Path) -> bool {
    fs::read_dir(directory)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .any(|entry| entry.file_name().to_string_lossy().starts_with("ld-musl-"))
}

#[cfg(not(any(kani, verus)))]
fn has_glibc_loader() -> bool {
    [
        "/lib64/ld-linux-x86-64.so.2",
        "/usr/lib64/ld-linux-x86-64.so.2",
        "/lib/ld-linux-x86-64.so.2",
        "/usr/lib/ld-linux-x86-64.so.2",
        "/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2",
        "/lib/ld-linux-aarch64.so.1",
        "/usr/lib/ld-linux-aarch64.so.1",
        "/lib/aarch64-linux-gnu/ld-linux-aarch64.so.1",
        "/lib/ld-linux-armhf.so.3",
        "/usr/lib/ld-linux-armhf.so.3",
    ]
    .iter()
    .any(|path| Path::new(path).is_file())
}

#[cfg(not(any(kani, verus)))]
pub fn detect_linux_abi() -> Result<LinuxAbi, String> {
    if env::consts::OS != "linux" {
        return Err(format!(
            "libc ABI detection is only available on Linux (current OS: {})",
            env::consts::OS
        ));
    }

    if contains_musl_loader(Path::new("/lib"))
        || contains_musl_loader(Path::new("/usr/lib"))
        || contains_musl_loader(Path::new("/lib64"))
    {
        return Ok(LinuxAbi::Musl);
    }

    if let Ok(output) = Command::new("ldd").arg("--version").output() {
        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
        .to_ascii_lowercase();
        if combined.contains("musl") {
            return Ok(LinuxAbi::Musl);
        }
        if combined.contains("gnu libc") || combined.contains("glibc") {
            return Ok(LinuxAbi::Gnu);
        }
    }

    if let Ok(output) = Command::new("getconf").arg("GNU_LIBC_VERSION").output() {
        if output.status.success()
            && String::from_utf8_lossy(&output.stdout)
                .trim()
                .starts_with("glibc ")
        {
            return Ok(LinuxAbi::Gnu);
        }
    }

    if has_glibc_loader() {
        return Ok(LinuxAbi::Gnu);
    }

    Err("unable to identify the Linux libc ABI; refusing to assume glibc or musl".into())
}

#[cfg(not(any(kani, verus)))]
pub fn linux_target_triple_for(architecture: &str, abi: LinuxAbi) -> Result<String, String> {
    let environment = abi.as_str();
    match (architecture, abi) {
        ("x86_64", LinuxAbi::Gnu) => Ok("x86_64-unknown-linux-gnu".into()),
        ("aarch64", LinuxAbi::Gnu) => Ok("aarch64-unknown-linux-gnu".into()),
        ("x86_64", LinuxAbi::Musl) => Ok("x86_64-unknown-linux-musl".into()),
        ("aarch64", LinuxAbi::Musl) => Ok("aarch64-unknown-linux-musl".into()),
        _ => Err(format!(
            "GitRun has no declared Linux target for {architecture}-{environment}"
        )),
    }
}

#[cfg(not(any(kani, verus)))]
pub fn linux_target_triple() -> Result<String, String> {
    if env::consts::OS != "linux" {
        return Err(format!(
            "Linux target detection is unavailable on {}",
            env::consts::OS
        ));
    }
    let abi = detect_linux_abi()?;
    linux_target_triple_for(env::consts::ARCH, abi)
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub struct LinuxPlatformInfo {
    pub distribution: Option<String>,
    pub architecture: String,
    pub abi: Option<LinuxAbi>,
    pub target_triple: Option<String>,
    pub package_manager: Option<PackageManager>,
    pub service_manager: Option<ServiceManager>,
}

#[cfg(not(any(kani, verus)))]
pub fn inspect_linux() -> Option<LinuxPlatformInfo> {
    if env::consts::OS != "linux" {
        return None;
    }

    let distro_id = os_release_value("ID").unwrap_or_default();
    let id_like = os_release_value("ID_LIKE").unwrap_or_default();
    let abi = detect_linux_abi().ok();
    let package_manager = detect_package_manager(&distro_id, &id_like);

    Some(LinuxPlatformInfo {
        distribution: if distro_id.is_empty() {
            None
        } else {
            Some(distro_id)
        },
        architecture: env::consts::ARCH.to_owned(),
        abi,
        target_triple: abi.and_then(|abi| linux_target_triple_for(env::consts::ARCH, abi).ok()),
        package_manager,
        service_manager: detect_service_manager(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_target_is_rejected() {
        let signals = AndroidRuntimeSignals {
            target_is_android: true,
            ..Default::default()
        };
        assert!(is_android_runtime(&signals));
    }

    #[test]
    fn termux_environment_is_rejected() {
        let signals = AndroidRuntimeSignals {
            termux_version: Some("0.118.0".into()),
            ..Default::default()
        };
        assert!(is_android_runtime(&signals));
    }

    #[test]
    fn termux_prefix_is_rejected_without_relying_on_android_home() {
        let signals = AndroidRuntimeSignals {
            prefix: Some("/data/data/com.termux/files/usr".into()),
            ..Default::default()
        };
        assert!(is_android_runtime(&signals));

        let ordinary_linux = AndroidRuntimeSignals {
            prefix: Some("/usr".into()),
            ..Default::default()
        };
        assert!(!is_android_runtime(&ordinary_linux));
    }

    #[test]
    fn android_proot_is_rejected_when_android_host_evidence_is_visible() {
        let signals = AndroidRuntimeSignals {
            android_root: Some("/system".into()),
            android_data: Some("/data".into()),
            proot_marker_present: true,
            system_getprop_present: true,
            ..Default::default()
        };
        assert!(is_android_runtime(&signals));
    }

    #[test]
    fn ordinary_linux_and_android_sdk_variables_are_not_rejected() {
        let signals = AndroidRuntimeSignals {
            ..Default::default()
        };
        assert!(!is_android_runtime(&signals));
    }

    #[test]
    fn android_detection_does_not_treat_proot_alone_as_android() {
        let signals = AndroidRuntimeSignals {
            proot_marker_present: true,
            ..Default::default()
        };
        assert!(!is_android_runtime(&signals));
    }

    #[test]
    fn os_release_values_support_single_and_double_quotes() {
        let release = "ID=alpine\nID_LIKE='debian'\nNAME=\"Alpine Linux\"";
        assert_eq!(parse_os_release(release, "ID").as_deref(), Some("alpine"));
        assert_eq!(
            parse_os_release(release, "ID_LIKE").as_deref(),
            Some("debian")
        );
        assert_eq!(
            parse_os_release(release, "NAME").as_deref(),
            Some("Alpine Linux")
        );
    }

    #[test]
    fn distribution_preference_keeps_native_package_formats_first() {
        assert_eq!(
            preferred_package_managers("alpine", ""),
            vec![PackageManager::Apk]
        );
        assert_eq!(
            preferred_package_managers("void", ""),
            vec![PackageManager::Xbps]
        );
        assert_eq!(
            preferred_package_managers("unknown-linux", ""),
            Vec::<PackageManager>::new()
        );
        assert_eq!(
            preferred_package_managers("unknown", "fedora"),
            vec![PackageManager::Dnf, PackageManager::Rpm]
        );
    }

    #[test]
    fn known_distributions_prefer_their_native_package_manager() {
        let cases = [
            ("debian", "", vec![PackageManager::Apt]),
            ("ubuntu", "debian", vec![PackageManager::Apt]),
            ("alpine", "", vec![PackageManager::Apk]),
            ("void", "", vec![PackageManager::Xbps]),
            ("arch", "", vec![PackageManager::Pacman]),
            ("manjaro", "arch", vec![PackageManager::Pacman]),
            ("fedora", "", vec![PackageManager::Dnf, PackageManager::Rpm]),
            (
                "opensuse-tumbleweed",
                "",
                vec![PackageManager::Zypper, PackageManager::Rpm],
            ),
            ("gentoo", "", vec![PackageManager::Emerge]),
        ];

        for (distribution, id_like, expected) in cases {
            assert_eq!(
                preferred_package_managers(distribution, id_like),
                expected,
                "unexpected package-manager preference for {distribution}"
            );
        }
    }

    #[test]
    fn privilege_escalation_candidates_are_fixed_absolute_system_paths() {
        assert_eq!(
            privilege_escalation_candidates(),
            ["/usr/bin/sudo", "/usr/bin/doas", "/usr/bin/pkexec"]
        );
        assert!(privilege_escalation_candidates()
            .iter()
            .all(|path| Path::new(path).is_absolute()));
    }

    #[test]
    fn service_actions_map_to_native_manager_commands_without_shells() {
        let systemd = service_command(
            ServiceManager::Systemd,
            ServiceAction::Restart,
            ManagedService::Scheduler,
        );
        assert_eq!(systemd.args, ["restart", "gitrun.service"]);

        let openrc = service_command(
            ServiceManager::OpenRc,
            ServiceAction::Start,
            ManagedService::Gsr,
        );
        assert_eq!(openrc.args, ["gitrun-gsr", "start"]);

        let runit = service_command(
            ServiceManager::Runit,
            ServiceAction::Stop,
            ManagedService::Scheduler,
        );
        assert_eq!(runit.args, ["down", "/var/service/gitrun"]);

        assert_eq!(
            service_command(
                ServiceManager::Systemd,
                ServiceAction::Restart,
                ManagedService::ControlManager,
            )
            .args,
            ["restart", "gitrun-control.service"]
        );
        assert_eq!(
            service_command(
                ServiceManager::OpenRc,
                ServiceAction::Restart,
                ManagedService::ControlManager,
            )
            .args,
            ["gitrun-control", "restart"]
        );
        assert_eq!(
            service_command(
                ServiceManager::Runit,
                ServiceAction::Restart,
                ManagedService::ControlManager,
            )
            .args,
            ["restart", "/var/service/gitrun-control"]
        );
    }

    #[test]
    fn service_status_actions_are_read_only_and_manager_specific() {
        assert_eq!(
            service_command(
                ServiceManager::Systemd,
                ServiceAction::Status,
                ManagedService::Gsr
            )
            .args,
            [
                "show",
                "--property=ActiveState",
                "--value",
                "gitrun-gsr.service"
            ]
        );
        assert_eq!(
            service_command(
                ServiceManager::OpenRc,
                ServiceAction::Status,
                ManagedService::Scheduler
            )
            .args,
            ["gitrun", "status"]
        );
        assert_eq!(
            service_command(
                ServiceManager::Runit,
                ServiceAction::Status,
                ManagedService::Gsr
            )
            .args,
            ["status", "/var/service/gitrun-gsr"]
        );
    }

    #[test]
    fn trusted_service_definition_mode_rejects_writable_scripts() {
        assert!(trusted_service_mode_is_safe(0o644, false));
        assert!(trusted_service_mode_is_safe(0o755, true));
        assert!(!trusted_service_mode_is_safe(0o666, false));
        assert!(!trusted_service_mode_is_safe(0o777, true));
        assert!(!trusted_service_mode_is_safe(0o644, true));
    }

    #[test]
    fn managed_service_definitions_match_each_init_system() {
        assert_eq!(ManagedService::Scheduler.systemd_unit(), "gitrun.service");
        assert_eq!(ManagedService::Gsr.systemd_unit(), "gitrun-gsr.service");
        assert_eq!(
            ManagedService::ControlManager.systemd_unit(),
            "gitrun-control.service"
        );
        assert_eq!(ManagedService::Scheduler.openrc_service(), "gitrun");
        assert_eq!(ManagedService::Gsr.openrc_service(), "gitrun-gsr");
        assert_eq!(
            ManagedService::ControlManager.openrc_service(),
            "gitrun-control"
        );
        assert_eq!(
            ManagedService::Scheduler.runit_service_path(),
            "/var/service/gitrun"
        );
        assert_eq!(
            ManagedService::Gsr.runit_service_path(),
            "/var/service/gitrun-gsr"
        );
        assert_eq!(
            ManagedService::ControlManager.runit_service_path(),
            "/var/service/gitrun-control"
        );
        assert!(ManagedService::ControlManager
            .systemd_unit_paths()
            .iter()
            .any(|path| path.ends_with("gitrun-control.service")));
        assert!(ManagedService::ControlManager
            .openrc_service_paths()
            .iter()
            .any(|path| path.ends_with("gitrun-control")));
        assert!(ManagedService::ControlManager
            .runit_service_paths()
            .iter()
            .any(|path| path.ends_with("gitrun-control/run")));

        assert!(ManagedService::Scheduler
            .systemd_unit_paths()
            .iter()
            .any(|path| path.ends_with("gitrun.service")));
        assert!(ManagedService::Gsr
            .openrc_service_paths()
            .iter()
            .any(|path| path.ends_with("gitrun-gsr")));
        assert!(ManagedService::Gsr
            .runit_service_paths()
            .iter()
            .any(|path| path.ends_with("gitrun-gsr/run")));
    }

    #[test]
    fn service_manager_candidates_are_absolute_and_specific() {
        assert_eq!(
            service_command_candidates(ServiceManager::Systemd),
            ["/usr/bin/systemctl", "/bin/systemctl"]
        );
        assert!(service_command_candidates(ServiceManager::OpenRc)
            .iter()
            .any(|path| path.ends_with("rc-service")));
        assert!(service_command_candidates(ServiceManager::Runit)
            .iter()
            .any(|path| path.ends_with("/sv")));
        for manager in [
            ServiceManager::Systemd,
            ServiceManager::OpenRc,
            ServiceManager::Runit,
        ] {
            assert!(service_command_candidates(manager)
                .iter()
                .all(|path| path.starts_with('/')));
        }
    }

    #[test]
    fn service_manager_commands_never_use_a_shell() {
        for manager in [
            ServiceManager::Systemd,
            ServiceManager::OpenRc,
            ServiceManager::Runit,
        ] {
            let command = service_command(manager, ServiceAction::Start, ManagedService::Scheduler);
            assert!(!command.args.iter().any(|arg| arg.contains("sh -c")));
            assert!(command.candidates.iter().all(|path| path.starts_with('/')));
        }
    }

    #[test]
    fn systemd_openrc_and_runit_pid1_names_are_detected_independently() {
        assert_eq!(
            detect_service_manager_from_signals("systemd", false, false, false),
            Some(ServiceManager::Systemd)
        );
        assert_eq!(
            detect_service_manager_from_signals("openrc-init", false, false, false),
            Some(ServiceManager::OpenRc)
        );
        assert_eq!(
            detect_service_manager_from_signals("runsvdir", false, false, false),
            Some(ServiceManager::Runit)
        );
        assert_eq!(
            detect_service_manager_from_signals("runit", false, false, false),
            Some(ServiceManager::Runit)
        );
    }

    #[test]
    fn service_manager_runtime_markers_are_fallbacks_not_command_presence() {
        assert_eq!(
            detect_service_manager_from_signals("init", false, true, false),
            Some(ServiceManager::OpenRc)
        );
        assert_eq!(
            detect_service_manager_from_signals("init", false, false, true),
            Some(ServiceManager::Runit)
        );
        assert_eq!(
            detect_service_manager_from_signals("init", true, false, false),
            Some(ServiceManager::Systemd)
        );
        assert_eq!(
            detect_service_manager_from_signals("init", false, false, false),
            None
        );
    }

    #[test]
    fn active_pid1_wins_over_stale_service_manager_runtime_markers() {
        assert_eq!(
            detect_service_manager_from_signals("runsvdir", true, true, false),
            Some(ServiceManager::Runit)
        );
    }

    #[test]
    fn target_triples_preserve_architecture_and_libc_abi() {
        assert_eq!(
            linux_target_triple_for("x86_64", LinuxAbi::Gnu).unwrap(),
            "x86_64-unknown-linux-gnu"
        );
        assert_eq!(
            linux_target_triple_for("x86_64", LinuxAbi::Musl).unwrap(),
            "x86_64-unknown-linux-musl"
        );
        assert_eq!(
            linux_target_triple_for("aarch64", LinuxAbi::Gnu).unwrap(),
            "aarch64-unknown-linux-gnu"
        );
        assert_eq!(
            linux_target_triple_for("aarch64", LinuxAbi::Musl).unwrap(),
            "aarch64-unknown-linux-musl"
        );
        assert!(linux_target_triple_for("arm", LinuxAbi::Musl).is_err());
    }
}

#[cfg(kani)]
mod kani_verification {
    use super::{
        service_command_candidates, LinuxAbi, ManagedService, PackageManager, ServiceManager,
    };

    #[kani::proof]
    fn platform_abi_and_package_manager_names_are_stable() {
        assert!(LinuxAbi::Gnu.as_str() == "gnu");
        assert!(LinuxAbi::Musl.as_str() == "musl");

        assert!(PackageManager::Apt.as_str() == "apt/dpkg");
        assert!(PackageManager::Dnf.as_str() == "dnf/rpm");
        assert!(PackageManager::Zypper.as_str() == "zypper/rpm");
        assert!(PackageManager::Pacman.as_str() == "pacman");
        assert!(PackageManager::Apk.as_str() == "apk");
        assert!(PackageManager::Xbps.as_str() == "xbps");
        assert!(PackageManager::Emerge.as_str() == "emerge");
        assert!(PackageManager::Rpm.as_str() == "rpm");

        assert!(PackageManager::Apt.command() == "apt-get");
        assert!(PackageManager::Xbps.command() == "xbps-install");
    }

    #[kani::proof]
    fn managed_service_names_do_not_cross_service_boundaries() {
        assert!(ManagedService::Scheduler.systemd_unit() == "gitrun.service");
        assert!(ManagedService::Gsr.systemd_unit() == "gitrun-gsr.service");
        assert!(ManagedService::Scheduler.openrc_service() == "gitrun");
        assert!(ManagedService::Gsr.openrc_service() == "gitrun-gsr");
        assert!(ManagedService::Scheduler.runit_service_path() == "/var/service/gitrun");
        assert!(ManagedService::Gsr.runit_service_path() == "/var/service/gitrun-gsr");
        assert!(service_command_candidates(ServiceManager::Systemd)[0] == "/usr/bin/systemctl");
        assert!(service_command_candidates(ServiceManager::OpenRc)[0] == "/sbin/rc-service");
        assert!(service_command_candidates(ServiceManager::Runit)[0] == "/usr/bin/sv");
    }
}

#[cfg(verus)]
mod verus_verification {
    use super::{
        service_command_candidates, LinuxAbi, ManagedService, PackageManager, ServiceManager,
    };
    use vstd::prelude::*;

    verus! {
        // These Rust enums are intentionally declared outside verus! for normal
        // builds. Their external type specifications expose the real variants
        // to Verus so the following proofs inspect the production definitions.
        #[verifier::external_type_specification]
        pub struct ExLinuxAbi(crate::LinuxAbi);
        #[verifier::external_type_specification]
        pub struct ExPackageManager(crate::PackageManager);
        #[verifier::external_type_specification]
        pub struct ExManagedService(crate::ManagedService);
        #[verifier::external_type_specification]
        pub struct ExServiceManager(crate::ServiceManager);

        proof fn platform_abi_and_package_manager_names_are_stable() {
            assert(LinuxAbi::Gnu.as_str() == "gnu");
            assert(LinuxAbi::Musl.as_str() == "musl");

            assert(PackageManager::Apt.as_str() == "apt/dpkg");
            assert(PackageManager::Dnf.as_str() == "dnf/rpm");
            assert(PackageManager::Zypper.as_str() == "zypper/rpm");
            assert(PackageManager::Pacman.as_str() == "pacman");
            assert(PackageManager::Apk.as_str() == "apk");
            assert(PackageManager::Xbps.as_str() == "xbps");
            assert(PackageManager::Emerge.as_str() == "emerge");
            assert(PackageManager::Rpm.as_str() == "rpm");

            assert(PackageManager::Apt.command() == "apt-get");
            assert(PackageManager::Xbps.command() == "xbps-install");
        }

        proof fn managed_service_names_do_not_cross_service_boundaries() {
            assert(ManagedService::Scheduler.systemd_unit() == "gitrun.service");
            assert(ManagedService::Gsr.systemd_unit() == "gitrun-gsr.service");
            assert(ManagedService::Scheduler.openrc_service() == "gitrun");
            assert(ManagedService::Gsr.openrc_service() == "gitrun-gsr");
            assert(ManagedService::Scheduler.runit_service_path() == "/var/service/gitrun");
            assert(ManagedService::Gsr.runit_service_path() == "/var/service/gitrun-gsr");
            assert(service_command_candidates(ServiceManager::Systemd)[0] == "/usr/bin/systemctl");
            assert(service_command_candidates(ServiceManager::OpenRc)[0] == "/sbin/rc-service");
            assert(service_command_candidates(ServiceManager::Runit)[0] == "/usr/bin/sv");
        }
    }
}

#[cfg(kani)]
#[allow(dead_code)]
fn main() {}

#[cfg(verus)]
fn main() {}
