//! Entry point for gitrun-gsr-agent.
//!
//! The protected policy snapshot is authoritative. Normal shell invocations
//! use the lightweight shell layer; runner-container startup passes
//! --supervise-runner so PID 1 becomes the kernel-backed GSR supervisor.

use gitrun_core::Config;
use std::path::Path;

const GSR_POLICY_FILE: &str = "/run/gitrun/gsr-policy.env";
const GSR_EVENTS_PATH: &str = "/run/gitrun/gsr-events.jsonl";
const SUPERVISE_ARG: &str = "--supervise-runner";
const SUPERVISE_EXEC_ARG: &str = "--supervise-exec";

fn main() {
    if let Err(reason) = gitrun_platform::ensure_supported_runtime() {
        eprintln!("gitrun-gsr-agent: {reason}");
        std::process::exit(2);
    }

    let config = match Config::from_env_file(GSR_POLICY_FILE) {
        Ok(config) => config,
        Err(error) => {
            eprintln!(
                "gitrun-gsr-agent: failed to load protected policy from {GSR_POLICY_FILE}, refusing to run: {error}"
            );
            std::process::exit(1);
        }
    };

    let events_path = Path::new(GSR_EVENTS_PATH);
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let exit_code = match arguments.first().map(String::as_str) {
        Some(SUPERVISE_ARG) => gitrun_gsr::agent::supervise_runner(events_path, &config),
        Some(SUPERVISE_EXEC_ARG) => {
            if arguments.get(1).map(String::as_str) != Some("--") || arguments.len() < 3 {
                eprintln!("gitrun-gsr-agent: --supervise-exec requires -- followed by an executable and optional arguments");
                125
            } else {
                gitrun_gsr::agent::supervise_command(
                    events_path,
                    &config,
                    &arguments[2],
                    &arguments[3..],
                )
            }
        }
        _ => gitrun_gsr::agent::run(events_path, &config),
    };
    std::process::exit(exit_code);
}
