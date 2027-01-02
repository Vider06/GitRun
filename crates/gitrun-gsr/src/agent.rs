//! GSR's internal enforcement layers inside Linux runner containers.
//!
//! Layer 1 is the shell replacement: gitrun-gsr-agent is installed as
//! /bin/sh and /bin/bash and rejects denied run-step command lines before
//! the real shell starts.
//!
//! The kernel supervisor in exec_supervisor.rs sits underneath that layer.
//! It owns PID 1 in the runner container, launches the Actions runner as the
//! unprivileged runner account, and receives a ptrace stop for every
//! execve/execveat performed by the runner or one of its descendants. This
//! catches direct execve calls from Python/Node/compiled helpers and removes
//! the timing gap in which a short-lived process could evade docker top
//! polling.
//!
//! The real shell binaries are still relocated to fixed paths. That is useful
//! for the shell layer, while the kernel layer guarantees that directly
//! invoking those paths does not bypass the policy.

#[cfg(verus)]
use vstd::prelude::{verus_spec, verus_verify};

#[cfg(not(any(kani, verus)))]
use crate::events::{self, SecurityEvent, Severity};
#[cfg(not(any(kani, verus)))]
use gitrun_core::command_policy::{CommandPolicy, Decision};
#[cfg(not(any(kani, verus)))]
use std::env;
#[cfg(not(any(kani, verus)))]
#[cfg(unix)]
#[cfg(not(any(kani, verus)))]
use std::os::unix::process::CommandExt;
#[cfg(not(any(kani, verus)))]
use std::process::Command;

const REAL_SHELL_FALLBACK: &str = "/bin/sh.gitrun-real";
const REAL_BASH_FALLBACK: &str = "/bin/bash.gitrun-real";

#[cfg(verus)]
use vstd::contrib::exec_spec::*;
#[cfg(verus)]
use vstd::prelude::*;
#[cfg(verus)]
use vstd::string::StringSliceAdditionalSpecFns;
#[cfg(verus)]
verus! {
    pub open spec fn is_bash_invocation_spec(invocation: Seq<u8>) -> bool {
        invocation =~= seq![b'b', b'a', b's', b'h']
            || (invocation.len() >= 5
                && invocation[invocation.len() - 5] == b'/'
                && invocation[invocation.len() - 4] == b'b'
                && invocation[invocation.len() - 3] == b'a'
                && invocation[invocation.len() - 2] == b's'
                && invocation[invocation.len() - 1] == b'h')
    }
}

#[cfg(not(verus))]
fn is_bash_invocation(invocation: &str) -> bool {
    let bytes = invocation.as_bytes();
    let length = bytes.len();
    (length == 4 && bytes[0] == b'b' && bytes[1] == b'a' && bytes[2] == b's' && bytes[3] == b'h')
        || (length >= 5
            && bytes[length - 5] == b'/'
            && bytes[length - 4] == b'b'
            && bytes[length - 3] == b'a'
            && bytes[length - 2] == b's'
            && bytes[length - 1] == b'h')
}

#[cfg(verus)]
#[verus_spec(returns is_bash_invocation_spec(invocation.spec_bytes()))]
fn is_bash_invocation(invocation: &str) -> bool {
    let bytes = invocation.as_bytes();
    let length = bytes.len();
    (length == 4 && bytes[0] == b'b' && bytes[1] == b'a' && bytes[2] == b's' && bytes[3] == b'h')
        || (length >= 5
            && bytes[length - 5] == b'/'
            && bytes[length - 4] == b'b'
            && bytes[length - 3] == b'a'
            && bytes[length - 2] == b's'
            && bytes[length - 1] == b'h')
}

fn real_shell_for_invocation(invocation: &str) -> &'static str {
    if is_bash_invocation(invocation) {
        REAL_BASH_FALLBACK
    } else {
        REAL_SHELL_FALLBACK
    }
}

