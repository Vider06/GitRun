//! Runtime command policy for what may execute inside a runner container.
//!
//! Enforcement model: three independent layers, each with its own explicit
//! switch so deployments can choose the appropriate policy strictness:
//!
//! 1. **Baseline blacklist** (`gsr_command_baseline_blacklist_enabled`,
//!    default **on**) — built-in commands/patterns covering
//!    well-known container-escape and credential-theft vectors (`sudo`,
//!    raw `mount`, `ptrace`-capable debuggers, cloud metadata endpoint
//!    access, etc.). This is deliberately not exhaustive — it is a safety
//!    net, not a sandbox — but on by default because these commands have
//!    essentially no legitimate use in a CI job and blocking them costs
//!    nothing for the common case.
//! 2. **User blacklist** (`gsr_command_blacklist_enabled`, default off) —
//!    operator-supplied additional patterns, on top of (or instead of, if
//!    baseline is turned off) our list.
//! 3. **User whitelist** (`gsr_command_whitelist_enabled`, default off) —
//!    if enabled, ONLY commands matching the whitelist are allowed, full
//!    stop; this is the strictest mode and is expected to need real
//!    per-repo tuning, hence off by default.
//!
//! All three can be on simultaneously: a command is allowed only if it
//! passes whitelist (when enabled) AND is not caught by either enabled
//! blacklist. Blacklists use case-insensitive substring matching against a
//! whitespace-normalized command line — intentionally simple (see
//! `CommandPolicy::evaluate`) rather than a shell parser, because a job's
//! command line is already attacker-influenced text and a parser is itself
//! an attack surface. Whitelist entries must match the executable and its
//! initial arguments, never an arbitrary later substring, preventing an
//! unrelated executable from being authorized by its arguments. This still
//! trades some false negatives (obfuscated invocations) for a policy that is
//! easy to audit and cannot itself be exploited via crafted input.

#[cfg(verus)]
use vstd::contrib::exec_spec::*;
#[cfg(verus)]
use vstd::prelude::*;

#[cfg(not(any(kani, verus)))]
use serde::{Deserialize, Serialize};

/// One configured policy list: a set of patterns plus whether the list is
/// active at all. Kept as plain `Vec<String>` (not compiled regex) so the
/// list can be shown back to an operator in the dashboard unchanged and so
/// `gitrun-core` doesn't need a regex dependency for something substring
/// matching already covers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg(not(any(kani, verus)))]
pub struct PatternList {
    pub enabled: bool,
    pub patterns: Vec<String>,
}

#[cfg(not(any(kani, verus)))]
impl PatternList {
    pub fn new(enabled: bool, patterns: Vec<String>) -> Self {
        Self { enabled, patterns }
    }

    /// True if `enabled` and the normalized command contains a pattern at token boundaries.
    ///
    /// Whitespace is normalized before matching so equivalent shell spellings
    /// such as `sudo rm`, `sudo\\trm`, and multi-line scripts cannot bypass
    /// a configured pattern merely by changing horizontal/vertical whitespace.
    fn matches(&self, command_normalized: &str) -> Option<&str> {
        if !self.enabled {
            return None;
        }
        self.patterns.iter().map(String::as_str).find(|pattern| {
            let pattern = normalize_command(pattern);
            contains_pattern_at_token_boundaries(command_normalized, &pattern)
        })
    }
}

/// What GSR should do when `CommandPolicy::evaluate` returns `Denied`.
/// Configured via `Config::gsr_violation_action`; see that field's doc
/// comment for the operator-facing string values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(all(not(kani), not(verus)), derive(Serialize, Deserialize))]
#[cfg_attr(verus, verus_verify)]
pub enum ViolationAction {
    /// Log the event but let the job continue. Useful for dry-running a
    /// new policy before enforcing it.
    LogOnly,
    /// Kill the offending runner container and mark the job as failed.
    /// The default, and the only reasonable choice when a real escape
    /// attempt (not just a policy violation) is suspected.
    Kill,
    /// Kill the container AND temporarily refuse new runners for the same
    /// repo, until an operator clears it. For repeat offenders or a repo
    /// that's actively under attack rather than a one-off bad command.
    KillAndBan,
}

#[cfg(verus)]
verus! {
    exec_spec_verified! {
        pub open spec fn violation_action_tag(value: Seq<u8>) -> u8 {
            if value.len() == 8
                && value[0usize as int] == b'l'
                && value[1usize as int] == b'o'
                && value[2usize as int] == b'g'
                && value[3usize as int] == b'_'
                && value[4usize as int] == b'o'
                && value[5usize as int] == b'n'
                && value[6usize as int] == b'l'
                && value[7usize as int] == b'y'
            {
                0
            } else if value.len() == 12
                && value[0usize as int] == b'k'
                && value[1usize as int] == b'i'
                && value[2usize as int] == b'l'
                && value[3usize as int] == b'l'
                && value[4usize as int] == b'_'
                && value[5usize as int] == b'a'
                && value[6usize as int] == b'n'
                && value[7usize as int] == b'd'
                && value[8usize as int] == b'_'
                && value[9usize as int] == b'b'
                && value[10usize as int] == b'a'
                && value[11usize as int] == b'n'
            {
                2
            } else {
                1
            }
        }
    }
}

