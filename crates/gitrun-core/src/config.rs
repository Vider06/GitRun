#[cfg(verus)]
use vstd::prelude::*;

#[cfg(not(any(kani, verus)))]
use serde::{Deserialize, Serialize};
#[cfg(not(any(kani, verus)))]
use std::{env, fs, io::Read, path::Path};
#[cfg(not(any(kani, verus)))]
use thiserror::Error;

#[cfg(not(any(kani, verus)))]
const MAX_CONFIG_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Error)]
#[cfg(not(any(kani, verus)))]
pub enum ConfigError {
    #[error("unable to read configuration: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid integer for {key}: {value}")]
    Integer { key: String, value: String },
    #[error("invalid boolean for {key}: {value}")]
    Boolean { key: String, value: String },
    #[error("invalid repository: {0}")]
    Repository(String),
    #[error("invalid configuration: {0}")]
    Invalid(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub struct Config {
    pub repositories: Vec<String>,
    /// Host sizing profile: standard, small, or large.
    pub host_profile: String,
    pub min_runners: u32,
    pub max_runners: u32,
    pub idle_timeout: u64,
    pub poll_interval: u64,
    pub runner_image: String,
    pub runner_labels: String,
    /// Dedicated Docker network to attach runner containers to. GitRun
    /// creates it when absent; operators can attach host firewall/proxy
    /// policy to this stable network as their egress boundary.
    pub runner_network: String,
    /// Docker seccomp profile: `default` or a daemon-visible profile path.
    pub runner_seccomp_profile: String,
    /// Optional Docker AppArmor profile name; empty leaves Docker default.
    pub runner_apparmor_profile: String,
    pub ephemeral: bool,
    pub state_dir: String,
    pub log_dir: String,
    pub auto_container_update: bool,
    pub container_update_time: String,
    pub auto_container_recovery: bool,
    pub container_recovery_cooldown: u64,
    /// CPU limit passed to `docker run --cpus` for each runner container.
    pub container_cpus: String,
    /// Memory limit passed to `docker run --memory` for each runner container.
    pub container_memory: String,
    /// Process count limit passed to `docker run --pids-limit`.
    pub container_pids_limit: String,
    /// Whether the runner should disable its own self-update mechanism
    /// (GitRun controls runner versioning itself via GTUU instead).
    pub runner_disable_update: bool,
    /// Name of the Docker volume shared across runner containers for
    /// package-manager caches (Cargo/pip/npm) — the embryonic GitVault.
    pub shared_cache_volume: String,
    /// Cache isolation scope: `runner` (default), `repository`, or `global`.
    /// Runner scope is safest for untrusted workflow code; broader scopes are
    /// explicit cross-workflow trust decisions.
    pub shared_cache_scope: String,
    /// Filesystems sampled by resource-pressure protection. The Docker data
    /// root should be included on hosts where runner storage can fill it.
    pub resource_pressure_paths: String,
    /// Master switch for host resource-pressure backpressure.
    pub resource_pressure_enabled: bool,
    /// CPU utilization percentage at which new runner creation pauses.
    pub resource_pressure_cpu_percent: u8,
    /// Memory utilization percentage at which new runner creation pauses.
    pub resource_pressure_memory_percent: u8,
    /// Critical filesystem utilization percentage at which new runner creation pauses.
    pub resource_pressure_disk_percent: u8,
    /// Size of the runner's home directory (registration state, diagnostics,
    /// job checkouts), enforced by the selected backend (tmpfs or quota storage).
    /// Needs headroom for a real checkout + build, not just scratch space.
    pub runner_home_size: String,
    /// Runner-home backend: bounded `tmpfs` or a quota-backed backend retained
    /// for configuration compatibility. XFS and Btrfs are currently rejected
    /// until their respective runtime confinement guarantees are available.
    pub runner_home_backend: String,
    /// Mount the runner container root filesystem read-only. This is the
    /// default sandbox posture; disabling it requires the explicit unsafe
    /// runner gate. The runner home, caches and runtime tmpfs remain writable.
    pub runner_rootfs_read_only: bool,
    /// Legacy configuration field retained for old settings files. Windows
    /// workloads are unsupported; this value has no supported runtime effect.
    pub runner_windows_hyperv_isolation: bool,
    /// How long to wait for a TCP connection to GitHub's API before giving
    /// up, in seconds. Separate from the overall request timeout so a dead
    /// route fails fast without capping legitimately slow-but-working
    /// paginated requests.
    pub github_connect_timeout: u64,
    /// Overall timeout for a single GitHub API request/response, in seconds.
    pub github_request_timeout: u64,
    /// GitHub App ID, if authenticating as an App installation instead of a
    /// PAT. All three App fields must be set together, or none at all —
    /// see `Config::validate`.
    pub github_app_id: String,
    pub github_app_installation_id: String,
    /// Path to a PEM file holding the App's private key. Not the key
    /// content itself — this stays out of the env file/config struct so the
    /// key material isn't duplicated into `gitrun.env` (which already holds
    /// the PAT when using that path instead); the file's own permissions
    /// (0600, same treatment as gitrun.env) are the boundary.
    pub github_app_private_key_path: String,
    /// Directory where GitVault stores its encrypted secrets and master key.
    /// Empty means GitVault is disabled — no secrets are looked up or
    /// injected into runner containers, same as before GitVault existed.
    pub vault_dir: String,
    /// Maps a repo to the GitVault groups it belongs to, as
    /// "owner/repo=group1,group2;owner/other=group1" pairs (semicolon
    /// between repos, comma between a repo's groups). Kept as a single
    /// env-friendly string rather than a nested structure because `Config`'s
    /// env-var-based load path (`from_lookup`) doesn't have a natural way to
    /// represent nested per-repo lists — see `vault_groups_for_repo` for the
    /// parser. A dedicated JSON file (mirroring `logic-containers.json`)
    /// would scale better as this grows past a handful of repos; revisit if
    /// this string becomes unwieldy in practice.
    pub vault_group_membership: String,
    /// Whether GTUU's daily scheduled-update check compares
    /// `container_update_time` against UTC (`"utc"`, the default, and the
    /// only option before this was configurable) or the host's local time
    /// (`"local"`). The Python original used naive local time; the Rust
    /// port originally hardcoded UTC to avoid a `chrono` dependency, which
    /// is a silent behavior change on any server not itself running in
    /// UTC — see `main.rs::chrono_like_now`. Any other value is rejected
    /// by `validate()`.
    pub gtuu_schedule_timezone: String,
    /// The GSR "danger gate" (operator's term): Docker-level hardening
    /// (cap-drop, `--security-opt no-new-privileges`, seccomp) applied to
    /// every runner container that mounts the Docker socket. On by
    /// default. Turning it off requires *also* setting
    /// `gsr_allow_unsafe_runner = true` — see that field — so it can't be
    /// disabled by a single accidental unset/typo.
    pub gsr_docker_socket_hardening: bool,
    /// Explicit opt-in required to run without `gsr_docker_socket_hardening`.
    /// Deliberately a separate field rather than making
    /// `gsr_docker_socket_hardening` itself default-on-unless-set: an
    /// operator must affirmatively set *this* to bypass the safe default,
    /// so a bug or omission elsewhere in config loading fails closed
    /// (hardening stays on) rather than open.
    pub gsr_allow_unsafe_runner: bool,
    /// Master switch for GSR command policy. If false, runner-container
    /// whitelist/blacklist enforcement and the host-only GitDockRun Execute
    /// allowlist are disabled regardless of their individual flags.
    pub gsr_command_policy_enabled: bool,
    /// Our shipped list of known-dangerous commands/patterns (see
    /// `command_policy::baseline_patterns`). On by default.
    pub gsr_command_baseline_blacklist_enabled: bool,
    /// Operator-supplied blacklist, independent of the baseline. Off by
    /// default (empty list is a no-op either way, but the flag lets an
    /// operator pre-stage a list before turning it on).
    pub gsr_command_blacklist_enabled: bool,
    /// Comma-separated substrings for `gsr_command_blacklist_enabled`.
    pub gsr_command_blacklist: String,
    /// Runner-container whitelist: if enabled, ONLY matching commands are
    /// allowed inside the runner's supervised process tree. Off by default.
    pub gsr_command_whitelist_enabled: bool,
    /// Comma-separated substrings for the runner-container whitelist.
    pub gsr_command_whitelist: String,
    /// Host-only allowlist for GitDockRun Execute. This is deliberately
    /// separate from the runner-container whitelist so enabling host Execute
    /// cannot prevent the runner supervisor from launching `run.sh`.
    #[serde(default)]
    pub gsr_execute_command_whitelist_enabled: bool,
    /// Comma-separated substrings for the host-only Execute allowlist.
    #[serde(default)]
    pub gsr_execute_command_whitelist: String,
    /// What GSR does on a policy violation: `"log_only"`, `"kill"`
    /// (default), or `"kill_and_ban"`. See `command_policy::ViolationAction`.
    pub gsr_violation_action: String,
    /// Validate a workflow's `.github/workflows/*.yml` for known-risky
    /// patterns before a runner picks up its job. On by default — this is
    /// a pre-flight check, not enforcement inside the container, and is
    /// cheap enough to always run.
    pub gsr_workflow_validation_enabled: bool,
    /// Whether to additionally shell out to the third-party `zizmor`
    /// static analyzer (MIT-licensed, <https://github.com/zizmorcore/zizmor>)
    /// if it's installed on the host, for deeper workflow analysis than
    /// our own built-in checks. Off by default because it's an optional
    /// external binary GitRun does not install for the operator — see
    /// `gitrun-core::workflow_validation` for how it's invoked and how a
    /// missing binary is handled (silently skipped, never a hard failure).
    pub gsr_zizmor_enabled: bool,
    /// Whether the operator has accepted zizmor's license/terms via the
    /// dashboard's consent dialog. Kept separate from `gsr_zizmor_enabled`
    /// so an operator can later turn the feature off and back on without
    /// re-accepting (the acceptance is durable), but `validate()` requires
    /// this to be true whenever `gsr_zizmor_enabled` is true — enabling
    /// the feature without ever having shown the dialog is not a state
    /// this config allows to exist. Set only by
    /// `accept_zizmor_license_and_install` in the dashboard backend, never
    /// hand-edited by ordinary settings UI.
    pub gsr_zizmor_license_accepted: bool,
}

#[cfg(not(any(kani, verus)))]
impl Default for Config {
    fn default() -> Self {
        Self {
            repositories: Vec::new(),
            host_profile: "standard".into(),
            min_runners: 3,
            max_runners: 8,
            idle_timeout: 120,
            poll_interval: 5,
            runner_image: "gitrun-runner:latest".into(),
            runner_labels: "self-hosted,Linux,X64".into(),
            runner_network: "gitrun-runner".into(),
            runner_seccomp_profile: "default".into(),
            runner_apparmor_profile: String::new(),
            ephemeral: false,
            state_dir: "/var/lib/gitrun".into(),
            log_dir: "/var/log/gitrun".into(),
            auto_container_update: false,
            container_update_time: "03:00".into(),
            auto_container_recovery: true,
            container_recovery_cooldown: 60,
            container_cpus: "1".into(),
            container_memory: "1g".into(),
            container_pids_limit: "1024".into(),
            runner_disable_update: false,
            shared_cache_volume: "gitrun-runner-shared".into(),
            shared_cache_scope: "runner".into(),
            resource_pressure_paths: "/var/lib/gitrun;/var/lib/docker".into(),
            resource_pressure_enabled: true,
            resource_pressure_cpu_percent: 90,
            resource_pressure_memory_percent: 90,
            resource_pressure_disk_percent: 90,
            runner_home_size: "8g".into(),
            runner_home_backend: "tmpfs".into(),
            runner_rootfs_read_only: true,
            runner_windows_hyperv_isolation: true,
            github_connect_timeout: 5,
            github_request_timeout: 20,
            github_app_id: String::new(),
            github_app_installation_id: String::new(),
            github_app_private_key_path: String::new(),
            vault_dir: String::new(),
            vault_group_membership: String::new(),
            gtuu_schedule_timezone: "utc".into(),
            gsr_docker_socket_hardening: true,
            gsr_allow_unsafe_runner: false,
            gsr_command_policy_enabled: true,
            gsr_command_baseline_blacklist_enabled: true,
            gsr_command_blacklist_enabled: false,
            gsr_command_blacklist: String::new(),
            gsr_command_whitelist_enabled: false,
            gsr_command_whitelist: String::new(),
            gsr_execute_command_whitelist_enabled: false,
            gsr_execute_command_whitelist: String::new(),
            gsr_violation_action: "kill".into(),
            gsr_workflow_validation_enabled: true,
            gsr_zizmor_enabled: false,
            gsr_zizmor_license_accepted: false,
        }
    }
}

#[cfg(not(any(kani, verus)))]
impl Config {
    /// Reads configuration from the real process environment. Passes
    /// through every `GITRUN_`-prefixed variable rather than an explicit
    /// key list: an explicit list here previously drifted out of sync with
    /// the fields `from_lookup` actually reads (14 keys — container
    /// cpus/memory/pids, GitHub App auth, GitVault, runner home
    /// size/backend — were silently ignored when set as real environment
    /// variables instead of in `gitrun.env`, since `from_env_file` parses
    /// every line unconditionally but `from_env` only forwarded a stale
    /// subset). A prefix filter can't go stale the same way.
    pub fn from_env() -> Result<Self, ConfigError> {
        let lookup: std::collections::HashMap<String, String> = env::vars()
            .filter(|(key, _)| key.starts_with("GITRUN_"))
            .collect();
        Self::from_lookup(&lookup)
    }

    pub fn from_env_file(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let content = Self::read_config_file(path.as_ref())?;
        Self::from_env_contents(&content)
    }

    /// Reads a bounded configuration snapshot using the same no-follow and
    /// regular-file checks as from_env_file, for callers that must validate
    /// and later publish exactly the same bytes.
    pub fn read_env_file_contents(path: impl AsRef<Path>) -> Result<String, ConfigError> {
        Self::read_config_file(path.as_ref())
    }

    pub fn from_env_contents(content: &str) -> Result<Self, ConfigError> {
        let mut lookup = std::collections::HashMap::new();
        for (line_index, raw) in content.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((raw_key, value)) = line.split_once('=') else {
                return Err(ConfigError::Invalid(format!(
                    "invalid env file syntax at line {}: expected KEY=VALUE",
                    line_index + 1
                )));
            };
            let key = raw_key.trim();
            let mut chars = key.chars();
            let valid_key = matches!(chars.next(), Some(c) if c.is_ascii_uppercase() || c == '_')
                && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
            if !valid_key {
                return Err(ConfigError::Invalid(format!(
                    "invalid environment variable name at line {}",
                    line_index + 1
                )));
            }
            if lookup.contains_key(key) {
                return Err(ConfigError::Invalid(format!(
                    "duplicate environment variable at line {}",
                    line_index + 1
                )));
            }
            lookup.insert(key.to_owned(), unquote(value.trim()));
        }
        Self::from_lookup(&lookup)
    }

    fn read_config_file(path: &Path) -> Result<String, ConfigError> {
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
            options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
            let file = options.open(path)?;
            let metadata = file.metadata()?;
            if !metadata.is_file() || metadata.nlink() != 1 {
                return Err(ConfigError::Invalid(
                    "configuration path must be a regular file without hard links".into(),
                ));
            }
            let mut content = String::new();
            file.take(MAX_CONFIG_FILE_BYTES + 1)
                .read_to_string(&mut content)?;
            if content.len() as u64 > MAX_CONFIG_FILE_BYTES {
                return Err(ConfigError::Invalid(format!(
                    "configuration file exceeds the {}-byte limit",
                    MAX_CONFIG_FILE_BYTES
                )));
            }
            Ok(content)
        }
        #[cfg(not(unix))]
        {
            let file = options.open(path)?;
            if !file.metadata()?.is_file() {
                return Err(ConfigError::Invalid(
                    "configuration path must be a regular file".into(),
                ));
            }
            let mut content = String::new();
            file.take(MAX_CONFIG_FILE_BYTES + 1)
                .read_to_string(&mut content)?;
            if content.len() as u64 > MAX_CONFIG_FILE_BYTES {
                return Err(ConfigError::Invalid(format!(
                    "configuration file exceeds the {}-byte limit",
                    MAX_CONFIG_FILE_BYTES
                )));
            }
            Ok(content)
        }
    }