/// Creates the effective policy used by both the shell layer and the kernel
/// supervisor. A disabled master switch intentionally becomes an empty
/// policy rather than a special execution path, so the two layers keep the
/// same semantics.
#[cfg(not(any(kani, verus)))]
fn policy_for_config(config: &gitrun_core::Config) -> Result<CommandPolicy, String> {
    if let Some(policy) = config.command_policy() {
        return Ok(policy);
    }
    if config.gsr_allow_unsafe_runner {
        // Disabling the command policy is only accepted with the explicit
        // unsafe-runner opt-in; the disabled state is never silent.
        return Ok(CommandPolicy {
            baseline_blacklist: gitrun_core::PatternList::default(),
            user_blacklist: gitrun_core::PatternList::default(),
            user_whitelist: gitrun_core::PatternList::default(),
        });
    }
    Err(
        "GSR command policy is disabled; set GITRUN_GSR_ALLOW_UNSAFE_RUNNER=true to explicitly opt in to this unsafe mode"
            .into(),
    )
}

/// Extracts the command represented by a shell invocation, from sh -c
/// script-style argv when present. For direct script-file invocations it
/// falls back to joining argv so a policy still has something concrete to
/// inspect.
#[cfg(not(any(kani, verus)))]
pub fn extract_command_line(args: &[String]) -> String {
    if let Some(dash_c_pos) = args.iter().position(|a| a == "-c") {
        if let Some(script) = args.get(dash_c_pos + 1) {
            return script.clone();
        }
    }
    args.join(" ")
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub enum AgentDecision {
    Delegate { real_shell: String },
    Refuse { reason: String },
}

/// Pure decision logic for one shell invocation. It does not read mutable
/// policy state from the process environment, which keeps the decision easy
/// to test and prevents a job from changing policy after startup.
#[cfg(not(any(kani, verus)))]
pub fn decide(policy: &CommandPolicy, args: &[String], invocation: &str) -> AgentDecision {
    let command_line = extract_command_line(args);
    match policy.evaluate(&command_line) {
        Decision::Allowed => AgentDecision::Delegate {
            real_shell: real_shell_for_invocation(invocation).to_owned(),
        },
        Decision::Denied { reason } => AgentDecision::Refuse {
            reason: format!(
                "gitrun-gsr-agent blocked this command: {reason} (command: {command_line:?})"
            ),
        },
    }
}

/// Executes the shell-wrapper layer directly. The kernel supervisor uses the
/// same policy builder but does not call this function; it supervises the
/// whole Actions runner process tree instead.
#[cfg(not(any(kani, verus)))]
pub fn run(events_path: &std::path::Path, config: &gitrun_core::Config) -> i32 {
    let args: Vec<String> = env::args().skip(1).collect();
    let policy = match policy_for_config(config) {
        Ok(policy) => policy,
        Err(message) => {
            eprintln!("gitrun-gsr-agent: {message}");
            let event = SecurityEvent::new("gsr-agent", Severity::Critical, message.clone());
            if let Err(write_error) = events::emit(events_path, &event) {
                eprintln!(
                    "gitrun-gsr-agent: additionally failed to write policy event: {write_error}"
                );
            }
            return 125;
        }
    };
    let invocation = env::args().next().unwrap_or_else(|| "sh".to_owned());

    match decide(&policy, &args, &invocation) {
        AgentDecision::Delegate { real_shell } => {
            #[cfg(unix)]
            {
                let error = Command::new(&real_shell).args(&args).exec();
                eprintln!("gitrun-gsr-agent: failed to exec real shell {real_shell:?}: {error}");
                127
            }
            #[cfg(not(unix))]
            {
                match Command::new(&real_shell).args(&args).status() {
                    Ok(status) => status.code().unwrap_or(1),
                    Err(error) => {
                        eprintln!(
                            "gitrun-gsr-agent: failed to run real shell {real_shell:?}: {error}"
                        );
                        127
                    }
                }
            }
        }
        AgentDecision::Refuse { reason } => {
            eprintln!("{reason}");
            let event = SecurityEvent::new("gsr-agent", severity_for(config), reason);
            if let Err(write_error) = events::emit(events_path, &event) {
                eprintln!(
                    "gitrun-gsr-agent: additionally failed to write security event: {write_error}"
                );
            }
            1
        }
    }
}

/// Starts the kernel-backed supervisor. This function intentionally fails
/// closed if ptrace/seccomp setup or executable inspection is unavailable:
/// falling back to the weaker shell layer would recreate the bypass this
/// supervisor is specifically meant to close.
#[cfg(not(any(kani, verus)))]
pub fn supervise_runner(events_path: &std::path::Path, config: &gitrun_core::Config) -> i32 {
    let policy = match policy_for_config(config) {
        Ok(policy) => policy,
        Err(message) => {
            eprintln!("gitrun-gsr-agent: {message}");
            let event =
                SecurityEvent::new("gsr-exec-supervisor", Severity::Critical, message.clone());
            if let Err(write_error) = events::emit(events_path, &event) {
                eprintln!(
                    "gitrun-gsr-agent: additionally failed to write policy event: {write_error}"
                );
            }
            return 125;
        }
    };
    match crate::exec_supervisor::run_supervisor(events_path, &policy) {
        Ok(code) => code,
        Err(error) => {
            let message = format!("GSR exec supervisor failed closed: {error}");
            eprintln!("gitrun-gsr-agent: {message}");
            let event =
                SecurityEvent::new("gsr-exec-supervisor", Severity::Critical, message.clone());
            if let Err(write_error) = events::emit(events_path, &event) {
                eprintln!(
                    "gitrun-gsr-agent: additionally failed to write supervisor event: {write_error}"
                );
            }
            125
        }
    }
}

/// Supervises a one-shot command using the protected GSR policy snapshot.
#[cfg(not(any(kani, verus)))]
pub fn supervise_command(
    events_path: &std::path::Path,
    config: &gitrun_core::Config,
    executable: &str,
    arguments: &[String],
) -> i32 {
    let policy = match policy_for_config(config) {
        Ok(policy) => policy,
        Err(message) => {
            eprintln!("gitrun-gsr-agent: {message}");
            let event =
                SecurityEvent::new("gsr-exec-supervisor", Severity::Critical, message.clone());
            let _ = events::emit(events_path, &event);
            return 125;
        }
    };
    match crate::exec_supervisor::run_supervisor_command(
        events_path,
        &policy,
        executable,
        arguments,
    ) {
        Ok(code) => code,
        Err(error) => {
            let message = format!("GSR supervised Execute failed closed: {error}");
            eprintln!("gitrun-gsr-agent: {message}");
            let event = SecurityEvent::new("gsr-exec-supervisor", Severity::Critical, message);
            let _ = events::emit(events_path, &event);
            125
        }
    }
}

#[cfg(not(any(kani, verus)))]
fn severity_for(_config: &gitrun_core::Config) -> Severity {
    Severity::Warning
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitrun_core::{baseline_patterns, PatternList};

    fn policy_with_baseline() -> CommandPolicy {
        CommandPolicy {
            baseline_blacklist: PatternList::new(true, baseline_patterns()),
            user_blacklist: PatternList::default(),
            user_whitelist: PatternList::default(),
        }
    }

    #[test]
    fn extract_command_line_handles_dash_c_form() {
        let args = vec!["-c".to_string(), "cargo build --release".to_string()];
        assert_eq!(extract_command_line(&args), "cargo build --release");
    }

    #[test]
    fn extract_command_line_falls_back_to_joining_args() {
        let args = vec!["/path/to/script.sh".to_string()];
        assert_eq!(extract_command_line(&args), "/path/to/script.sh");
    }

    #[test]
    fn allowed_command_delegates_to_real_shell() {
        let policy = policy_with_baseline();
        let args = vec!["-c".to_string(), "cargo test".to_string()];
        let decision = decide(&policy, &args, "sh");
        assert_eq!(
            decision,
            AgentDecision::Delegate {
                real_shell: "/bin/sh.gitrun-real".into()
            }
        );
    }

    #[test]
    fn denied_command_refuses_with_reason_including_command_text() {
        let policy = policy_with_baseline();
        let args = vec!["-c".to_string(), "sudo rm -rf /".to_string()];
        match decide(&policy, &args, "sh") {
            AgentDecision::Refuse { reason } => {
                assert!(reason.contains("sudo rm -rf /"));
            }
            other => panic!("expected Refuse, got {other:?}"),
        }
    }

    #[test]
    fn bash_invocation_uses_bash_real_shell() {
        assert_eq!(real_shell_for_invocation("bash"), REAL_BASH_FALLBACK);
        assert_eq!(real_shell_for_invocation("/bin/bash"), REAL_BASH_FALLBACK);
    }

    #[test]
    fn sh_invocation_uses_sh_real_shell() {
        assert_eq!(real_shell_for_invocation("sh"), REAL_SHELL_FALLBACK);
        assert_eq!(real_shell_for_invocation("/bin/sh"), REAL_SHELL_FALLBACK);
    }

    #[test]
    fn unknown_invocation_uses_sh_real_shell() {
        assert_eq!(real_shell_for_invocation("dash"), REAL_SHELL_FALLBACK);
    }

    #[test]
    fn disabled_policy_fails_closed_without_explicit_unsafe_opt_in() {
        let config = gitrun_core::Config {
            gsr_command_policy_enabled: false,
            ..gitrun_core::Config::default()
        };
        assert!(policy_for_config(&config)
            .expect_err("disabled policy must fail closed")
            .contains("GITRUN_GSR_ALLOW_UNSAFE_RUNNER=true"));
    }

    #[test]
    fn disabled_policy_requires_explicit_unsafe_opt_in() {
        let config = gitrun_core::Config {
            gsr_command_policy_enabled: false,
            gsr_allow_unsafe_runner: true,
            ..gitrun_core::Config::default()
        };
        assert_eq!(
            policy_for_config(&config)
                .expect("explicit unsafe opt-in should be accepted")
                .evaluate("sudo rm -rf /"),
            Decision::Allowed
        );
    }
}

#[cfg(kani)]
mod kani_verification {
    use super::{is_bash_invocation, real_shell_for_invocation};

    #[kani::proof]
    fn shell_dispatch_never_crosses_shell_families() {
        assert!(is_bash_invocation("bash"));
        assert!(is_bash_invocation("/bin/bash"));
        assert!(is_bash_invocation("/usr/bin/bash"));
        assert!(!is_bash_invocation("sh"));
        assert!(!is_bash_invocation("/bin/sh"));
        assert!(!is_bash_invocation("/bin/bash.gitrun-real"));

        assert!(real_shell_for_invocation("bash") == "/bin/bash.gitrun-real");
        assert!(real_shell_for_invocation("/bin/bash") == "/bin/bash.gitrun-real");
        assert!(real_shell_for_invocation("sh") == "/bin/sh.gitrun-real");
        assert!(real_shell_for_invocation("/bin/sh") == "/bin/sh.gitrun-real");
    }
}

#[cfg(verus)]
mod verus_verification {
    use super::is_bash_invocation_spec;
    use vstd::prelude::*;
    use vstd::string::StringSliceAdditionalSpecFns;

    verus! {
        proof fn shell_dispatch_spec_separates_bash_from_sh() {
            reveal_strlit("bash");
            reveal_strlit("/bash");
            reveal_strlit("/bin/bash");
            reveal_strlit("/usr/bin/bash");
            reveal_strlit("sh");
            reveal_strlit("/bin/sh");
            reveal_strlit("/bin/bash.gitrun-real");
            assert(vstd::string::is_ascii("bash"));
            assert(vstd::string::is_ascii("/bin/bash"));
            assert(vstd::string::is_ascii("/usr/bin/bash"));
            assert(vstd::string::is_ascii("sh"));
            assert(vstd::string::is_ascii("/bin/sh"));
            assert(vstd::string::is_ascii("/bin/bash.gitrun-real"));
            broadcast use vstd::string::is_ascii_spec_bytes;

            assert(is_bash_invocation_spec("bash".spec_bytes()));
            assert(is_bash_invocation_spec("/bin/bash".spec_bytes()));
            assert(is_bash_invocation_spec("/usr/bin/bash".spec_bytes()));
            assert(!is_bash_invocation_spec("sh".spec_bytes()));
            assert(!is_bash_invocation_spec("/bin/sh".spec_bytes()));
            assert(!is_bash_invocation_spec("/bin/bash.gitrun-real".spec_bytes()));
        }
    }
}

#[cfg(kani)]
#[allow(dead_code)]
fn main() {}

#[cfg(verus)]
fn main() {}
