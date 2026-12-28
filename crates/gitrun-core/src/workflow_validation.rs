//! Static checks for GitHub Actions workflow risks and GitDockRun references.
//!
//! The built-in scanner is deliberately dependency-light and advisory. The
//! optional zizmor integration adds findings when enabled and installed;
//! callers must report missing or failed scans rather than treating them as
//! a clean result.

#[cfg(verus)]
use vstd::prelude::*;

#[cfg(not(any(kani, verus)))]
use serde::{Deserialize, Serialize};
#[cfg(not(any(kani, verus)))]
use std::io::Read;
#[cfg(not(any(kani, verus)))]
use std::path::Path;
#[cfg(not(any(kani, verus)))]
use std::process::{Child, Command, Output, Stdio};
#[cfg(not(any(kani, verus)))]
use std::thread;
#[cfg(not(any(kani, verus)))]
use std::time::{Duration, Instant};

#[cfg(all(unix, not(any(kani, verus))))]
unsafe extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

#[cfg(all(unix, not(any(kani, verus))))]
fn kill_analyzer_process_group(pid: u32) {
    // The analyzer and descendants share a dedicated process group so a
    // descendant cannot keep captured stdout/stderr open after the parent exits.
    let _ = unsafe { kill(-(pid as i32), 9) };
}

#[cfg(all(not(unix), not(any(kani, verus))))]
fn kill_analyzer_process_group(_pid: u32) {}

#[cfg(not(any(kani, verus)))]
fn terminate_analyzer(child: &mut Child) {
    kill_analyzer_process_group(child.id());
    let _ = child.kill();
    let _ = child.wait();
}

/// One finding from either the built-in scan or `zizmor`.
#[cfg(not(any(kani, verus)))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub file: String,
    pub line: Option<usize>,
    pub rule: String,
    pub message: String,
}

/// Result of validating one workflow file (or a whole directory's worth,
/// see `validate_workflows_dir`).
#[cfg(not(any(kani, verus)))]
#[derive(Debug, Clone, Default)]
pub struct ValidationReport {
    pub findings: Vec<Finding>,
    pub dock_requests: Vec<DockRequest>,
}

/// One statically detected GitDockRun job reference.
#[cfg(not(any(kani, verus)))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DockRequest {
    pub file: String,
    pub line: usize,
    pub calling_job: Option<String>,
    pub target_job: String,
    pub operation: DockOperation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(all(not(kani), not(verus)), derive(Serialize, Deserialize))]
#[cfg_attr(verus, verus_verify)]
pub enum DockOperation {
    Connect,
    Disconnect,
    Melt,
    Read,
    Write,
    Execute,
}

impl DockOperation {
    #[cfg_attr(verus, verus_verify(dual_spec, open))]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Connect => "connect",
            Self::Disconnect => "disconnect",
            Self::Melt => "melt",
            Self::Read => "read",
            Self::Write => "write",
            Self::Execute => "execute",
        }
    }
}

#[cfg(not(any(kani, verus)))]
impl ValidationReport {
    pub fn is_clean(&self) -> bool {
        self.findings.is_empty()
    }
}