impl ViolationAction {
    /// Shared byte-oriented implementation. Runtime and Verus use the
    /// same byte-level decision; the Verus executable is generated from a
    /// sequence specification with a proved correspondence.
    #[cfg(not(verus))]
    pub fn from_config_bytes(value: &[u8]) -> Self {
        if value == b"log_only" {
            Self::LogOnly
        } else if value == b"kill_and_ban" {
            Self::KillAndBan
        } else {
            Self::Kill
        }
    }

    #[cfg(verus)]
    #[verus_spec(
        returns
            if violation_action_tag(value@) == 0 {
                Self::LogOnly
            } else if violation_action_tag(value@) == 2 {
                Self::KillAndBan
            } else {
                Self::Kill
            }
    )]
    pub fn from_config_bytes(value: &[u8]) -> Self {
        match exec_violation_action_tag(value) {
            0 => Self::LogOnly,
            2 => Self::KillAndBan,
            _ => Self::Kill,
        }
    }

    #[cfg(not(verus))]
    pub fn from_config_str(value: &str) -> Self {
        Self::from_config_bytes(value.as_bytes())
    }

    #[cfg_attr(verus, verus_verify(dual_spec, open))]
    pub fn as_config_str(self) -> &'static str {
        match self {
            Self::LogOnly => "log_only",
            Self::Kill => "kill",
            Self::KillAndBan => "kill_and_ban",
        }
    }
}

/// Result of evaluating one command line against the active policy.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub enum Decision {
    Allowed,
    /// Carries which list and which pattern caused the denial, for the
    /// security event message (see `gitrun-gsr`) — an operator debugging
    /// "why did my build get killed" needs the exact match, not just
    /// "denied".
    Denied {
        reason: String,
    },
}

/// Parse a GitDockRun Execute command into direct argv without invoking a shell.
///
/// The command-policy evaluator is intentionally not a shell parser. This
/// restricted grammar accepts one bare executable name plus plain
/// whitespace-separated arguments, with no shell metacharacters, executable
/// paths, or control characters. Requiring a bare name prevents a whitelist
/// entry such as `cargo` from matching a job-controlled `./cargo` executable
/// in the writable runner directory. The container's executable search path
/// must remain root-owned; the runner image enforces that for toolchain paths.
/// Complex scripts should be checked into the workflow/repository and launched
/// as normal Actions steps, where GSR supervises each actual exec.
#[cfg(not(any(kani, verus)))]
fn is_interpreter_or_command_wrapper(name: &str) -> bool {
    // GitDockRun Execute is not a shell/script API. Docker exec is started
    // outside the long-lived runner's GSR ptrace tree, so a script interpreter
    // or dispatcher here could run unobserved child commands despite the
    // one-command grammar. Complex scripts belong in normal Actions steps.
    const BLOCKED: &[&str] = &[
        "sh",
        "bash",
        "dash",
        "ash",
        "zsh",
        "fish",
        "ksh",
        "csh",
        "tcsh",
        "pwsh",
        "powershell",
        "cmd",
        "command",
        "builtin",
        "env",
        "python",
        "python2",
        "python3",
        "pypy",
        "perl",
        "ruby",
        "node",
        "nodejs",
        "deno",
        "bun",
        "php",
        "lua",
        "awk",
        "gawk",
        "mawk",
        "busybox",
        "tclsh",
        "wish",
        "julia",
        "rscript",
        "qjs",
        "quickjs",
        "jshell",
        "jsc",
        "wasmtime",
        "wasmer",
        "dotnet-script",
        "xargs",
        "find",
        "timeout",
        "nice",
        "nohup",
        "stdbuf",
        "setsid",
        "flock",
        "parallel",
        "sudo",
        "su",
        "doas",
        "pkexec",
        "runuser",
        "setpriv",
        "nsenter",
        "unshare",
        "chroot",
    ];
    let normalized = name.to_ascii_lowercase();
    if BLOCKED.contains(&normalized.as_str()) {
        return true;
    }

    // Runtime packages often ship versioned executable names (python3.11,
    // perl5.38, ruby3.3, nodejs, php8.2). Exact-name blocking alone lets those
    // launch arbitrary workflow-controlled scripts outside the GSR tracee
    // process tree. Restrict prefixes only for interpreter families, avoiding
    // broad matching for ordinary utilities.
    const BLOCKED_VERSIONED_PREFIXES: &[&str] = &[
        "python",
        "pypy",
        "perl",
        "ruby",
        "node",
        "php",
        "powershell",
        "pwsh",
        "busybox",
        "tclsh",
        "wish",
    ];
    BLOCKED_VERSIONED_PREFIXES
        .iter()
        .any(|prefix| normalized.starts_with(prefix))
}

#[cfg_attr(verus, verus_verify(dual_spec, open))]
#[cfg_attr(
    verus,
    verus_spec(
        returns
            (byte >= b'a' && byte <= b'z')
                || (byte >= b'A' && byte <= b'Z')
                || (byte >= b'0' && byte <= b'9')
                || matches!(
                    byte,
                    b' ' | b'_' | b'.' | b'/' | b':' | b'@' | b'%' | b'+' | b'=' | b',' | b'-'
                )
    )
)]
pub(crate) fn is_simple_command_byte(byte: u8) -> bool {
    (byte >= b'a' && byte <= b'z')
        || (byte >= b'A' && byte <= b'Z')
        || (byte >= b'0' && byte <= b'9')
        || matches!(
            byte,
            b' ' | b'_' | b'.' | b'/' | b':' | b'@' | b'%' | b'+' | b'=' | b',' | b'-'
        )
}