    /// Shared field-by-field build, driven by a plain string lookup. Both
    /// `from_env` (process environment) and `from_env_file` (a `.env`-style
    /// file) funnel into this single place so the 14 config fields are only
    /// ever enumerated once instead of twice in lockstep.
    fn from_lookup(
        lookup: &std::collections::HashMap<String, String>,
    ) -> Result<Self, ConfigError> {
        let get = |key: &str| lookup.get(key).cloned();
        let mut c = Self::default();
        // Fallback for compatibility with the Python autoscaler: it accepts
        // GITRUN_DEFAULT_REPOSITORY as a single-repo fallback when
        // GITRUN_REPOSITORIES is unset/empty. Without this, an operator
        // relying on the old variable name would see zero repos configured
        // after switching to the Rust binary, with no error — a silent
        // behavior change during migration.
        let repositories_raw = get("GITRUN_REPOSITORIES")
            .filter(|v| !v.trim().is_empty())
            .or_else(|| get("GITRUN_DEFAULT_REPOSITORY"));
        if let Some(raw) = repositories_raw {
            c.repositories = parse_repositories(&raw)?;
        }
        c.min_runners = value_u32(
            &get("GITRUN_MIN_RUNNERS"),
            "GITRUN_MIN_RUNNERS",
            c.min_runners,
        )?;
        c.max_runners = value_u32(
            &get("GITRUN_MAX_RUNNERS"),
            "GITRUN_MAX_RUNNERS",
            c.max_runners,
        )?;
        c.idle_timeout = value_u64(
            &get("GITRUN_IDLE_TIMEOUT"),
            "GITRUN_IDLE_TIMEOUT",
            c.idle_timeout,
        )?;
        c.poll_interval = value_u64(
            &get("GITRUN_POLL_INTERVAL"),
            "GITRUN_POLL_INTERVAL",
            c.poll_interval,
        )?;
        if let Some(v) = get("GITRUN_HOST_PROFILE") {
            c.host_profile = v.trim().to_ascii_lowercase();
        }
        if c.host_profile == "small" {
            if !lookup.contains_key("GITRUN_MIN_RUNNERS") {
                c.min_runners = 1;
            }
            if !lookup.contains_key("GITRUN_MAX_RUNNERS") {
                c.max_runners = 2;
            }
            if !lookup.contains_key("GITRUN_CONTAINER_CPUS") {
                c.container_cpus = "0.5".into();
            }
            if !lookup.contains_key("GITRUN_CONTAINER_MEMORY") {
                c.container_memory = "768m".into();
            }
            if !lookup.contains_key("GITRUN_RESOURCE_PRESSURE_CPU_PERCENT") {
                c.resource_pressure_cpu_percent = 80;
            }
            if !lookup.contains_key("GITRUN_RESOURCE_PRESSURE_MEMORY_PERCENT") {
                c.resource_pressure_memory_percent = 85;
            }
            if !lookup.contains_key("GITRUN_RESOURCE_PRESSURE_DISK_PERCENT") {
                c.resource_pressure_disk_percent = 90;
            }
        } else if c.host_profile == "large" && !lookup.contains_key("GITRUN_MAX_RUNNERS") {
            c.max_runners = 16;
        }
        if let Some(v) = get("GITRUN_RUNNER_IMAGE") {
            c.runner_image = v;
        }
        if let Some(v) = get("GITRUN_RUNNER_NETWORK") {
            c.runner_network = v.trim().to_owned();
        }
        if let Some(v) = get("GITRUN_RUNNER_SECCOMP_PROFILE") {
            c.runner_seccomp_profile = v.trim().to_owned();
        }
        if let Some(v) = get("GITRUN_RUNNER_APPARMOR_PROFILE") {
            c.runner_apparmor_profile = v.trim().to_owned();
        }
        if let Some(v) = get("GITRUN_RUNNER_LABELS") {
            c.runner_labels = v;
        }
        if let Some(v) = get("GITRUN_EPHEMERAL") {
            c.ephemeral = parse_bool("GITRUN_EPHEMERAL", &v)?;
        }
        if let Some(v) = get("GITRUN_STATE_DIR") {
            c.state_dir = v;
        }
        if let Some(v) = get("GITRUN_LOG_DIR") {
            c.log_dir = v;
        }
        if let Some(v) = get("GITRUN_AUTO_CONTAINER_UPDATE") {
            c.auto_container_update = parse_bool("GITRUN_AUTO_CONTAINER_UPDATE", &v)?;
        }
        if let Some(v) = get("GITRUN_CONTAINER_UPDATE_TIME") {
            c.container_update_time = v;
        }
        if let Some(v) = get("GITRUN_AUTO_CONTAINER_RECOVERY") {
            c.auto_container_recovery = parse_bool("GITRUN_AUTO_CONTAINER_RECOVERY", &v)?;
        }
        c.container_recovery_cooldown = value_u64(
            &get("GITRUN_CONTAINER_RECOVERY_COOLDOWN"),
            "GITRUN_CONTAINER_RECOVERY_COOLDOWN",
            c.container_recovery_cooldown,
        )?;
        if let Some(v) = get("GITRUN_CONTAINER_CPUS") {
            c.container_cpus = v;
        }
        if let Some(v) = get("GITRUN_CONTAINER_MEMORY") {
            c.container_memory = v;
        }
        if let Some(v) = get("GITRUN_CONTAINER_PIDS") {
            c.container_pids_limit = v;
        }
        if let Some(v) = get("GITRUN_DISABLE_UPDATE") {
            c.runner_disable_update = parse_bool("GITRUN_DISABLE_UPDATE", &v)?;
        }
        if let Some(v) = get("GITRUN_SHARED_CACHE_VOLUME") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                c.shared_cache_volume = trimmed.to_owned();
            }
        }
        if let Some(v) = get("GITRUN_SHARED_CACHE_SCOPE") {
            c.shared_cache_scope = v.trim().to_ascii_lowercase();
        }
        if let Some(v) = get("GITRUN_RESOURCE_PRESSURE_PATHS") {
            c.resource_pressure_paths = v.trim().to_owned();
        }
        if let Some(v) = get("GITRUN_RUNNER_HOME_SIZE") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                c.runner_home_size = trimmed.to_owned();
            }
        }
        if let Some(v) = get("GITRUN_RUNNER_ROOTFS_READ_ONLY") {
            c.runner_rootfs_read_only = parse_bool("GITRUN_RUNNER_ROOTFS_READ_ONLY", &v)?;
        }
        if let Some(v) = get("GITRUN_RUNNER_WINDOWS_HYPERV_ISOLATION") {
            c.runner_windows_hyperv_isolation =
                parse_bool("GITRUN_RUNNER_WINDOWS_HYPERV_ISOLATION", &v)?;
        }
        if let Some(v) = get("GITRUN_RUNNER_HOME_BACKEND") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                c.runner_home_backend = trimmed.to_ascii_lowercase();
            }
        }
        // Older setup releases persisted "volume", which is no longer a
        // supported backend. Migrate it to bounded tmpfs before validation;
        // never translate it into an unbounded Docker named volume.
        if c.runner_home_backend == "volume" {
            c.runner_home_backend = "tmpfs".into();
        }
        c.github_connect_timeout = value_u64(
            &get("GITRUN_GITHUB_CONNECT_TIMEOUT"),
            "GITRUN_GITHUB_CONNECT_TIMEOUT",
            c.github_connect_timeout,
        )?;
        c.github_request_timeout = value_u64(
            &get("GITRUN_GITHUB_REQUEST_TIMEOUT"),
            "GITRUN_GITHUB_REQUEST_TIMEOUT",
            c.github_request_timeout,
        )?;
        if let Some(v) = get("GITRUN_GITHUB_APP_ID") {
            c.github_app_id = v.trim().to_owned();
        }
        if let Some(v) = get("GITRUN_GITHUB_APP_INSTALLATION_ID") {
            c.github_app_installation_id = v.trim().to_owned();
        }
        if let Some(v) = get("GITRUN_GITHUB_APP_PRIVATE_KEY_PATH") {
            c.github_app_private_key_path = v.trim().to_owned();
        }
        if let Some(v) = get("GITRUN_VAULT_DIR") {
            c.vault_dir = v.trim().to_owned();
        }
        if let Some(v) = get("GITRUN_VAULT_GROUPS") {
            c.vault_group_membership = v.trim().to_owned();
        }
        if let Some(v) = get("GITRUN_GTUU_SCHEDULE_TIMEZONE") {
            c.gtuu_schedule_timezone = v.trim().to_ascii_lowercase();
        }
        if let Some(v) = get("GITRUN_GSR_DOCKER_SOCKET_HARDENING") {
            c.gsr_docker_socket_hardening = parse_bool("GITRUN_GSR_DOCKER_SOCKET_HARDENING", &v)?;
        }
        if let Some(v) = get("GITRUN_GSR_ALLOW_UNSAFE_RUNNER") {
            c.gsr_allow_unsafe_runner = parse_bool("GITRUN_GSR_ALLOW_UNSAFE_RUNNER", &v)?;
        }
        if let Some(v) = get("GITRUN_GSR_COMMAND_POLICY_ENABLED") {
            c.gsr_command_policy_enabled = parse_bool("GITRUN_GSR_COMMAND_POLICY_ENABLED", &v)?;
        }
        if let Some(v) = get("GITRUN_GSR_COMMAND_BASELINE_BLACKLIST_ENABLED") {
            c.gsr_command_baseline_blacklist_enabled =
                parse_bool("GITRUN_GSR_COMMAND_BASELINE_BLACKLIST_ENABLED", &v)?;
        }
        if let Some(v) = get("GITRUN_GSR_COMMAND_BLACKLIST_ENABLED") {
            c.gsr_command_blacklist_enabled =
                parse_bool("GITRUN_GSR_COMMAND_BLACKLIST_ENABLED", &v)?;
        }
        if let Some(v) = get("GITRUN_GSR_COMMAND_BLACKLIST") {
            c.gsr_command_blacklist = v;
        }
        if let Some(v) = get("GITRUN_GSR_COMMAND_WHITELIST_ENABLED") {
            c.gsr_command_whitelist_enabled =
                parse_bool("GITRUN_GSR_COMMAND_WHITELIST_ENABLED", &v)?;
        }
        if let Some(v) = get("GITRUN_GSR_COMMAND_WHITELIST") {
            c.gsr_command_whitelist = v;
        }
        if let Some(v) = get("GITRUN_GSR_EXECUTE_COMMAND_WHITELIST_ENABLED") {
            c.gsr_execute_command_whitelist_enabled =
                parse_bool("GITRUN_GSR_EXECUTE_COMMAND_WHITELIST_ENABLED", &v)?;
        }
        if let Some(v) = get("GITRUN_GSR_EXECUTE_COMMAND_WHITELIST") {
            c.gsr_execute_command_whitelist = v;
        }
        if let Some(v) = get("GITRUN_GSR_VIOLATION_ACTION") {
            c.gsr_violation_action = v.trim().to_ascii_lowercase();
        }
        if let Some(v) = get("GITRUN_GSR_WORKFLOW_VALIDATION_ENABLED") {
            c.gsr_workflow_validation_enabled =
                parse_bool("GITRUN_GSR_WORKFLOW_VALIDATION_ENABLED", &v)?;
        }
        if let Some(v) = get("GITRUN_GSR_ZIZMOR_ENABLED") {
            c.gsr_zizmor_enabled = parse_bool("GITRUN_GSR_ZIZMOR_ENABLED", &v)?;
        }
        if let Some(v) = get("GITRUN_GSR_ZIZMOR_LICENSE_ACCEPTED") {
            c.gsr_zizmor_license_accepted = parse_bool("GITRUN_GSR_ZIZMOR_LICENSE_ACCEPTED", &v)?;
        }
        if let Some(v) = get("GITRUN_RESOURCE_PRESSURE_ENABLED") {
            c.resource_pressure_enabled = parse_bool("GITRUN_RESOURCE_PRESSURE_ENABLED", &v)?;
        }
        c.resource_pressure_cpu_percent = value_u8(
            &get("GITRUN_RESOURCE_PRESSURE_CPU_PERCENT"),
            "GITRUN_RESOURCE_PRESSURE_CPU_PERCENT",
            c.resource_pressure_cpu_percent,
        )?;
        c.resource_pressure_memory_percent = value_u8(
            &get("GITRUN_RESOURCE_PRESSURE_MEMORY_PERCENT"),
            "GITRUN_RESOURCE_PRESSURE_MEMORY_PERCENT",
            c.resource_pressure_memory_percent,
        )?;
        c.resource_pressure_disk_percent = value_u8(
            &get("GITRUN_RESOURCE_PRESSURE_DISK_PERCENT"),
            "GITRUN_RESOURCE_PRESSURE_DISK_PERCENT",
            c.resource_pressure_disk_percent,
        )?;
        c.validate()?;
        Ok(c)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.max_runners < self.min_runners {
            return Err(ConfigError::Invalid(format!(
                "runner bounds are invalid: {}..{}",
                self.min_runners, self.max_runners
            )));
        }
        if self.poll_interval == 0 {
            return Err(ConfigError::Invalid(
                "poll interval must be greater than zero".into(),
            ));
        }
        if self.idle_timeout == 0 {
            return Err(ConfigError::Invalid(
                "idle timeout must be greater than zero".into(),
            ));
        }
        if self.container_recovery_cooldown == 0 {
            return Err(ConfigError::Invalid(
                "container recovery cooldown must be greater than zero".into(),
            ));
        }
        if self.runner_image.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "runner image must not be empty".into(),
            ));
        }
        if self.runner_labels.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "runner labels must not be empty".into(),
            ));
        }
        if self.container_cpus.trim() != self.container_cpus
            || !is_positive_decimal(&self.container_cpus)
        {
            return Err(ConfigError::Invalid(format!(
                "container cpus must be a positive decimal number without surrounding whitespace, got {:?}",
                self.container_cpus
            )));
        }
        if self.container_memory.trim() != self.container_memory
            || !is_positive_docker_size(&self.container_memory)
        {
            return Err(ConfigError::Invalid(format!(
                "container memory must be a positive Docker size without surrounding whitespace, got {:?}",
                self.container_memory
            )));
        }
        if self.container_pids_limit.trim() != self.container_pids_limit
            || !is_positive_u64(&self.container_pids_limit)
        {
            return Err(ConfigError::Invalid(format!(
                "container pids limit must be a positive integer without surrounding whitespace, got {:?}",
                self.container_pids_limit
            )));
        }
        if !matches!(
            self.shared_cache_scope.as_str(),
            "global" | "repository" | "runner"
        ) {
            return Err(ConfigError::Invalid(format!(
                "shared cache scope must be global, repository, or runner, got {:?}",
                self.shared_cache_scope
            )));
        }
        validate_resource_pressure_paths(&self.resource_pressure_paths)?;
        if !is_valid_docker_name(&self.shared_cache_volume) {
            return Err(ConfigError::Invalid(format!(
                "shared cache volume must be a valid Docker volume name, got {:?}",
                self.shared_cache_volume
            )));
        }
        let valid_runner_home_size = match self.runner_home_backend.as_str() {
            "xfs" => is_valid_xfs_quota_size(&self.runner_home_size),
            "btrfs" => is_valid_quota_size(&self.runner_home_size),
            _ => is_positive_docker_size(&self.runner_home_size),
        };
        if self.runner_home_size.trim() != self.runner_home_size || !valid_runner_home_size {
            return Err(ConfigError::Invalid(format!(
                "runner home size {:?} is invalid for backend {:?}; XFS/Btrfs require a positive integer size with a supported byte, k, m, g, or t suffix (for example 1536m)",
                self.runner_home_size,
                self.runner_home_backend
            )));
        }
        if !self.runner_rootfs_read_only && !self.gsr_allow_unsafe_runner {
            return Err(ConfigError::Invalid(
                "disabling the runner read-only root filesystem requires GITRUN_GSR_ALLOW_UNSAFE_RUNNER=true".into(),
            ));
        }
        if self.runner_home_backend == "btrfs" {
            return Err(ConfigError::Invalid(
                "Btrfs runner homes are temporarily disabled until runner seccomp blocks Btrfs subvolume-create ioctls; use tmpfs".into(),
            ));
        }
        if self.runner_home_backend != "tmpfs" {
            return Err(ConfigError::Invalid(format!(
                "runner home backend must be tmpfs, got {:?}",
                self.runner_home_backend
            )));
        }
        if !matches!(self.host_profile.as_str(), "small" | "standard" | "large") {
            return Err(ConfigError::Invalid(format!(
                "host profile must be small, standard, or large, got {:?}",
                self.host_profile
            )));
        }
        if self.runner_network.trim().is_empty()
            || self.runner_network.chars().any(char::is_control)
            || self.runner_network.chars().any(char::is_whitespace)
        {
            return Err(ConfigError::Invalid(
                "runner network must be a non-empty Docker network name".into(),
            ));
        }
        if matches!(self.runner_network.as_str(), "bridge" | "host")
            || self.runner_network.starts_with("container:")
        {
            return Err(ConfigError::Invalid(
                "runner network must be a dedicated GitRun network, not Docker host/bridge/container network mode".into(),
            ));
        }
        if self.runner_seccomp_profile.trim().is_empty()
            || self.runner_seccomp_profile.chars().any(char::is_control)
            || self.runner_seccomp_profile.chars().any(char::is_whitespace)
        {
            return Err(ConfigError::Invalid(
                "runner seccomp profile must be a non-empty value without whitespace".into(),
            ));
        }
        if self
            .runner_seccomp_profile
            .trim()
            .eq_ignore_ascii_case("unconfined")
            && !self.gsr_allow_unsafe_runner
        {
            return Err(ConfigError::Invalid(
                "GITRUN_RUNNER_SECCOMP_PROFILE=unconfined requires GITRUN_GSR_ALLOW_UNSAFE_RUNNER=true as an explicit opt-in".into(),
            ));
        }
        if self.runner_apparmor_profile.chars().any(char::is_control)
            || self
                .runner_apparmor_profile
                .chars()
                .any(char::is_whitespace)
        {
            return Err(ConfigError::Invalid(
                "runner AppArmor profile must not contain whitespace or control characters".into(),
            ));
        }
        if self
            .runner_apparmor_profile
            .trim()
            .eq_ignore_ascii_case("unconfined")
            && !self.gsr_allow_unsafe_runner
        {
            return Err(ConfigError::Invalid(
                "GITRUN_RUNNER_APPARMOR_PROFILE=unconfined requires GITRUN_GSR_ALLOW_UNSAFE_RUNNER=true as an explicit opt-in".into(),
            ));
        }
        if !matches!(self.gtuu_schedule_timezone.as_str(), "utc" | "local") {
            return Err(ConfigError::Invalid(format!(
                "GTUU schedule timezone must be \"utc\" or \"local\", got {:?}",
                self.gtuu_schedule_timezone
            )));
        }
        if self.github_connect_timeout == 0 {
            return Err(ConfigError::Invalid(
                "github connect timeout must be greater than zero".into(),
            ));
        }
        if self.github_request_timeout == 0 {
            return Err(ConfigError::Invalid(
                "github request timeout must be greater than zero".into(),
            ));
        }
        if self.github_connect_timeout > self.github_request_timeout {
            return Err(ConfigError::Invalid(
                "github connect timeout must not exceed the overall request timeout".into(),
            ));
        }
        let app_fields = [
            !self.github_app_id.trim().is_empty(),
            !self.github_app_installation_id.trim().is_empty(),
            !self.github_app_private_key_path.trim().is_empty(),
        ];
        if app_fields.iter().any(|set| *set) && !app_fields.iter().all(|set| *set) {
            return Err(ConfigError::Invalid(
                "GitHub App auth requires GITRUN_GITHUB_APP_ID, GITRUN_GITHUB_APP_INSTALLATION_ID, and GITRUN_GITHUB_APP_PRIVATE_KEY_PATH to all be set together".into(),
            ));
        }
        if app_fields.iter().all(|set| *set) {
            if !is_positive_decimal_integer(&self.github_app_id) {
                return Err(ConfigError::Invalid(
                    "GITRUN_GITHUB_APP_ID must be a positive decimal integer".into(),
                ));
            }
            if !is_positive_decimal_integer(&self.github_app_installation_id) {
                return Err(ConfigError::Invalid(
                    "GITRUN_GITHUB_APP_INSTALLATION_ID must be a positive decimal integer".into(),
                ));
            }
        }
        validate_time(&self.container_update_time)?;
        let mut seen_repositories =
            std::collections::HashSet::with_capacity(self.repositories.len());
        for repo in &self.repositories {
            if !is_repository(repo) {
                return Err(ConfigError::Repository(repo.clone()));
            }
            if !seen_repositories.insert(repo) {
                return Err(ConfigError::Invalid(format!(
                    "duplicate repository configured: {repo}"
                )));
            }
        }
        // The danger gate: disabling Docker-socket hardening requires the
        // separate explicit opt-in, so a single unset/mistyped variable
        // can never silently drop this protection - see the field docs.
        if !self.gsr_docker_socket_hardening && !self.gsr_allow_unsafe_runner {
            return Err(ConfigError::Invalid(
                "GITRUN_GSR_DOCKER_SOCKET_HARDENING=false requires GITRUN_GSR_ALLOW_UNSAFE_RUNNER=true as an explicit, separate opt-in".into(),
            ));
        }
        if !matches!(
            self.gsr_violation_action.as_str(),
            "log_only" | "kill" | "kill_and_ban"
        ) {
            return Err(ConfigError::Invalid(format!(
                "GSR violation action must be \"log_only\", \"kill\", or \"kill_and_ban\", got {:?}",
                self.gsr_violation_action
            )));
        }
        validate_single_line("GITRUN_GSR_COMMAND_BLACKLIST", &self.gsr_command_blacklist)?;
        validate_single_line("GITRUN_GSR_COMMAND_WHITELIST", &self.gsr_command_whitelist)?;
        validate_single_line(
            "GITRUN_GSR_EXECUTE_COMMAND_WHITELIST",
            &self.gsr_execute_command_whitelist,
        )?;
        if self.gsr_execute_command_whitelist_enabled
            && split_csv(&self.gsr_execute_command_whitelist).is_empty()
        {
            return Err(ConfigError::Invalid(
                "GITRUN_GSR_EXECUTE_COMMAND_WHITELIST_ENABLED=true requires a non-empty GITRUN_GSR_EXECUTE_COMMAND_WHITELIST".into(),
            ));
        }
        validate_single_line("GITRUN_GSR_VIOLATION_ACTION", &self.gsr_violation_action)?;

        if self.gsr_zizmor_enabled && !self.gsr_zizmor_license_accepted {
            return Err(ConfigError::Invalid(
                "GITRUN_GSR_ZIZMOR_ENABLED=true requires the zizmor license/terms to have been accepted first (GITRUN_GSR_ZIZMOR_LICENSE_ACCEPTED=true) — this is normally set by the dashboard's consent dialog, not by hand".into(),
            ));
        }
        for (name, value) in [
            ("CPU", self.resource_pressure_cpu_percent),
            ("memory", self.resource_pressure_memory_percent),
            ("disk", self.resource_pressure_disk_percent),
        ] {
            if !(1..=100).contains(&value) {
                return Err(ConfigError::Invalid(format!(
                    "resource pressure {name} threshold must be between 1 and 100%, got {value}"
                )));
            }
        }
        Ok(())
    }

    /// Builds the runner-container runtime `CommandPolicy` from this
    /// config's flags/lists. Returns `None` if `gsr_command_policy_enabled`
    /// is false — the single
    /// kill switch for the whole feature — so callers don't need to
    /// separately check that flag before calling `evaluate`.
    pub fn command_policy(&self) -> Option<crate::command_policy::CommandPolicy> {
        if !self.gsr_command_policy_enabled {
            return None;
        }
        Some(crate::command_policy::CommandPolicy {
            baseline_blacklist: crate::command_policy::PatternList::new(
                self.gsr_command_baseline_blacklist_enabled,
                crate::command_policy::baseline_patterns(),
            ),
            user_blacklist: crate::command_policy::PatternList::new(
                self.gsr_command_blacklist_enabled,
                split_csv(&self.gsr_command_blacklist),
            ),
            user_whitelist: crate::command_policy::PatternList::new(
                self.gsr_command_whitelist_enabled,
                split_csv(&self.gsr_command_whitelist),
            ),
        })
    }

    /// Builds the host-only command policy used by GitDockRun Execute.
    /// Its whitelist is independent of the runtime whitelist propagated into
    /// runner containers; the shared baseline and operator blacklist still
    /// apply on the host.
    pub fn execute_command_policy(&self) -> Option<crate::command_policy::CommandPolicy> {
        if !self.gsr_command_policy_enabled {
            return None;
        }
        Some(crate::command_policy::CommandPolicy {
            baseline_blacklist: crate::command_policy::PatternList::new(
                self.gsr_command_baseline_blacklist_enabled,
                crate::command_policy::baseline_patterns(),
            ),
            user_blacklist: crate::command_policy::PatternList::new(
                self.gsr_command_blacklist_enabled,
                split_csv(&self.gsr_command_blacklist),
            ),
            user_whitelist: crate::command_policy::PatternList::new(
                self.gsr_execute_command_whitelist_enabled,
                split_csv(&self.gsr_execute_command_whitelist),
            ),
        })
    }

    /// Parses `gsr_violation_action` into the typed enum.
    pub fn violation_action(&self) -> crate::command_policy::ViolationAction {
        crate::command_policy::ViolationAction::from_config_str(&self.gsr_violation_action)
    }

    /// Whether this config is set up for GitHub App auth (all three App
    /// fields present) rather than a raw PAT. `validate()` already
    /// guarantees these are all-or-nothing, so checking just one is safe.
    pub fn uses_github_app(&self) -> bool {
        !self.github_app_id.trim().is_empty()
    }

    /// Parses `vault_group_membership` and returns the GitVault group names
    /// `repo` belongs to. Malformed entries (missing `=`, empty repo/group
    /// names) are skipped rather than causing the whole config to fail to
    /// load — a typo in one repo's group list shouldn't take down GitRun
    /// entirely, just leave that repo without its group-scoped secrets
    /// (global and repo-scoped secrets are unaffected either way).
    pub fn vault_groups_for_repo(&self, repo: &str) -> Vec<String> {
        self.vault_group_membership
            .split(';')
            .filter_map(|entry| entry.trim().split_once('='))
            .filter(|(entry_repo, _)| entry_repo.trim() == repo)
            .flat_map(|(_, groups)| groups.split(',').map(|g| g.trim().to_owned()))
            .filter(|g| !g.is_empty())
            .collect()
    }
}