/// Finds workflow calls to the closed GitDockRun API and extracts the
/// logical job name. This never talks to Docker and never executes a job.
#[cfg(not(any(kani, verus)))]
pub fn scan_dock_requests(file_label: &str, content: &str) -> Vec<DockRequest> {
    // The scheduler filters against declared jobs and deduplicates targets
    // before enforcing its repository-wide routing limit. Capping raw
    // scanner output here could hide a valid target after unrelated entries.
    let mut requests = Vec::new();
    let mut in_jobs = false;
    let mut current_job: Option<String> = None;
    let mut run_block_indent: Option<usize> = None;

    for (idx, raw_line) in content.lines().enumerate() {
        let indent = raw_line.chars().take_while(|c| c.is_whitespace()).count();
        let line = raw_line.trim_start();
        if line == "jobs:" {
            in_jobs = true;
            current_job = None;
            continue;
        }
        if in_jobs && !line.is_empty() && indent == 0 && !line.starts_with('#') {
            in_jobs = false;
            current_job = None;
        }
        if in_jobs && indent == 2 && line.ends_with(':') && !line.starts_with('-') {
            current_job = Some(line[..line.len() - 1].trim().to_owned());
        }
        if let Some(block_indent) = run_block_indent {
            if !line.is_empty() && indent <= block_indent {
                run_block_indent = None;
            } else {
                collect_dock_request_from_line(
                    file_label,
                    idx + 1,
                    current_job.as_deref(),
                    line,
                    &mut requests,
                );
                continue;
            }
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("run:") || lower.starts_with("- run:") || lower.starts_with("-run:") {
            collect_dock_request_from_line(
                file_label,
                idx + 1,
                current_job.as_deref(),
                line,
                &mut requests,
            );
            let run_value = lower
                .strip_prefix("run:")
                .or_else(|| lower.strip_prefix("- run:"))
                .or_else(|| lower.strip_prefix("-run:"))
                .unwrap_or_default()
                .trim();
            if matches!(run_value, "|" | ">" | "|-" | "|+" | ">-" | ">+") {
                run_block_indent = Some(indent);
            }
        }
    }
    requests
}

#[cfg(not(any(kani, verus)))]
fn collect_dock_request_from_line(
    file_label: &str,
    line_number: usize,
    calling_job: Option<&str>,
    line: &str,
    requests: &mut Vec<DockRequest>,
) {
    let lower = line.to_ascii_lowercase();
    let Some(api_index) = lower.find("gitdockrun") else {
        return;
    };
    let operation = if lower.contains("--connect") {
        DockOperation::Connect
    } else if lower.contains("--disconnect") {
        DockOperation::Disconnect
    } else if lower.contains("--melt") {
        DockOperation::Melt
    } else if lower.contains("--execute") {
        DockOperation::Execute
    } else if lower.contains("--write") {
        DockOperation::Write
    } else if lower.contains("--read") || lower.contains("--get") {
        DockOperation::Read
    } else {
        return;
    };
    let tail = &line[api_index + "gitdockrun".len()..];
    let lower_tail = tail.to_ascii_lowercase();
    let Some(job_index) = lower_tail.find("--job") else {
        return;
    };
    let mut value = tail[job_index + "--job".len()..].trim_start();
    if let Some(rest) = value.strip_prefix('=') {
        value = rest.trim_start();
    }
    let token = value
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .trim_matches(|ch| ch == '"' || ch == '\'' || ch == '`');
    if token.is_empty() {
        return;
    }
    requests.push(DockRequest {
        file: file_label.to_owned(),
        line: line_number,
        calling_job: calling_job.map(str::to_owned),
        target_job: token.to_owned(),
        operation,
    });
}
/// Built-in line-pattern checks against one workflow file's raw text.
/// `file_label` is used only for the `Finding::file` field (typically the
/// path relative to the repo root, e.g. `.github/workflows/ci.yml`).
#[cfg(not(any(kani, verus)))]
pub fn scan(file_label: &str, content: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    let lower_whole = content.to_ascii_lowercase();

    // `pull_request_target` runs with the base repo's secrets/token even
    // for a fork PR. That's fine on its own, but combined with an explicit
    // checkout of the PR's *head* ref, it hands attacker-controlled code
    // the base repo's credentials - one of the most common real-world
    // GitHub Actions compromise patterns. We can't fully resolve `${{ }}`
    // expressions here (that needs real YAML+expression evaluation), so
    // this flags the combination for a human to check rather than trying
    // to prove exploitability.
    if lower_whole.contains("pull_request_target")
        && (lower_whole.contains("github.event.pull_request.head")
            || lower_whole.contains("refs/pull/"))
    {
        findings.push(Finding {
            file: file_label.to_owned(),
            line: None,
            rule: "pull_request_target-with-head-checkout".into(),
            message: "workflow uses pull_request_target together with what looks like a checkout of the PR head — this can hand a fork PR's untrusted code access to the base repo's secrets".into(),
        });
    }

    // The opt-out flag for GitHub's own injection-safety fix on the old
    // `set-env`/`add-path` workflow commands. Legitimate uses exist but
    // are rare; worth a flag either way.
    if lower_whole.contains("actions_allow_unsecure_commands") {
        findings.push(Finding {
            file: file_label.to_owned(),
            line: None,
            rule: "unsecure-commands-enabled".into(),
            message: "workflow sets ACTIONS_ALLOW_UNSECURE_COMMANDS, re-enabling workflow commands with known injection history".into(),
        });
    }

    const UNTRUSTED_CONTEXTS: [&str; 6] = [
        "github.event.issue.title",
        "github.event.issue.body",
        "github.event.pull_request.title",
        "github.event.pull_request.body",
        "github.head_ref",
        "github.event.comment.body",
    ];

    let mut run_block_indent: Option<usize> = None;

    for (idx, raw_line) in content.lines().enumerate() {
        let indent = raw_line.chars().take_while(|c| c.is_whitespace()).count();
        let line = raw_line.trim_start();
        let lower_line = line.to_ascii_lowercase();

        if let Some(block_indent) = run_block_indent {
            if !line.is_empty() && indent <= block_indent {
                run_block_indent = None;
            } else {
                for ctx in UNTRUSTED_CONTEXTS {
                    if lower_line.contains(ctx) && lower_line.contains("${{") {
                        findings.push(Finding {
                            file: file_label.to_owned(),
                            line: Some(idx + 1),
                            rule: "template-injection-risk".into(),
                            message: format!("line splices an attacker-controlled expression context ({ctx}) directly into a shell command"),
                        });
                    }
                }
                continue;
            }
        }

        let inline_run = lower_line.starts_with("run:")
            || lower_line.starts_with("- run:")
            || lower_line.starts_with("-run:");
        if !inline_run {
            continue;
        }

        for ctx in UNTRUSTED_CONTEXTS {
            if lower_line.contains(ctx) && lower_line.contains("${{") {
                findings.push(Finding {
                    file: file_label.to_owned(),
                    line: Some(idx + 1),
                    rule: "template-injection-risk".into(),
                    message: format!("line splices an attacker-controlled expression context ({ctx}) directly into a shell command"),
                });
            }
        }

        let run_value = lower_line
            .strip_prefix("run:")
            .or_else(|| lower_line.strip_prefix("- run:"))
            .or_else(|| lower_line.strip_prefix("-run:"))
            .unwrap_or_default()
            .trim();
        if matches!(run_value, "|" | ">" | "|-" | "|+" | ">-" | ">+") {
            run_block_indent = Some(indent);
        }
    }
    findings
}

/// Validates every `*.yml`/`*.yaml` file directly under `workflows_dir`
/// (typically `<repo>/.github/workflows`). Missing directory is not an
/// error - a repo with no workflows yet, or one whose checkout step
/// hasn't run, is not itself a validation failure.
#[cfg(not(any(kani, verus)))]
pub fn validate_workflows_dir(workflows_dir: &Path) -> std::io::Result<ValidationReport> {
    let mut report = ValidationReport::default();
    let entries = match std::fs::read_dir(workflows_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(report),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let is_yaml = matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("yml") | Some("yaml")
        );
        // Do not follow workflow symlinks out of the scanned directory.
        // Repositories control these entries and a symlink must not redirect
        // a privileged scanner to arbitrary host files.
        if !is_yaml || !entry.file_type()?.is_file() {
            continue;
        }
        let content = std::fs::read_to_string(&path)?;
        let label = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("<workflow>")
            .to_owned();
        report.findings.extend(scan(&label, &content));
        report
            .dock_requests
            .extend(scan_dock_requests(&label, &content));
    }
    Ok(report)
}