#[cfg(not(any(kani, verus)))]
pub fn parse_simple_command(command: &str) -> Result<Vec<String>, &'static str> {
    if command.trim().is_empty() {
        return Err("command must not be empty");
    }
    if command.bytes().any(|byte| !is_simple_command_byte(byte)) {
        return Err(
            "GitDockRun Execute accepts one simple command with plain arguments; shell operators, quoting, expansion, redirection and control characters are not allowed",
        );
    }
    // Execute tokens directly with Docker, not through a shell. The accepted
    // grammar has no quoting, so literal-space splitting is unambiguous and
    // tabs/newlines have already been rejected above.
    let argv: Vec<String> = command
        .split(' ')
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect();
    if argv.is_empty() {
        return Err("command must not be empty");
    }
    if argv[0].contains('/') || argv[0] == "." || argv[0] == ".." {
        return Err(
            "GitDockRun Execute requires a bare executable name; paths in the executable slot are not allowed",
        );
    }
    if is_interpreter_or_command_wrapper(&argv[0]) {
        return Err(
            "GitDockRun Execute does not accept shells, interpreters or command-dispatch wrappers; run scripts as normal workflow steps",
        );
    }
    Ok(argv)
}

#[cfg(not(any(kani, verus)))]
pub fn validate_simple_shell_command(command: &str) -> Result<(), &'static str> {
    parse_simple_command(command).map(|_| ())
}

/// The full command policy: baseline (ours) + user blacklist + user
/// whitelist, each independently togglable. Construct via
/// `CommandPolicy::from_config` in normal use; the fields are public so
/// tests (and the dashboard, which needs to display current state) can
/// build one directly without going through `Config`.
#[derive(Debug, Clone)]
#[cfg(not(any(kani, verus)))]
pub struct CommandPolicy {
    pub baseline_blacklist: PatternList,
    pub user_blacklist: PatternList,
    pub user_whitelist: PatternList,
}

#[cfg(not(any(kani, verus)))]
impl CommandPolicy {
    /// Evaluate a conventional command string whose first token is the
    /// executable and whose remaining tokens are its operational arguments.
    /// Callers that already have an argv vector should use
    /// `evaluate_invocation` instead of reconstructing this representation.
    pub fn evaluate(&self, command: &str) -> Decision {
        let tokens = normalize_command_whitespace(command)
            .split(' ')
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let Some(executable) = tokens.first() else {
            return self.evaluate_invocation("", &[]);
        };
        self.evaluate_invocation(executable, &tokens[1..])
    }

    /// Evaluate one exec operation without flattening executable identity,
    /// `argv[0]`, and operational arguments into an ambiguous command string.
    /// `executable` comes from the exec pathname; `arguments` contains only
    /// `argv[1..]`. In particular, tracee-controlled `argv[0]` is never consulted
    /// for whitelist authorization.
    pub fn evaluate_invocation(&self, executable: &str, arguments: &[String]) -> Decision {
        let command = std::iter::once(executable)
            .chain(arguments.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        let blacklist_command = normalize_command(&command);

        if let Some(pattern) = self.baseline_blacklist.matches(&blacklist_command) {
            return Decision::Denied {
                reason: format!("matched baseline blacklist pattern {pattern:?}"),
            };
        }
        if let Some(pattern) = self.user_blacklist.matches(&blacklist_command) {
            return Decision::Denied {
                reason: format!("matched user blacklist pattern {pattern:?}"),
            };
        }
        if self.user_whitelist.enabled {
            let allowed = self
                .user_whitelist
                .patterns
                .iter()
                .any(|pattern| whitelist_invocation_matches(pattern, executable, arguments));
            if !allowed {
                return Decision::Denied {
                    reason: "command not present in whitelist".into(),
                };
            }
        }
        Decision::Allowed
    }

    /// Evaluate an execve call while retaining the tracee-controlled `argv[0]`.
    /// Multicall dispatchers can change behavior based on `argv[0]`, so it is
    /// included in blacklist inspection and must identify the same executable
    /// basename before a whitelist can authorize the invocation.
    pub fn evaluate_execve(
        &self,
        executable: &str,
        argv0: Option<&str>,
        arguments: &[String],
    ) -> Decision {
        let argv0 = argv0.unwrap_or_default();
        let full_command = std::iter::once(executable)
            .chain(std::iter::once(argv0))
            .chain(arguments.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        let normalized = normalize_command(&full_command);
        if let Some(pattern) = self.baseline_blacklist.matches(&normalized) {
            return Decision::Denied {
                reason: format!("matched baseline blacklist pattern {pattern:?}"),
            };
        }
        if let Some(pattern) = self.user_blacklist.matches(&normalized) {
            return Decision::Denied {
                reason: format!("matched user blacklist pattern {pattern:?}"),
            };
        }
        let executable_name = executable.rsplit('/').next().unwrap_or(executable);
        let argv0_name = argv0.rsplit('/').next().unwrap_or(argv0);
        if self.user_whitelist.enabled && argv0_name != executable_name {
            return Decision::Denied {
                reason: "argv[0] changes executable dispatch identity".into(),
            };
        }
        if self.user_whitelist.enabled
            && !self
                .user_whitelist
                .patterns
                .iter()
                .any(|pattern| whitelist_invocation_matches(pattern, executable, arguments))
        {
            return Decision::Denied {
                reason: "command not present in whitelist".into(),
            };
        }
        Decision::Allowed
    }
}

/// Match a pattern without accepting it as an arbitrary substring of a larger
/// identifier. Punctuation-delimited indicators (URLs, paths and flags) can
/// still match inside a command line; alphanumeric/underscore boundaries
/// prevent cases such as `nsentering` or `ptraceable` from triggering.
#[cfg(not(any(kani, verus)))]
fn contains_pattern_at_token_boundaries(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }

    haystack.match_indices(needle).any(|(start, matched)| {
        let end = start + matched.len();
        let starts_with_word = needle
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let ends_with_word = needle
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let left_boundary = !starts_with_word
            || haystack[..start]
                .chars()
                .next_back()
                .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
        let right_boundary = !ends_with_word
            || haystack[end..]
                .chars()
                .next()
                .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
        left_boundary && right_boundary
    })
}

/// Canonicalize shell whitespace without attempting to parse shell syntax.
#[cfg(not(any(kani, verus)))]
fn normalize_command_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Normalize ASCII case only for blacklist matching, whose documented
/// semantics are intentionally case-insensitive.
#[cfg(not(any(kani, verus)))]
fn normalize_command(value: &str) -> String {
    normalize_command_whitespace(value).to_ascii_lowercase()
}

/// A whitelist entry must describe the executable and, when present,
/// its initial arguments. It must not match a phrase that appears only in a
/// later argument (for example, a Python script whose filename contains
/// `cargo build --release`).
#[cfg(not(any(kani, verus)))]
fn whitelist_executable_name(executable: &str) -> Option<&str> {
    if executable.is_empty() {
        return None;
    }

    // Relative execve paths are resolved from the caller's working directory,
    // not searched through PATH. A workflow can create "./cargo" under its
    // writable workspace; comparing only the basename would turn that file
    // into an allowlisted executable.
    let path = std::path::Path::new(executable);
    if !executable.contains('/') {
        return Some(executable);
    }
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return None;
    }