#[cfg(not(any(kani, verus)))]
fn validate_time(value: &str) -> Result<(), ConfigError> {
    let bytes = value.as_bytes();
    if bytes.len() != 5
        || bytes[2] != b':'
        || !bytes[..2].iter().all(|byte| *byte >= b'0' && *byte <= b'9')
        || !bytes[3..].iter().all(|byte| *byte >= b'0' && *byte <= b'9')
    {
        return Err(ConfigError::Invalid(format!(
            "invalid container update time: {value}"
        )));
    }
    let hour = value[..2].parse::<u8>().unwrap_or(99);
    let minute = value[3..].parse::<u8>().unwrap_or(99);
    if hour > 23 || minute > 59 {
        return Err(ConfigError::Invalid(format!(
            "invalid container update time: {value}"
        )));
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn validate_single_line(key: &str, value: &str) -> Result<(), ConfigError> {
    if value.contains('\n') || value.contains('\r') {
        return Err(ConfigError::Invalid(format!(
            "{key} must not contain newlines"
        )));
    }
    Ok(())
}

/// Accept rooted POSIX paths and fully-qualified Windows drive/UNC paths
/// regardless of the host compiling this crate; configuration can describe a
/// different runner/host platform than the one running unit tests.
#[cfg(not(any(kani, verus)))]
fn is_absolute_filesystem_path(value: &str) -> bool {
    let path = Path::new(value);
    path.is_absolute()
        || value.starts_with('/')
        || (value.len() >= 3
            && value.as_bytes()[0].is_ascii_alphabetic()
            && value.as_bytes()[1] == b':'
            && matches!(value.as_bytes()[2], b'/' | b'\\'))
        || value.starts_with("\\\\")
}

/// Validate every filesystem used by resource-pressure backpressure. Reject
/// malformed entries at startup instead of accepting a partial list and
/// discovering a bad path only when the scheduler samples host pressure.
#[cfg(not(any(kani, verus)))]
fn validate_resource_pressure_paths(value: &str) -> Result<(), ConfigError> {
    let paths: Vec<&str> = value.split(';').map(str::trim).collect();
    if paths.is_empty() || paths.iter().any(|path| path.is_empty()) {
        return Err(ConfigError::Invalid(
            "resource pressure paths must be a semicolon-separated list of non-empty absolute paths".into(),
        ));
    }

    for path in paths {
        if !is_absolute_filesystem_path(path)
            || path.chars().any(char::is_control)
            || path
                .split(['/', '\\'])
                .any(|component| matches!(component, "." | ".."))
        {
            return Err(ConfigError::Invalid(format!(
                "resource pressure path must be a clean absolute path without control characters or dot segments, got {path:?}"
            )));
        }
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn parse_repositories(raw: &str) -> Result<Vec<String>, ConfigError> {
    let mut repositories = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for repo in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !is_repository(repo) {
            return Err(ConfigError::Repository(repo.to_owned()));
        }
        if !seen.insert(repo) {
            return Err(ConfigError::Invalid(format!(
                "duplicate repository configured: {repo}"
            )));
        }
        repositories.push(repo.to_owned());
    }
    Ok(repositories)
}
/// Splits a comma-separated config string into trimmed, non-empty patterns.
/// Used for `gsr_command_blacklist`/`gsr_command_whitelist` — same shape as
/// `parse_repositories` above but without the repo-format check, since
/// these are free-form substrings rather than `owner/repo` pairs.
#[cfg(not(any(kani, verus)))]
fn split_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
#[cfg(not(any(kani, verus)))]
fn value_u8(value: &Option<String>, key: &str, default: u8) -> Result<u8, ConfigError> {
    match value {
        Some(raw) => raw.trim().parse::<u8>().map_err(|_| ConfigError::Integer {
            key: key.to_owned(),
            value: raw.clone(),
        }),
        None => Ok(default),
    }
}

#[cfg_attr(verus, verus_verify(dual_spec, open))]
#[cfg_attr(verus, verus_spec(returns (byte >= b'0' && byte <= b'9')))]
pub(crate) fn is_config_ascii_digit(byte: u8) -> bool {
    byte >= b'0' && byte <= b'9'
}

fn is_positive_decimal_integer(value: &str) -> bool {
    if value.is_empty() {
        return false;
    }

    let mut number = 0_u64;
    for byte in value.bytes() {
        if !is_config_ascii_digit(byte) {
            return false;
        }
        let Some(next) = number
            .checked_mul(10)
            .and_then(|current| current.checked_add(u64::from(byte - b'0')))
        else {
            return false;
        };
        number = next;
    }

    number > 0
}

fn is_positive_u64(value: &str) -> bool {
    // Keep the legacy surrounding-whitespace behavior without delegating to
    // FromStr (whose parser pulls in an unnecessarily expensive proof path).
    let value = value.trim_matches(char::is_whitespace);
    is_positive_decimal_integer(value)
}

#[cfg(not(any(kani, verus)))]
fn is_positive_decimal(value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() || value.starts_with('.') || value.ends_with('.') {
        return false;
    }
    let mut dots = 0;
    let mut digits = 0;
    for byte in value.bytes() {
        match byte {
            b'0'..=b'9' => digits += 1,
            b'.' => {
                dots += 1;
                if dots > 1 {
                    return false;
                }
            }
            _ => return false,
        }
    }
    digits > 0
        && value
            .parse::<f64>()
            .map(|n| n.is_finite() && n > 0.0)
            .unwrap_or(false)
}

#[cfg(not(any(kani, verus)))]
fn is_positive_docker_size(value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() {
        return false;
    }
    let split_at = value
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(value.len());
    let number = &value[..split_at];
    let suffix = value[split_at..].to_ascii_lowercase();
    if !is_positive_decimal(number) {
        return false;
    }
    matches!(
        suffix.as_str(),
        "b" | "k" | "kb" | "m" | "mb" | "g" | "gb" | "t" | "tb" | "p" | "pb"
    )
}

#[cfg(not(any(kani, verus)))]
fn quota_size_bytes(value: &str) -> Option<u64> {
    if value.trim() != value || value.is_empty() {
        return None;
    }
    let split = value
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(value.len());
    let amount = value[..split].parse::<u64>().ok()?;
    let factor = match value[split..].to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" | "kib" => 1024,
        "m" | "mb" | "mib" => 1024u64.pow(2),
        "g" | "gb" | "gib" => 1024u64.pow(3),
        "t" | "tb" | "tib" => 1024u64.pow(4),
        _ => return None,
    };
    amount.checked_mul(factor).filter(|bytes| *bytes > 0)
}

#[cfg(not(any(kani, verus)))]
fn is_valid_quota_size(value: &str) -> bool {
    quota_size_bytes(value).is_some()
}

#[cfg(not(any(kani, verus)))]
fn is_valid_xfs_quota_size(value: &str) -> bool {
    quota_size_bytes(value).is_some_and(|bytes| bytes % 1024 == 0)
}

#[cfg(not(any(kani, verus)))]
fn is_valid_docker_name(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        && value
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
}

#[cfg_attr(verus, verus_verify(dual_spec, open))]
#[cfg_attr(
    verus,
    verus_spec(
        returns ((byte >= b'a' && byte <= b'z') || (byte >= b'A' && byte <= b'Z') || (byte >= b'0' && byte <= b'9')) || matches!(byte, b'_' | b'.' | b'-')
    )
)]
pub(crate) fn is_repository_component_byte(byte: u8) -> bool {
    ((byte >= b'a' && byte <= b'z')
        || (byte >= b'A' && byte <= b'Z')
        || (byte >= b'0' && byte <= b'9'))
        || matches!(byte, b'_' | b'.' | b'-')
}