/// Shells out to `zizmor --format json <path>` if the binary is on `PATH`.
/// Returns `Ok(None)` (not an error) if `zizmor` isn't installed — this is
/// an optional third-party enhancement (see module docs), and its absence
/// must never block a job from running. Returns `Ok(Some(findings))` on a
/// successful run, parsing zizmor's own JSON finding format loosely (only
/// the fields this module needs). Invalid JSON or an unexpected top-level
/// shape is reported as an error so an analyzer output change cannot silently
/// appear to be a clean scan.
#[cfg(not(any(kani, verus)))]
pub fn run_zizmor(workflows_dir: &Path) -> std::io::Result<Option<Vec<Finding>>> {
    run_zizmor_command("zizmor", workflows_dir)
}

#[cfg(not(any(kani, verus)))]
fn run_zizmor_command(
    program: &str,
    workflows_dir: &Path,
) -> std::io::Result<Option<Vec<Finding>>> {
    let mut command = Command::new(program);
    command.arg("--format").arg("json").arg(workflows_dir);
    let output = match run_bounded_command(command, Duration::from_secs(30), 4 * 1024 * 1024) {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    // zizmor exits non-zero when it finds issues - that's expected, not a
    // failure of the invocation itself. We only bail on stdout we can't
    // read at all.
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_zizmor_output(&stdout).map(Some)
}

#[cfg(not(any(kani, verus)))]
fn run_bounded_command(
    mut command: Command,
    timeout: Duration,
    output_limit: usize,
) -> std::io::Result<Output> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("failed to capture analyzer stdout"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("failed to capture analyzer stderr"))?;
    let stdout_reader = thread::spawn(move || read_bounded_stream(stdout, output_limit));
    let stderr_reader = thread::spawn(move || read_bounded_stream(stderr, output_limit));
    let deadline = Instant::now() + timeout;

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // The direct analyzer may exit while a helper/descendant still
                // owns either pipe; kill the group before joining reader threads.
                kill_analyzer_process_group(child.id());
                break status;
            }
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => {
                terminate_analyzer(&mut child);
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!("analyzer command exceeded its {timeout:?} timeout"),
                ));
            }
            Err(error) => {
                terminate_analyzer(&mut child);
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(error);
            }
        }
    };

    let (stdout, stdout_truncated) = stdout_reader
        .join()
        .map_err(|_| std::io::Error::other("analyzer stdout reader panicked"))??;
    let (stderr, stderr_truncated) = stderr_reader
        .join()
        .map_err(|_| std::io::Error::other("analyzer stderr reader panicked"))??;
    if stdout_truncated || stderr_truncated {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("analyzer command output exceeded the {output_limit}-byte safety limit"),
        ));
    }
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