    // These are the runner image's root-controlled executable roots. The
    // Dockerfile must keep them non-writable by user runner; repository,
    // workspace, home, temporary and relative paths are not whitelistable by
    // basename. Fully qualified command paths still need to live under a
    // trusted root so a policy cannot bless an arbitrary user-controlled file.
    const TRUSTED_EXECUTABLE_ROOTS: &[&str] = &[
        "/bin",
        "/usr/bin",
        "/usr/local/bin",
        "/sbin",
        "/usr/sbin",
        "/opt/cargo/bin",
        "/opt/rustup/toolchains",
        "/opt/microsoft/powershell",
    ];
    if !TRUSTED_EXECUTABLE_ROOTS
        .iter()
        .any(|root| path.starts_with(root))
    {
        return None;
    }

    path.file_name().and_then(std::ffi::OsStr::to_str)
}

#[cfg(not(any(kani, verus)))]
fn whitelist_invocation_matches(pattern: &str, executable: &str, arguments: &[String]) -> bool {
    let pattern = normalize_command_whitespace(pattern);
    if pattern.is_empty() {
        return false;
    }

    let pattern_tokens = pattern.split(' ').collect::<Vec<_>>();
    let Some(executable_name) = whitelist_executable_name(executable) else {
        return false;
    };
    if executable_name != pattern_tokens[0] {
        return false;
    }

    // The executable path is authoritative. argv[0] is deliberately absent
    // from this interface; only actual operational arguments are compared.
    let expected_args = &pattern_tokens[1..];
    arguments.len() >= expected_args.len()
        && arguments
            .iter()
            .take(expected_args.len())
            .map(String::as_str)
            .eq(expected_args.iter().copied())
}
/// Our shipped baseline: commands/patterns with essentially no legitimate
/// use inside a CI job container, chosen to cover the vectors most
/// commonly seen in self-hosted-runner compromise write-ups — privilege
/// escalation, raw mount/namespace manipulation, ptrace-based process
/// injection, and reaching cloud provider credential-metadata endpoints
/// (a standard pivot once *any* code execution is achieved on a runner
/// with cloud IAM access). Not a substitute for the Docker-level hardening
/// in `gitrun-gsr::hardening` — this is the second layer, not the only one.
///
/// Deliberately conservative: every entry here either has no reason to
/// appear in a normal build/test/deploy job, or (like `docker run
/// --privileged`) is far more often malicious than not even though the
/// runner does have legitimate Docker access via the mounted socket.
#[cfg(not(any(kani, verus)))]
pub fn baseline_patterns() -> Vec<String> {
    [
        // Privilege escalation
        "sudo ",
        "su -",
        "pkexec",
        "doas ",
        // Namespace / mount manipulation (container escape primitives)
        "nsenter",
        "unshare",
        "mount ",
        "mount --bind",
        "chroot ",
        "/proc/1/root",
        "/proc/1/ns/",
        // ptrace-capable process injection / debugging of other processes
        "gdb -p",
        "strace -p",
        "ptrace",
        // Escaping via the mounted Docker socket into a privileged/host-mount container
        "docker run --privileged",
        "docker run -it --privileged",
        "--cap-add=sys_admin",
        "--pid=host",
        "--net=host",
        "-v /:/host",
        "-v /:/mnt/host",
        // Cloud metadata endpoints: the standard credential-theft pivot
        // once code runs on a cloud-hosted runner.
        "169.254.169.254",
        "metadata.google.internal",
        "metadata.azure.com",
        // Kernel module loading
        "insmod ",
        "modprobe ",
        // Rewriting the runner's own registration/audit trail
        "history -c",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn baseline_only() -> CommandPolicy {
        CommandPolicy {
            baseline_blacklist: PatternList::new(true, baseline_patterns()),
            user_blacklist: PatternList::default(),
            user_whitelist: PatternList::default(),
        }
    }

    #[test]
    fn simple_shell_command_validator_rejects_compound_commands_and_expansion() {
        for command in [
            "",
            "   ",
            "cargo test; sudo sh",
            "cargo test && curl example.com",
            "cargo test | sh",
            "cargo test > /workspace/out",
            "cargo test $(id)",
            "cargo test \\$(id)",
            "python -c 'import os'",
            "echo `id`",
            "echo $HOME",
            "echo first\necho second",
            "echo first\techo second",
        ] {
            assert!(
                validate_simple_shell_command(command).is_err(),
                "dangerous shell syntax unexpectedly accepted: {command:?}"
            );
        }
    }

    #[test]
    fn simple_command_parser_returns_direct_argv_without_a_shell() {
        assert_eq!(
            parse_simple_command("cargo  build --release").unwrap(),
            vec![
                "cargo".to_owned(),
                "build".to_owned(),
                "--release".to_owned()
            ]
        );
        assert_eq!(
            parse_simple_command("git status --short").unwrap(),
            vec!["git".to_owned(), "status".to_owned(), "--short".to_owned()]
        );
        assert!(parse_simple_command("/usr/bin/git status --short").is_err());
        assert!(parse_simple_command("./cargo build").is_err());
        assert!(parse_simple_command("../bin/cargo build").is_err());
        assert!(parse_simple_command("cargo test; echo injected").is_err());
    }

    #[test]
    fn simple_command_parser_rejects_interpreters_and_command_wrappers() {
        for command in [
            "sh -c id",
            "bash -c id",
            "dash /tmp/payload.sh",
            "python3 /tmp/payload.py",
            "python3.11 /tmp/payload.py",
            "perl5.38 /tmp/payload.pl",
            "ruby3.3 /tmp/payload.rb",
            "node -e console.log",
            "nodejs /tmp/payload.js",
            "php8.2 /tmp/payload.php",
            "pwsh -File /tmp/payload.ps1",
            "busybox.static sh -c id",
            "env bash -c id",
            "busybox sh -c id",
            "xargs sh -c id",
            "find . -exec id",
            "timeout 5 bash -c id",
            "nice bash -c id",
            "nohup sh -c id",
            "stdbuf -o0 bash -c id",
            "setsid sh -c id",
            "flock /tmp/lock sh -c id",
            "parallel sh -c id",
            "sudo id",
            "nsenter -t 1",
            "CHROOT /tmp/root",
        ] {
            assert!(
                parse_simple_command(command).is_err(),
                "interpreter/wrapper unexpectedly accepted: {command:?}"
            );
        }
    }

    #[test]
    fn simple_shell_command_validator_allows_plain_executable_and_arguments() {
        for command in [
            "cargo build --release",
            "git status --short",
            "curl https://example.com/path",
            "docker image inspect gitrun-runner:latest",
            "git -c core.safecrlf=true status",
        ] {
            assert!(
                validate_simple_shell_command(command).is_ok(),
                "ordinary command unexpectedly rejected: {command:?}"
            );
        }
    }

    #[test]
    fn baseline_blocks_sudo() {
        let policy = baseline_only();
        assert!(matches!(
            policy.evaluate("sudo rm -rf /"),
            Decision::Denied { .. }
        ));
    }

    #[test]
    fn baseline_blocks_metadata_endpoint() {
        let policy = baseline_only();
        assert!(matches!(
            policy.evaluate("curl http://169.254.169.254/latest/meta-data/"),
            Decision::Denied { .. }
        ));
    }

    #[test]
    fn baseline_allows_ordinary_build_command() {
        let policy = baseline_only();
        assert_eq!(policy.evaluate("cargo build --release"), Decision::Allowed);
    }

    #[test]
    fn blacklist_does_not_match_dangerous_name_inside_unrelated_identifier() {
        let policy = baseline_only();
        assert_eq!(policy.evaluate("echo nsentering"), Decision::Allowed);
        assert_eq!(policy.evaluate("echo ptraceable"), Decision::Allowed);
        assert_eq!(
            policy.evaluate("echo metadata.google.internalish"),
            Decision::Allowed
        );
        assert!(matches!(
            policy.evaluate("curl http://169.254.169.254/latest/meta-data/"),
            Decision::Denied { .. }
        ));
        assert!(matches!(
            policy.evaluate("nsenter --target 1 --mount"),
            Decision::Denied { .. }
        ));
    }

    #[test]
    fn disabled_baseline_allows_everything_it_would_otherwise_block() {
        let policy = CommandPolicy {
            baseline_blacklist: PatternList::new(false, baseline_patterns()),
            user_blacklist: PatternList::default(),
            user_whitelist: PatternList::default(),
        };
        assert_eq!(policy.evaluate("sudo rm -rf /"), Decision::Allowed);
    }

    #[test]
    fn user_blacklist_is_independent_of_baseline() {
        let policy = CommandPolicy {
            baseline_blacklist: PatternList::new(false, baseline_patterns()),
            user_blacklist: PatternList::new(true, vec!["rm -rf".into()]),
            user_whitelist: PatternList::default(),
        };
        // baseline off, so sudo alone passes...
        assert_eq!(policy.evaluate("sudo ls"), Decision::Allowed);
        // ...but the user's own pattern still fires regardless.
        assert!(matches!(
            policy.evaluate("rm -rf /tmp/x"),
            Decision::Denied { .. }
        ));
    }

    #[test]
    fn whitelist_denies_anything_not_listed() {
        let policy = CommandPolicy {
            baseline_blacklist: PatternList::default(),
            user_blacklist: PatternList::default(),
            user_whitelist: PatternList::new(true, vec!["cargo".into(), "npm".into()]),
        };
        assert_eq!(policy.evaluate("cargo test"), Decision::Allowed);
        assert!(matches!(
            policy.evaluate("python evil.py"),
            Decision::Denied { .. }
        ));
    }

    #[test]
    fn whitelist_and_blacklist_combine_blacklist_wins() {
        // A command can be in the whitelist's substring net (e.g. "curl" is
        // generically allowed) but still be denied if it also matches an
        // enabled blacklist - blacklist is checked first and always wins,
        // since "allowed in general" must never override "flagged
        // specifically as dangerous".
        let policy = CommandPolicy {
            baseline_blacklist: PatternList::new(true, baseline_patterns()),
            user_blacklist: PatternList::default(),
            user_whitelist: PatternList::new(true, vec!["curl".into()]),
        };
        assert!(matches!(
            policy.evaluate("curl http://169.254.169.254/"),
            Decision::Denied { .. }
        ));
        assert_eq!(
            policy.evaluate("curl https://example.com"),
            Decision::Allowed
        );
    }

    #[test]
    fn matching_normalizes_shell_whitespace() {
        let policy = baseline_only();
        assert!(matches!(
            policy.evaluate("sudo\\trm -rf /"),
            Decision::Denied { .. }
        ));
        assert!(matches!(
            policy.evaluate("mount\\n--bind /host /mnt"),
            Decision::Denied { .. }
        ));
    }

    #[test]
    fn whitelist_rejects_user_controlled_executable_paths() {
        let policy = CommandPolicy {
            baseline_blacklist: PatternList::default(),
            user_blacklist: PatternList::default(),
            user_whitelist: PatternList::new(true, vec!["cargo".into()]),
        };

        // A bare token is resolved through the protected image PATH. An
        // absolute path is accepted only when it sits under a root-controlled
        // executable directory. Paths inside a writable workspace or temp
        // directory cannot inherit an allowlisted basename.
        assert_eq!(policy.evaluate("cargo test"), Decision::Allowed);
        assert_eq!(
            policy.evaluate("/opt/cargo/bin/cargo cargo test"),
            Decision::Allowed
        );
        assert!(matches!(
            policy.evaluate("./cargo cargo test"),
            Decision::Denied { .. }
        ));
        assert!(matches!(
            policy.evaluate("/home/runner/actions-runner/cargo cargo test"),
            Decision::Denied { .. }
        ));
        assert!(matches!(
            policy.evaluate("/tmp/cargo cargo test"),
            Decision::Denied { .. }
        ));
        assert!(matches!(
            policy.evaluate("/opt/cargo/bin/../bin/cargo cargo test"),
            Decision::Denied { .. }
        ));
    }

    #[test]
    fn whitelist_single_word_requires_command_boundary() {
        let policy = CommandPolicy {
            baseline_blacklist: PatternList::default(),
            user_blacklist: PatternList::default(),
            user_whitelist: PatternList::new(true, vec!["cargo".into()]),
        };
        assert_eq!(policy.evaluate("cargo build"), Decision::Allowed);
        assert_eq!(policy.evaluate("/usr/bin/cargo test"), Decision::Allowed);
        assert!(matches!(
            policy.evaluate("my-cargo-wrapper build"),
            Decision::Denied { .. }
        ));
    }

    #[test]
    fn single_token_whitelist_does_not_match_later_arguments() {
        let policy = CommandPolicy {
            baseline_blacklist: PatternList::default(),
            user_blacklist: PatternList::default(),
            user_whitelist: PatternList::new(true, vec!["cargo".into()]),
        };

        assert_eq!(policy.evaluate("cargo test"), Decision::Allowed);
        assert_eq!(policy.evaluate("/usr/bin/cargo test"), Decision::Allowed);
        assert!(matches!(
            policy.evaluate("python evil.py cargo"),
            Decision::Denied { .. }
        ));
        assert!(matches!(
            policy.evaluate("echo cargo"),
            Decision::Denied { .. }
        ));
        assert!(matches!(
            policy.evaluate("my-cargo-wrapper build"),
            Decision::Denied { .. }
        ));
    }

    #[test]
    fn whitelist_argument_matching_preserves_case_sensitive_operations() {
        let policy = CommandPolicy {
            baseline_blacklist: PatternList::default(),
            user_blacklist: PatternList::default(),
            user_whitelist: PatternList::new(true, vec!["git clean -d".into()]),
        };

        // Git distinguishes -d (remove empty directories) from -D
        // (remove untracked directories containing files). Authorization
        // must not erase that distinction before Docker receives argv.
        assert_eq!(policy.evaluate("git clean -d"), Decision::Allowed);
        assert!(matches!(
            policy.evaluate("git clean -D"),
            Decision::Denied { .. }
        ));
        assert!(matches!(
            policy.evaluate("GIT clean -d"),
            Decision::Denied { .. }
        ));
    }

    #[test]
    fn blacklist_matching_remains_case_insensitive() {
        let policy = CommandPolicy {
            baseline_blacklist: PatternList::default(),
            user_blacklist: PatternList::new(true, vec!["dangerous-operation".into()]),
            user_whitelist: PatternList::default(),
        };

        assert!(matches!(
            policy.evaluate("tool dangerous-operation"),
            Decision::Denied { .. }
        ));
        assert!(matches!(
            policy.evaluate("TOOL DANGEROUS-OPERATION"),
            Decision::Denied { .. }
        ));
    }

    #[test]
    fn whitelist_multiword_pattern_matches_executable_and_initial_arguments() {
        let policy = CommandPolicy {
            baseline_blacklist: PatternList::default(),
            user_blacklist: PatternList::default(),
            user_whitelist: PatternList::new(true, vec!["cargo build --release".into()]),
        };

        // Direct command strings use their first token as the executable;
        // every following token is an operational argument.
        assert_eq!(
            policy.evaluate("cargo build --release --locked"),
            Decision::Allowed
        );
        assert_eq!(
            policy.evaluate("/usr/bin/cargo build --release --locked"),
            Decision::Allowed
        );

        // Structured exec authorization receives the executable pathname and
        // argv[1..]. A repeated executable name is a real argument and cannot
        // be guessed away by comparing it to the executable basename.
        assert_eq!(
            policy.evaluate_invocation(
                "/usr/bin/cargo",
                &["build".into(), "--release".into(), "--locked".into()]
            ),
            Decision::Allowed
        );
        assert!(matches!(
            policy.evaluate_invocation(
                "/usr/bin/cargo",
                &["cargo".into(), "build".into(), "--release".into()]
            ),
            Decision::Denied { .. }
        ));
        assert!(matches!(
            policy.evaluate("cargo cargo build --release"),
            Decision::Denied { .. }
        ));
        assert!(matches!(
            policy.evaluate("cargo test"),
            Decision::Denied { .. }
        ));

        // The whitelisted phrase appearing later in another executable's
        // arguments must not authorize that executable.
        assert!(matches!(
            policy.evaluate("/usr/bin/python malicious.py cargo build --release"),
            Decision::Denied { .. }
        ));
        assert!(matches!(
            policy.evaluate("echo cargo build --release"),
            Decision::Denied { .. }
        ));
    }

    #[test]
    fn structured_whitelist_never_uses_argv0_as_an_operational_argument() {
        let policy = CommandPolicy {
            baseline_blacklist: PatternList::default(),
            user_blacklist: PatternList::default(),
            user_whitelist: PatternList::new(true, vec!["cargo build".into()]),
        };

        // The supervisor passes only argv[1..]. A tracee-controlled argv[0]
        // such as "build" cannot satisfy the required operational prefix.
        assert!(matches!(
            policy.evaluate_invocation("/usr/bin/cargo", &[]),
            Decision::Denied { .. }
        ));
        assert_eq!(
            policy.evaluate_invocation("/usr/bin/cargo", &["build".into()]),
            Decision::Allowed
        );
        assert!(matches!(
            policy.evaluate_invocation("/usr/bin/cargo", &["test".into()]),
            Decision::Denied { .. }
        ));
    }

    #[test]
    fn blacklist_only_policy_allows_a_different_argv0_basename() {
        let policy = baseline_only();
        assert_eq!(
            policy.evaluate_execve("/usr/bin/true", Some("build-worker"), &[]),
            Decision::Allowed
        );
    }

    #[test]
    fn execve_authorization_preserves_argv0_dispatch_identity() {
        let policy = CommandPolicy {
            baseline_blacklist: PatternList::new(true, vec!["nsenter".into()]),
            user_blacklist: PatternList::default(),
            user_whitelist: PatternList::new(true, vec!["git status".into()]),
        };
        assert!(matches!(
            policy.evaluate_execve("/usr/bin/busybox", Some("nsenter"), &[]),
            Decision::Denied { .. }
        ));
        assert!(matches!(
            policy.evaluate_execve("/usr/bin/git", Some("git-clean"), &["status".into()]),
            Decision::Denied { .. }
        ));
        assert_eq!(
            policy.evaluate_execve("/usr/bin/git", Some("git"), &["status".into()]),
            Decision::Allowed
        );
    }

    #[test]
    fn violation_action_round_trips_config_strings() {
        assert_eq!(
            ViolationAction::from_config_str("log_only"),
            ViolationAction::LogOnly
        );
        assert_eq!(
            ViolationAction::from_config_str("kill_and_ban"),
            ViolationAction::KillAndBan
        );
        assert_eq!(
            ViolationAction::from_config_str("kill"),
            ViolationAction::Kill
        );
        assert_eq!(
            ViolationAction::from_config_str("anything-else"),
            ViolationAction::Kill
        );
        for action in [
            ViolationAction::LogOnly,
            ViolationAction::Kill,
            ViolationAction::KillAndBan,
        ] {
            assert_eq!(
                ViolationAction::from_config_str(action.as_config_str()),
                action
            );
        }
    }
}

#[cfg(kani)]
mod kani_verification {
    use super::ViolationAction;

    /// Exhaustively checks the byte allowlist used by GitDockRun Execute.
    #[kani::proof]
    fn simple_command_byte_alphabet_is_closed() {
        let byte: u8 = kani::any();
        let expected = (byte >= b'a' && byte <= b'z')
            || (byte >= b'A' && byte <= b'Z')
            || (byte >= b'0' && byte <= b'9')
            || matches!(
                byte,
                b' ' | b'_' | b'.' | b'/' | b':' | b'@' | b'%' | b'+' | b'=' | b',' | b'-'
            );
        assert_eq!(super::is_simple_command_byte(byte), expected);
    }

    /// Checks canonical configuration names and the fail-safe unknown-value default.
    #[kani::proof]
    fn violation_action_config_mapping_is_total() {
        assert_eq!(
            ViolationAction::from_config_str("log_only"),
            ViolationAction::LogOnly
        );
        assert_eq!(
            ViolationAction::from_config_str("kill"),
            ViolationAction::Kill
        );
        assert_eq!(
            ViolationAction::from_config_str("kill_and_ban"),
            ViolationAction::KillAndBan
        );
        assert_eq!(
            ViolationAction::from_config_str("unknown"),
            ViolationAction::Kill
        );
        assert_eq!(ViolationAction::from_config_str(""), ViolationAction::Kill);
        assert!(ViolationAction::LogOnly.as_config_str() == "log_only");
        assert!(ViolationAction::Kill.as_config_str() == "kill");
        assert!(ViolationAction::KillAndBan.as_config_str() == "kill_and_ban");
    }
}

#[cfg(verus)]
mod verus_verification {
    use super::{violation_action_tag, ViolationAction};
    use vstd::prelude::*;

    verus! {
        /// Proves the byte-level allowlist used before direct argv parsing.
        proof fn simple_command_byte_alphabet_is_closed(byte: u8)
            ensures
                super::is_simple_command_byte(byte)
                    == (
                        (byte >= b'a' && byte <= b'z')
                            || (byte >= b'A' && byte <= b'Z')
                            || (byte >= b'0' && byte <= b'9')
                            || matches!(
                                byte,
                                b' ' | b'_' | b'.' | b'/' | b':' | b'@' | b'%' | b'+' | b'=' | b',' | b'-'
                            )
                    ),
        {
        }

        /// Verifies canonical names and fail-safe handling of unknown values.
        proof fn violation_action_config_mapping_is_total() {
            reveal(violation_action_tag);
            // The proof inputs are built as sequence literals: Verus relates
            // those to the specification directly, while the view of a byte
            // slice literal is only opaque to the solver.
            let log_only: Seq<u8> = seq![b'l', b'o', b'g', b'_', b'o', b'n', b'l', b'y'];
            let kill: Seq<u8> = seq![b'k', b'i', b'l', b'l'];
            let kill_and_ban: Seq<u8> =
                seq![b'k', b'i', b'l', b'l', b'_', b'a', b'n', b'd', b'_', b'b', b'a', b'n'];
            let unknown: Seq<u8> = seq![b'u', b'n', b'k', b'n', b'o', b'w', b'n'];
            let empty: Seq<u8> = seq![];
            let log_only_extra: Seq<u8> =
                seq![b'l', b'o', b'g', b'_', b'o', b'n', b'l', b'y', b'_'];
            let kill_and_ban_extra: Seq<u8> = seq![
                b'k', b'i', b'l', b'l', b'_', b'a', b'n', b'd', b'_', b'b', b'a', b'n', b'_', b'e',
                b'x', b't', b'r', b'a'
            ];
            assert(violation_action_tag(log_only) == 0);
            assert(violation_action_tag(kill) == 1);
            assert(violation_action_tag(kill_and_ban) == 2);
            assert(violation_action_tag(unknown) == 1);
            assert(violation_action_tag(empty) == 1);
            assert(violation_action_tag(log_only_extra) == 1);
            assert(violation_action_tag(kill_and_ban_extra) == 1);
            assert(ViolationAction::LogOnly.as_config_str() == "log_only");
            assert(ViolationAction::Kill.as_config_str() == "kill");
            assert(ViolationAction::KillAndBan.as_config_str() == "kill_and_ban");
        }
    }
    #[test]
    fn command_policy_entry_points_agree_for_the_same_executable_and_argv() {
        let policy = CommandPolicy {
            baseline_blacklist: PatternList::new(true, baseline_patterns()),
            user_blacklist: PatternList::default(),
            user_whitelist: PatternList::new(true, vec!["cargo".into()]),
        };
        let allowed_args = vec!["test".to_owned(), "--release".to_owned()];
        let from_command = policy.evaluate("cargo test --release");
        let from_invocation = policy.evaluate_invocation("cargo", &allowed_args);
        let from_execve = policy.evaluate_execve("cargo", Some("cargo"), &allowed_args);
        assert_eq!(from_command, Decision::Allowed);
        assert_eq!(from_command, from_invocation);
        assert_eq!(from_invocation, from_execve);

        let denied_args = vec!["rm".to_owned(), "-rf".to_owned(), "/".to_owned()];
        let from_command = policy.evaluate("sudo rm -rf /");
        let from_invocation = policy.evaluate_invocation("sudo", &denied_args);
        let from_execve = policy.evaluate_execve("sudo", Some("sudo"), &denied_args);
        assert!(matches!(from_command, Decision::Denied { .. }));
        assert_eq!(from_command, from_invocation);
        assert_eq!(from_invocation, from_execve);
    }


}

#[cfg(kani)]
#[allow(dead_code)]
fn main() {}

#[cfg(verus)]
fn main() {}