fn valid_repository_component(part: &str) -> bool {
    !part.is_empty()
        && !matches!(part, "." | "..")
        && part.bytes().all(is_repository_component_byte)
}

fn is_repository(value: &str) -> bool {
    // Scan bytes directly: str::split('/') routes through the standard
    // pattern-search implementation, which is costly for this Kani harness.
    let bytes = value.as_bytes();
    let mut separator = None;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'/' {
            if separator.is_some() {
                return false;
            }
            separator = Some(index);
        }
    }

    let Some(separator) = separator else {
        return false;
    };
    let owner = &value[..separator];
    let repository = &value[separator + 1..];
    valid_repository_component(owner) && valid_repository_component(repository)
}
#[cfg(not(any(kani, verus)))]
fn value_u32(value: &Option<String>, key: &str, default: u32) -> Result<u32, ConfigError> {
    match value {
        Some(v) => v.trim().parse().map_err(|_| ConfigError::Integer {
            key: key.into(),
            value: v.clone(),
        }),
        None => Ok(default),
    }
}
#[cfg(not(any(kani, verus)))]
fn value_u64(value: &Option<String>, key: &str, default: u64) -> Result<u64, ConfigError> {
    match value {
        Some(v) => v.trim().parse().map_err(|_| ConfigError::Integer {
            key: key.into(),
            value: v.clone(),
        }),
        None => Ok(default),
    }
}
#[cfg(not(any(kani, verus)))]
fn parse_bool(key: &str, value: &str) -> Result<bool, ConfigError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(ConfigError::Boolean {
            key: key.into(),
            value: value.into(),
        }),
    }
}
#[cfg(not(any(kani, verus)))]
fn unquote(value: &str) -> String {
    if value.len() >= 2 {
        let b = value.as_bytes();
        if (b[0] == b'"' && b[value.len() - 1] == b'"')
            || (b[0] == b'\'' && b[value.len() - 1] == b'\'')
        {
            return value[1..value.len() - 1].to_owned();
        }
    }
    value.to_owned()
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };
    #[test]
    fn repository_validation_is_strict() {
        assert!(is_repository("owner/repo"));
        assert!(is_repository("owner/repo.name-2_test"));
        assert!(!is_repository("owner"));
        assert!(!is_repository("owner/repo/extra"));
        assert!(!is_repository("owner/repo name"));
        assert!(!is_repository("owner/repo?query"));
        assert!(!is_repository("../repo"));
        assert!(!is_repository("owner/.."));
    }

    #[test]
    fn vault_groups_for_repo_parses_multiple_repos_and_groups() {
        let mut config = Config::default();
        config.vault_group_membership = "owner/a=production,shared;owner/b=staging".to_owned();
        assert_eq!(
            config.vault_groups_for_repo("owner/a"),
            vec!["production", "shared"]
        );
        assert_eq!(config.vault_groups_for_repo("owner/b"), vec!["staging"]);
        assert!(config.vault_groups_for_repo("owner/unlisted").is_empty());
    }

    #[test]
    fn vault_groups_for_repo_skips_malformed_entries() {
        let mut config = Config::default();
        config.vault_group_membership = "malformed-no-equals;owner/a=production".to_owned();
        assert_eq!(config.vault_groups_for_repo("owner/a"), vec!["production"]);
    }

    #[test]
    fn vault_groups_for_repo_handles_empty_membership() {
        let config = Config::default();
        assert!(config.vault_groups_for_repo("owner/a").is_empty());
    }
    #[test]
    fn env_file_does_not_mutate_process_environment() {
        let path = std::env::temp_dir().join(format!(
            "gitrun-config-{}.env",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(&path, "GITRUN_MIN_RUNNERS=2\nGITRUN_MAX_RUNNERS=4\nGITRUN_EPHEMERAL=true\nGITRUN_AUTO_CONTAINER_RECOVERY=false\nGITRUN_CONTAINER_RECOVERY_COOLDOWN=90\n").unwrap();
        let config = Config::from_env_file(&path).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!(config.min_runners, 2);
        assert_eq!(config.max_runners, 4);
        assert!(config.ephemeral);
        assert!(!config.auto_container_recovery);
        assert_eq!(config.container_recovery_cooldown, 90);
    }
    #[test]
    fn example_env_file_parses_and_validates_with_runtime_loader() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/config.example.env");
        let config = Config::from_env_file(&path)
            .expect("config/config.example.env must parse through the production loader");
        config
            .validate()
            .expect("config/config.example.env must satisfy production validation");

        assert!(!config.repositories.is_empty());
        assert_eq!(config.runner_network, "gitrun-runner");
        assert!(config.gsr_docker_socket_hardening);
        assert!(config.runner_rootfs_read_only);
        assert_eq!(config.runner_home_backend, "tmpfs");
    }

    #[test]
    fn example_env_keys_have_runtime_consumers_or_explicit_external_owners() {
        const EXTERNAL_RUNTIME_KEYS: &[&str] = &[
            // These are consumed by the updater CLI/library, not Config.
            "GITRUN_UPDATE_PUBLIC_KEY_HEX",
            "GITRUN_UPDATE_PUBLIC_KEY_ID",
            "GITRUN_UPDATE_SIGNATURE_REQUIRED",
        ];

        let example = include_str!("../../../config/config.example.env");
        let parser = include_str!("config.rs");
        let consumed_by_config: std::collections::BTreeSet<String> = parser
            .split("get(\"")
            .skip(1)
            .filter_map(|tail| tail.split_once('\"').map(|(key, _)| key.to_owned()))
            .collect();
        let external: std::collections::BTreeSet<&str> =
            EXTERNAL_RUNTIME_KEYS.iter().copied().collect();

        let mut unowned = Vec::new();
        for line in example.lines().map(str::trim) {
            let Some((key, _)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.starts_with("GITRUN_")
                && !consumed_by_config.contains(key)
                && !external.contains(key)
            {
                unowned.push(key.to_owned());
            }
        }
        assert!(
            unowned.is_empty(),
            "environment keys in config/config.example.env have no runtime owner: {unowned:?}"
        );
    }

    #[test]
    fn env_file_rejects_duplicate_and_invalid_keys() {
        let dir =
            std::env::temp_dir().join(format!("gitrun-config-duplicate-{}", std::process::id()));
        let _ = fs::remove_file(&dir);
        fs::write(
            &dir,
            "GITRUN_GSR_COMMAND_POLICY_ENABLED=true\nGITRUN_GSR_COMMAND_POLICY_ENABLED=false\n",
        )
        .unwrap();
        assert!(matches!(
            Config::from_env_file(&dir),
            Err(ConfigError::Invalid(_))
        ));
        fs::write(&dir, "=true\n").unwrap();
        assert!(matches!(
            Config::from_env_file(&dir),
            Err(ConfigError::Invalid(_))
        ));
        let _ = fs::remove_file(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn env_file_rejects_symlink_paths() {
        use std::os::unix::fs::symlink;
        let dir =
            std::env::temp_dir().join(format!("gitrun-config-symlink-{}", std::process::id()));
        let target = dir.with_extension("target");
        let _ = fs::remove_file(&dir);
        let _ = fs::remove_file(&target);
        fs::write(&target, "GITRUN_GSR_COMMAND_POLICY_ENABLED=false\n").unwrap();
        symlink(&target, &dir).unwrap();
        assert!(matches!(
            Config::from_env_file(&dir),
            Err(ConfigError::Io(_))
        ));
        let _ = fs::remove_file(&dir);
        let _ = fs::remove_file(&target);
    }

    #[test]
    fn invalid_boolean_is_rejected() {
        assert!(parse_bool("TEST", "maybe").is_err());
    }

    #[test]
    fn environment_numeric_values_are_trimmed_before_parsing() {
        let lookup = std::collections::HashMap::from([
            ("GITRUN_MIN_RUNNERS".to_owned(), " 2 ".to_owned()),
            ("GITRUN_MAX_RUNNERS".to_owned(), " 4 ".to_owned()),
            ("GITRUN_IDLE_TIMEOUT".to_owned(), " 120 ".to_owned()),
            (
                "GITRUN_CONTAINER_RECOVERY_COOLDOWN".to_owned(),
                " 90 ".to_owned(),
            ),
        ]);
        let config = Config::from_lookup(&lookup).unwrap();
        assert_eq!(config.min_runners, 2);
        assert_eq!(config.max_runners, 4);
        assert_eq!(config.idle_timeout, 120);
        assert_eq!(config.container_recovery_cooldown, 90);
    }

    #[test]
    fn malformed_env_line_errors_do_not_echo_possible_secrets() {
        let path = std::env::temp_dir().join(format!(
            "gitrun-config-malformed-{}.env",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(
            &path,
            "GITRUN_MIN_RUNNERS=2\nthis-looks-like-a-secret-token\n",
        )
        .unwrap();
        let error = Config::from_env_file(&path).unwrap_err().to_string();
        fs::remove_file(path).unwrap();

        assert!(error.contains("line 2"));
        assert!(error.contains("expected KEY=VALUE"));
        assert!(!error.contains("this-looks-like-a-secret-token"));
    }

    #[test]
    fn unconfined_sandbox_profiles_require_explicit_unsafe_opt_in() {
        let mut config = Config::default();
        config.runner_seccomp_profile = "unconfined".into();
        assert!(config.validate().is_err());

        config.gsr_allow_unsafe_runner = true;
        assert!(config.validate().is_ok());

        config.gsr_allow_unsafe_runner = false;
        config.runner_seccomp_profile = "default".into();
        config.runner_apparmor_profile = "UNCONFINED".into();
        assert!(config.validate().is_err());

        config.gsr_allow_unsafe_runner = true;
        assert!(config.validate().is_ok());
    }

    #[test]
    fn idle_timeout_must_be_positive() {
        let mut config = Config::default();
        config.idle_timeout = 0;
        assert!(config.validate().is_err());
    }

    #[test]
    fn duplicate_repositories_are_rejected() {
        let mut config = Config::default();
        config.repositories = vec!["owner/repo".into(), "owner/repo".into()];
        assert!(config.validate().is_err());
    }

    #[test]
    fn docker_resource_limits_are_validated() {
        let mut config = Config::default();
        assert!(config.validate().is_ok());

        config.container_cpus = "0".into();
        assert!(config.validate().is_err());
        config.container_cpus = "0.5".into();

        config.container_memory = "banana".into();
        assert!(config.validate().is_err());
        config.container_memory = "1g".into();

        config.container_pids_limit = "0".into();
        assert!(config.validate().is_err());
        config.container_pids_limit = "1024".into();

        // The validator must not accept a trimmed interpretation when the
        // exact string is passed through to Docker as a CLI argument.
        config.container_cpus = " 1 ".into();
        assert!(config.validate().is_err());
        config.container_cpus = "1".into();

        config.container_memory = " 1g ".into();
        assert!(config.validate().is_err());
        config.container_memory = "1g".into();

        config.container_pids_limit = " 1024 ".into();
        assert!(config.validate().is_err());
        config.container_pids_limit = "1024".into();

        config.runner_home_size = " 8g ".into();
        assert!(config.validate().is_err());
        config.runner_home_size = "nope".into();
        assert!(config.validate().is_err());
    }

    #[test]
    fn resource_pressure_paths_require_clean_absolute_paths() {
        let mut config = Config::default();
        assert!(config.validate().is_ok());

        config.resource_pressure_paths = "/var/lib/docker; /var/lib/gitrun".into();
        assert!(config.validate().is_ok());
        assert!(validate_resource_pressure_paths(r"C:\runner\data").is_ok());

        for invalid in [
            "",
            " ; ",
            "/var/lib/docker;",
            "; /var/lib/docker",
            "var/lib/docker",
            "/var/lib/../docker",
            "/var/lib/./docker",
            r"C:\runner\..\data",
            "/var/lib/do\ncker",
        ] {
            config.resource_pressure_paths = invalid.into();
            assert!(
                config.validate().is_err(),
                "resource pressure paths should reject {invalid:?}"
            );
        }
    }

    #[test]
    fn shared_cache_volume_name_is_validated() {
        let mut config = Config::default();
        config.shared_cache_volume = "gitrun-cache.prod-1".into();
        assert!(config.validate().is_ok());
        config.shared_cache_volume = "gitrun/cache".into();
        assert!(config.validate().is_err());
    }

    #[test]
    fn container_update_time_is_validated() {
        assert!(validate_time("03:00").is_ok());
        assert!(validate_time("23:59").is_ok());
        assert!(validate_time("24:00").is_err());
        assert!(validate_time("3:00").is_err());
    }

    #[test]
    fn zero_minimum_runner_pool_is_allowed() {
        let mut config = Config::default();
        config.min_runners = 0;
        config.max_runners = 1;
        assert!(config.validate().is_ok());
    }

    #[test]
    fn github_app_ids_must_be_positive_decimal_integers() {
        let mut config = Config::default();
        config.github_app_id = "abc".into();
        config.github_app_installation_id = "456".into();
        config.github_app_private_key_path = "/tmp/github-app.pem".into();
        assert!(config.validate().is_err());

        config.github_app_id = "123".into();
        config.github_app_installation_id = "12/../../evil".into();
        assert!(config.validate().is_err());

        config.github_app_installation_id = "0".into();
        assert!(config.validate().is_err());

        config.github_app_installation_id = "456".into();
        assert!(config.validate().is_ok());
    }

    #[test]
    fn default_config_validates() {
        Config::default().validate().unwrap();
    }

    #[test]
    fn legacy_windows_hyperv_setting_does_not_gate_linux_server_validation() {
        let mut config = Config::default();
        config.runner_windows_hyperv_isolation = false;
        assert!(config.validate().is_ok());
    }

    #[test]
    fn sandbox_defaults_are_hardened() {
        let config = Config::default();
        assert!(config.runner_rootfs_read_only);
        assert_eq!(config.runner_home_backend, "tmpfs");
    }

    #[test]
    fn danger_gate_blocks_disabling_runner_sandbox_controls() {
        let mut config = Config::default();
        config.runner_rootfs_read_only = false;
        assert!(config.validate().is_err());

        config.runner_rootfs_read_only = true;
        config.gsr_allow_unsafe_runner = true;
        assert!(config.validate().is_ok());
    }

    #[test]
    fn bounded_tmpfs_runner_home_is_compatible_with_read_only_root() {
        let mut config = Config::default();
        config.runner_home_backend = "tmpfs".into();
        assert!(config.runner_rootfs_read_only);
        assert!(config.validate().is_ok());

        config.runner_home_backend = "volume".into();
        assert!(config.validate().is_err());
    }

    #[test]
    fn quota_backends_reject_decimal_sizes_but_accept_integer_sizes() {
        let mut config = Config::default();
        config.runner_home_backend = "xfs".into();
        config.runner_home_size = "1.5g".into();
        assert!(config.validate().is_err());
        config.runner_home_size = "1536m".into();
        assert!(
            config.validate().is_err(),
            "XFS runner homes are disabled; only bounded tmpfs is accepted"
        );
        config.runner_home_size = "1073741825".into();
        assert!(
            config.validate().is_err(),
            "XFS quota sizes must be KiB-aligned"
        );

        config.runner_home_backend = "btrfs".into();
        config.runner_home_size = "1536m".into();
        assert!(config.validate().is_err());
    }

    #[test]
    fn legacy_volume_backend_is_migrated_to_bounded_tmpfs() {
        let lookup = std::collections::HashMap::from([(
            "GITRUN_RUNNER_HOME_BACKEND".to_owned(),
            "volume".to_owned(),
        )]);
        let config = Config::from_lookup(&lookup).unwrap();
        assert_eq!(config.runner_home_backend, "tmpfs");
        assert!(config.validate().is_ok());
    }

    #[test]
    fn danger_gate_blocks_disabling_hardening_without_explicit_opt_in() {
        let mut config = Config::default();
        config.gsr_docker_socket_hardening = false;
        assert!(config.validate().is_err());
        config.gsr_allow_unsafe_runner = true;
        assert!(config.validate().is_ok());
    }

    #[test]
    fn violation_action_string_is_validated() {
        let mut config = Config::default();
        config.gsr_violation_action = "not-a-real-action".into();
        assert!(config.validate().is_err());
        config.gsr_violation_action = "log_only".into();
        assert!(config.validate().is_ok());
    }

    #[test]
    fn command_policy_respects_master_switch() {
        let mut config = Config::default();
        assert!(config.command_policy().is_some());
        assert!(config.execute_command_policy().is_some());
        config.gsr_command_policy_enabled = false;
        assert!(config.command_policy().is_none());
        assert!(config.execute_command_policy().is_none());
    }

    #[test]
    fn command_policy_builds_lists_from_csv_fields() {
        let mut config = Config::default();
        config.gsr_command_blacklist_enabled = true;
        config.gsr_command_blacklist = "rm -rf, curl evil.com ".into();
        let policy = config.command_policy().unwrap();
        assert!(matches!(
            policy.evaluate("rm -rf /tmp"),
            crate::command_policy::Decision::Denied { .. }
        ));
        assert_eq!(
            policy.evaluate("cargo build"),
            crate::command_policy::Decision::Allowed
        );
    }

    #[test]
    fn execute_command_whitelist_is_separate_from_runner_whitelist() {
        let lookup = std::collections::HashMap::from([
            (
                "GITRUN_GSR_EXECUTE_COMMAND_WHITELIST_ENABLED".to_owned(),
                "true".to_owned(),
            ),
            (
                "GITRUN_GSR_EXECUTE_COMMAND_WHITELIST".to_owned(),
                "git status,cargo build".to_owned(),
            ),
        ]);
        let config = Config::from_lookup(&lookup).unwrap();

        let runner_policy = config.command_policy().unwrap();
        assert!(!runner_policy.user_whitelist.enabled);

        let execute_policy = config.execute_command_policy().unwrap();
        assert!(execute_policy.user_whitelist.enabled);
        assert_eq!(
            execute_policy.evaluate("git status"),
            crate::command_policy::Decision::Allowed
        );
        assert!(matches!(
            execute_policy.evaluate("curl https://example.invalid"),
            crate::command_policy::Decision::Denied { .. }
        ));
    }

    #[test]
    fn env_file_loads_gsr_fields() {
        let path = std::env::temp_dir().join(format!(
            "gitrun-config-gsr-{}.env",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(&path, "GITRUN_GSR_COMMAND_WHITELIST_ENABLED=true\nGITRUN_GSR_COMMAND_WHITELIST=cargo,npm\nGITRUN_GSR_VIOLATION_ACTION=kill_and_ban\n").unwrap();
        let config = Config::from_env_file(&path).unwrap();
        fs::remove_file(path).unwrap();
        assert!(config.gsr_command_whitelist_enabled);
        assert_eq!(config.gsr_command_whitelist, "cargo,npm");
        assert_eq!(
            config.violation_action(),
            crate::command_policy::ViolationAction::KillAndBan
        );
    }

    #[test]
    fn zizmor_enabled_requires_license_acceptance() {
        let mut config = Config::default();
        config.gsr_zizmor_enabled = true;
        assert!(config.validate().is_err());
        config.gsr_zizmor_license_accepted = true;
        assert!(config.validate().is_ok());
    }
}

#[cfg(kani)]
mod kani_verification {
    use super::{
        is_config_ascii_digit, is_positive_decimal_integer, is_positive_u64, is_repository,
        is_repository_component_byte, valid_repository_component,
    };

    #[kani::proof]
    fn ascii_digit_classifier_is_exact() {
        let byte: u8 = kani::any();
        assert_eq!(is_config_ascii_digit(byte), (byte >= b'0' && byte <= b'9'));
    }

    #[kani::proof]
    fn repository_component_byte_alphabet_is_exact() {
        let byte: u8 = kani::any();
        let expected = ((byte >= b'a' && byte <= b'z')
            || (byte >= b'A' && byte <= b'Z')
            || (byte >= b'0' && byte <= b'9'))
            || matches!(byte, b'_' | b'.' | b'-');
        assert_eq!(is_repository_component_byte(byte), expected);
    }

    #[kani::proof]
    #[kani::unwind(32)]
    fn config_id_and_repository_boundaries_are_exact() {
        assert!(is_positive_decimal_integer("1"));
        assert!(is_positive_decimal_integer("0001"));
        assert!(is_positive_decimal_integer("18446744073709551615"));
        assert!(!is_positive_decimal_integer(""));
        assert!(!is_positive_decimal_integer("0"));
        assert!(!is_positive_decimal_integer("0000"));
        assert!(!is_positive_decimal_integer("+1"));
        assert!(!is_positive_decimal_integer("-1"));
        assert!(!is_positive_decimal_integer("1 "));
        assert!(!is_positive_decimal_integer("18446744073709551616"));
        assert!(is_positive_u64(" 1 "));
        assert!(is_positive_u64("\t0001\n"));
        assert!(!is_positive_u64("0"));
        assert!(!is_positive_u64(" 0 "));
        assert!(!is_positive_u64("+1"));
        assert!(!is_positive_u64("18446744073709551616"));
        assert!(valid_repository_component("owner"));
        assert!(valid_repository_component("repo.name_1"));
        assert!(!valid_repository_component(""));
        assert!(!valid_repository_component("."));
        assert!(!valid_repository_component(".."));
        assert!(!valid_repository_component("owner/repo"));
        assert!(is_repository("owner/repo"));
        assert!(is_repository("owner/repo.name_1"));
        assert!(!is_repository(""));
        assert!(!is_repository("owner"));
        assert!(!is_repository("/repo"));
        assert!(!is_repository("owner/"));
        assert!(!is_repository("owner/repo/extra"));
        assert!(!is_repository("../repo"));
    }
}

#[cfg(verus)]
mod verus_verification {
    use super::{is_config_ascii_digit, is_repository_component_byte};
    use vstd::prelude::*;

    verus! {
        proof fn ascii_digit_classifier_is_exact(byte: u8)
            ensures
                is_config_ascii_digit(byte) == (byte >= b'0' && byte <= b'9'),
        {
        }

        proof fn repository_component_byte_alphabet_is_exact(byte: u8)
            ensures
                is_repository_component_byte(byte)
                    == (((byte >= b'a' && byte <= b'z') || (byte >= b'A' && byte <= b'Z') || (byte >= b'0' && byte <= b'9')) || matches!(byte, b'_' | b'.' | b'-')),
        {
        }
    }
}

#[cfg(kani)]
#[allow(dead_code)]
fn main() {}

#[cfg(verus)]
fn main() {}