#[cfg(not(any(kani, verus)))]
fn read_bounded_stream(
    mut reader: impl Read,
    output_limit: usize,
) -> std::io::Result<(Vec<u8>, bool)> {
    let mut output = Vec::with_capacity(output_limit.min(8192));
    let mut buffer = [0u8; 8192];
    let mut truncated = false;
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let remaining = output_limit.saturating_sub(output.len());
        let keep = count.min(remaining);
        output.extend_from_slice(&buffer[..keep]);
        truncated |= keep < count;
    }
    Ok((output, truncated))
}

#[cfg(not(any(kani, verus)))]
fn parse_zizmor_output(stdout: &str) -> std::io::Result<Vec<Finding>> {
    let parsed: serde_json::Value = serde_json::from_str(stdout).map_err(|error| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("zizmor returned invalid JSON: {error}"),
        )
    })?;
    let Some(items) = parsed.as_array() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "zizmor JSON output must be an array of findings",
        ));
    };
    Ok(items
        .iter()
        .map(|item| Finding {
            file: item
                .get("file")
                .and_then(|v| v.as_str())
                .unwrap_or("<unknown>")
                .to_owned(),
            line: item
                .get("line")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize),
            rule: item
                .get("ident")
                .or_else(|| item.get("rule"))
                .and_then(|v| v.as_str())
                .unwrap_or("zizmor-finding")
                .to_owned(),
            message: item
                .get("desc")
                .or_else(|| item.get("message"))
                .and_then(|v| v.as_str())
                .unwrap_or("zizmor reported a finding with no description")
                .to_owned(),
        })
        .collect())
}

/// Static metadata about the optional `zizmor` integration, shown on the
/// dashboard's "Learn more" page before an operator enables it. Kept as
/// plain data (not fetched from anywhere) so the credit/license summary
/// shown to the operator can't silently drift from what's actually
/// bundled or change without a GitRun release — if zizmor's real license
/// terms ever change, this struct is the place to update to match.
#[derive(Debug, Clone, Serialize)]
#[cfg(not(any(kani, verus)))]
pub struct ZizmorInfo {
    pub name: &'static str,
    pub author: &'static str,
    pub homepage: &'static str,
    pub repository: &'static str,
    pub license_name: &'static str,
    pub license_url: &'static str,
    pub description: &'static str,
    /// Short, factual summary of what accepting means, shown directly
    /// above the accept button - not the full license text (linked
    /// instead via `license_url`), because most people won't read a full
    /// license in a modal and a short accurate summary serves the consent
    /// step better than a wall of legal text no one scrolls through.
    pub terms_summary: &'static str,
}

// Keep the optional analyzer metadata centralized so enabling it remains auditable.
#[cfg(not(any(kani, verus)))]
pub fn zizmor_info() -> ZizmorInfo {
    ZizmorInfo {
        name: "zizmor",
        author: "William Woodruff and the zizmor project (zizmorcore)",
        homepage: "https://docs.zizmor.sh",
        repository: "https://github.com/zizmorcore/zizmor",
        license_name: "MIT License",
        license_url: "https://github.com/zizmorcore/zizmor/blob/main/LICENSE",
        description: "zizmor is a third-party, open-source static analysis tool for GitHub Actions. GitRun can optionally run it against a repository's workflow files before a job starts, in addition to GitRun's own built-in checks, to catch a wider range of known workflow security issues (template injection, credential leakage, excessive permissions, and more).",
        terms_summary: "zizmor is MIT-licensed: free to use, including here, with no warranty and no obligation on GitRun's part beyond keeping this credit. GitRun does not modify zizmor or bundle its source — enabling this downloads the official zizmor binary via `cargo install` from crates.io the first time it's needed. Full license text at the link above.",
    }
}

/// Checks whether the optional analyzer is available without allowing an
/// unbounded version-probe subprocess to hang the dashboard.
#[cfg(not(any(kani, verus)))]
pub fn zizmor_is_installed() -> bool {
    let mut command = Command::new("zizmor");
    command.arg("--version");
    matches!(
        run_bounded_command(
            command,
            Duration::from_secs(10),
            64 * 1024,
        ),
        Ok(output) if output.status.success()
    )
}

/// Installs `zizmor` via `cargo install zizmor` if it isn't already on
/// `PATH`. Called by the dashboard's "enable" flow ONLY after the operator
/// has accepted the license/terms dialog (see
/// `Config::gsr_zizmor_license_accepted` — this function does not itself
/// check that flag; the dashboard command wrapping it is responsible for
/// gating on it, matching how every other GSR danger-gate check lives in
/// `Config::validate` rather than being re-implemented at each call site).
///
/// Already-installed is treated as success with no reinstall — this is an
/// idempotent "make sure it's available" call, not a forced upgrade.
#[cfg(not(any(kani, verus)))]
pub fn ensure_zizmor_installed() -> std::io::Result<InstallOutcome> {
    let mut version_command = Command::new("zizmor");
    version_command.arg("--version");
    match run_bounded_command(version_command, Duration::from_secs(10), 64 * 1024) {
        Ok(output) if output.status.success() => return Ok(InstallOutcome::AlreadyInstalled),
        Ok(_) => {
            // A broken installed binary can be repaired by the pinned install below.
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // Expected first-install path.
        }
        Err(error) => {
            return Ok(InstallOutcome::Failed(format!(
                "could not verify existing zizmor binary: {error}"
            )));
        }
    }

    // cargo install is a network/build operation, so bound both its lifetime
    // and retained diagnostics rather than using Command::output() indefinitely.
    let mut install_command = Command::new("cargo");
    install_command
        .arg("install")
        .arg("--locked")
        .arg("--version")
        .arg("1.30.1")
        .arg("zizmor");
    let output = run_bounded_command(
        install_command,
        Duration::from_secs(15 * 60),
        16 * 1024 * 1024,
    )?;
    if output.status.success() {
        Ok(InstallOutcome::Installed)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Ok(InstallOutcome::Failed(if stderr.is_empty() {
            format!("cargo install zizmor exited with {}", output.status)
        } else {
            stderr
        }))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", content = "detail")]
#[cfg(not(any(kani, verus)))]
pub enum InstallOutcome {
    AlreadyInstalled,
    Installed,
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_requests_after_the_old_per_workflow_limit() {
        let mut workflow = String::from("jobs:\\n  caller:\\n    steps:\\n");
        for index in 0..65 {
            workflow.push_str(&format!(
                "      - run: GitDockRun --job target-{index} --connect\\n"
            ));
        }
        let requests = scan_dock_requests("ci.yml", &workflow);
        assert_eq!(requests.len(), 65);
        assert_eq!(requests.last().unwrap().target_job, "target-64");
    }

    #[test]
    fn detects_gitdockrun_job_reference() {
        let workflow =
            "jobs:\n  build:\n    steps:\n      - run: GitDockRun --job build-cache --connect\n";
        let requests = scan_dock_requests("ci.yml", workflow);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].target_job, "build-cache");
        assert_eq!(requests[0].calling_job.as_deref(), Some("build"));
        assert_eq!(requests[0].operation, DockOperation::Connect);
    }
    #[test]
    fn flags_pull_request_target_with_head_checkout() {
        let workflow = "on: pull_request_target\njobs:\n  build:\n    steps:\n      - uses: actions/checkout@v4\n        with:\n          ref: ${{ github.event.pull_request.head.sha }}\n";
        let findings = scan("ci.yml", workflow);
        assert!(findings
            .iter()
            .any(|f| f.rule == "pull_request_target-with-head-checkout"));
    }

    #[test]
    fn does_not_flag_pull_request_target_alone() {
        let workflow =
            "on: pull_request_target\njobs:\n  build:\n    steps:\n      - run: echo hello\n";
        let findings = scan("ci.yml", workflow);
        assert!(findings.is_empty());
    }

    #[test]
    fn flags_unsecure_commands_opt_out() {
        let workflow = "env:\n  ACTIONS_ALLOW_UNSECURE_COMMANDS: true\n";
        let findings = scan("ci.yml", workflow);
        assert!(findings
            .iter()
            .any(|f| f.rule == "unsecure-commands-enabled"));
    }

    #[test]
    fn flags_template_injection_from_issue_title() {
        let workflow =
            "jobs:\n  build:\n    steps:\n      - run: echo \"${{ github.event.issue.title }}\"\n";
        let findings = scan("ci.yml", workflow);
        assert!(findings.iter().any(|f| f.rule == "template-injection-risk"));
    }

    #[test]
    fn flags_template_injection_inside_multiline_run_block() {
        let workflow = "jobs:\n  build:\n    steps:\n      - run: |\n          echo \"${{ github.event.issue.title }}\"\n";
        let findings = scan("ci.yml", workflow);
        assert!(findings
            .iter()
            .any(|f| f.rule == "template-injection-risk" && f.line == Some(5)));
    }

    #[test]
    fn does_not_scan_expressions_outside_run_blocks() {
        let workflow = "env:\n  TITLE: \"${{ github.event.issue.title }}\"\njobs:\n  build:\n    steps:\n      - run: echo safe\n";
        assert!(scan("ci.yml", workflow).is_empty());
    }

    #[test]
    fn does_not_flag_safe_expression_contexts() {
        let workflow = "jobs:\n  build:\n    steps:\n      - run: echo \"${{ matrix.os }}\"\n";
        let findings = scan("ci.yml", workflow);
        assert!(findings.is_empty());
    }

    #[test]
    fn clean_workflow_produces_no_findings() {
        let workflow = "name: CI\non:\n  push:\njobs:\n  build:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n      - run: cargo build\n";
        assert!(scan("ci.yml", workflow).is_empty());
    }

    #[test]
    fn validate_workflows_dir_on_missing_dir_is_empty_not_an_error() {
        let dir =
            std::env::temp_dir().join(format!("gitrun-workflows-missing-{}", std::process::id()));
        let report = validate_workflows_dir(&dir).unwrap();
        assert!(report.is_clean());
    }

    #[test]
    fn validate_workflows_dir_scans_yml_files() {
        let dir = std::env::temp_dir().join(format!("gitrun-workflows-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("risky.yml"),
            "env:\n  ACTIONS_ALLOW_UNSECURE_COMMANDS: true\n",
        )
        .unwrap();
        std::fs::write(dir.join("notes.txt"), "not a workflow").unwrap();
        let report = validate_workflows_dir(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].file, "risky.yml");
    }

    #[cfg(unix)]
    #[test]
    fn validate_workflows_dir_ignores_symlinked_workflow_files() {
        use std::os::unix::fs::symlink;
        let dir =
            std::env::temp_dir().join(format!("gitrun-workflows-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let outside = dir.with_extension("outside.yml");
        std::fs::write(
            &outside,
            "env:\\n  ACTIONS_ALLOW_UNSECURE_COMMANDS: true\\n",
        )
        .unwrap();
        symlink(&outside, dir.join("linked.yml")).unwrap();
        let report = validate_workflows_dir(&dir).unwrap();
        assert!(report.is_clean());
        std::fs::remove_dir_all(&dir).unwrap();
        let _ = std::fs::remove_file(outside);
    }

    #[test]
    fn run_zizmor_missing_binary_is_none_not_an_error() {
        // In this sandbox zizmor is not installed - this exercises the
        // exact "optional enhancement, absence is fine" path described in
        // the module docs. If zizmor ever IS present in a future CI/dev
        // environment for this repo, this assertion would need updating
        // to accept Some(_) too; documented here rather than silently
        // becoming a flaky test.
        let dir = std::env::temp_dir();
        let result =
            run_zizmor_command("__gitrun_zizmor_binary_that_should_not_exist__", &dir).unwrap();
        assert!(result.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn analyzer_timeout_is_bounded() {
        let mut command = Command::new("/bin/sleep");
        command.arg("5");
        let error = run_bounded_command(command, Duration::from_millis(20), 1024).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    }

    #[cfg(unix)]
    #[test]
    fn analyzer_exit_kills_descendant_holding_output_pipe() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "(sleep 5) & exit 0"]);
        let started = Instant::now();
        let result = run_bounded_command(command, Duration::from_secs(2), 1024).unwrap();
        assert!(result.status.success());
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "descendant kept analyzer output pipe open past parent exit"
        );
    }

    #[cfg(unix)]
    #[test]
    fn analyzer_output_limit_is_enforced() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "printf '1234567890'"]);
        let error = run_bounded_command(command, Duration::from_secs(1), 4).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn zizmor_invalid_json_is_reported_instead_of_becoming_no_findings() {
        let error = parse_zizmor_output("not-json").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn zizmor_unexpected_json_shape_is_reported() {
        let error = parse_zizmor_output(r#"{"findings":[]}"#).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn zizmor_info_has_required_credit_fields() {
        let info = zizmor_info();
        assert_eq!(info.license_name, "MIT License");
        assert!(info.repository.contains("github.com"));
        assert!(!info.author.is_empty());
        assert!(!info.terms_summary.is_empty());
    }
}

#[cfg(kani)]
mod kani_verification {
    use super::DockOperation;

    /// Proves every public Dock operation retains its canonical wire spelling.
    #[kani::proof]
    fn dock_operation_wire_names_are_total() {
        assert!(DockOperation::Connect.as_str() == "connect");
        assert!(DockOperation::Disconnect.as_str() == "disconnect");
        assert!(DockOperation::Melt.as_str() == "melt");
        assert!(DockOperation::Read.as_str() == "read");
        assert!(DockOperation::Write.as_str() == "write");
        assert!(DockOperation::Execute.as_str() == "execute");
    }
}

#[cfg(verus)]
mod verus_verification {
    use super::DockOperation;
    use vstd::prelude::*;

    verus! {
        /// Verifies the stable external name for every Dock operation.
        proof fn dock_operation_wire_names_are_total() {
            assert(DockOperation::Connect.as_str() == "connect");
            assert(DockOperation::Disconnect.as_str() == "disconnect");
            assert(DockOperation::Melt.as_str() == "melt");
            assert(DockOperation::Read.as_str() == "read");
            assert(DockOperation::Write.as_str() == "write");
            assert(DockOperation::Execute.as_str() == "execute");
        }
    }
}

#[cfg(kani)]
#[allow(dead_code)]
fn main() {}

#[cfg(verus)]
fn main() {}
