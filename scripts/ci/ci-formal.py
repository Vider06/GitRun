#!/usr/bin/env python3
"""Python orchestration for Kani and Verus production proofs."""

import csv
import os
import re
import selectors
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(os.environ.get("GITHUB_WORKSPACE", Path.cwd())).resolve()
TEMP = Path(os.environ.get("RUNNER_TEMP", Path("/tmp")))
KANI_REQUIRED = [
    "update_policy_acceptance_is_exact",
    "release_type_wire_values_are_total",
    "update_policy_wire_values_are_total",
    "api_operation_matrix_matches_the_closed_contract",
    "desired_count_respects_bounds_for_all_u32_inputs",
    "pid_range_is_exact",
    "recovery_action_names_are_total_and_exact",
    "cooldown_seconds_are_bounded",
    "growth_ceiling_is_bounded_and_saturating",
    "dock_operation_wire_names_are_total",
    "runner_floor_predicate_matches_the_capacity_contract",
    "automation_action_wire_names_are_total",
    "repository_component_byte_alphabet_is_closed",
    "repository_component_byte_policy_is_exact",
    "violation_action_config_mapping_is_total",
    "simple_command_byte_alphabet_is_closed",
    "decision_filename_byte_code_is_injective",
    "decision_filename_literal_alphabet_is_closed",
    "github_app_numeric_id_must_be_positive",
    "github_app_id_string_validation_rejects_invalid_values",
    "severity_critical_classification_is_exact",
    "shell_dispatch_never_crosses_shell_families",
    "workload_routing_byte_alphabet_is_exact",
    "workload_routing_id_requires_canonical_prefix_length_and_hex_case",
    "control_manager_action_allowlist_is_closed",
    "matching_quote_bytes_is_exact_over_all_byte_pairs",
    "env_token_unquoting_preserves_unmatched_and_unquoted_values",
    "ascii_digit_classifier_is_exact",
    "repository_component_byte_alphabet_is_exact",
    "config_id_and_repository_boundaries_are_exact",
    "bounded_runner_target_respects_limits_for_all_u32_inputs",
    "only_rfc1918_ipv4_octets_are_accepted",
    "ascii_lowercase_label_byte_is_exact_over_all_u8_values",
    "workload_label_comparison_is_ascii_case_insensitive",
    "dock_binding_identity_requires_every_field_and_positive_run_id",
    "api_operation_authorization_is_fail_closed",
    "channel_key_nonce_and_mac_lengths_are_exact",
    "timestamp_skew_check_is_symmetric_and_overflow_safe",
    "memory_measurements_reject_impossible_available_values",
    "host_memory_reserve_never_underflows",
    "compatibility_severity_aggregation_is_total_and_ordered",
    "repository_override_cannot_reenable_global_api",
    "predictive_peak_is_bounded_for_all_u32_inputs",
    "api_parser_rejects_duplicate_arguments_and_operations",
    "release_type_marker_is_a_closed_three_value_contract",
    "vm_name_shape_is_fail_closed_for_all_boolean_inputs",
    "cat_output_is_interactive_only",
    "api_retry_count_is_clamped_for_all_usize_inputs",
    "retryable_http_statuses_are_a_closed_set",
    "retry_backoff_is_bounded_to_one_through_eight_seconds",
    "rate_limit_wait_is_saturating_and_at_least_one_second",
    "registry_separator_is_exact_over_all_bytes",
    "image_pull_decision_distinguishes_local_and_registry_references",
    "wait_status_classification_is_exact_and_exclusive",
    "state_store_accepts_only_its_two_fixed_leaf_names",
    "trusted_executable_mode_rejects_group_or_other_writable_files",
    "recovery_critical_severity_classification_is_exact",
    "environment_variable_byte_alphabet_is_exact",
    "environment_variable_names_follow_shell_identifier_rules",
    "repository_identity_byte_alphabet_is_exact",
    "setup_nonce_hex_alphabet_is_exact",
    "setup_complete_flag_requires_exact_prefix_and_32_hex_bytes",
    "noop_backend_rejects_every_declared_api_operation_pair",
    "workload_id_hex_byte_alphabet_is_exact",
    "workload_routing_id_is_canonical_lowercase_hex",
    "sha256_digest_byte_alphabet_is_exact",
    "sha256_digest_requires_prefix_length_and_hex_payload",
    "updater_policy_choice_vocabulary_is_closed",
    "vault_secret_name_reserved_codepoints_are_rejected",
    "vault_scope_components_reject_only_the_storage_separator",
    "bootstrap_dockerfile_requires_minimal_build_context_and_safe_entrypoint",
    "platform_abi_and_package_manager_names_are_stable",
    "managed_service_names_do_not_cross_service_boundaries",
    "ban_expiry_timestamp_saturates_for_all_u64_inputs",
    "ban_is_active_uses_a_strict_expiry_boundary",
    "snapshot_name_length_is_bounded_for_all_usize_values",
]
KANI_SOURCES = [
    "crates/gitrun-core/src/api_policy.rs",
    "crates/gitrun-core/src/runner.rs",
    "crates/gitrun-gsr/src/watchdog.rs",
    "crates/gitrun-recovery/src/json_recovery.rs",
    "crates/gitrun-scheduler/src/backoff.rs",
    "crates/gitrun-smart-scheduler/src/queueing.rs",
    "crates/gitrun-core/src/workflow_validation.rs",
    "crates/gitrun-gsr/src/automation_gate.rs",
    "crates/gitrun-core/src/command_policy.rs",
    "crates/gitrun-core/src/hypervisor_decision.rs",
    "crates/gitrun-core/src/app_auth.rs",
    "crates/gitrun-gsr/src/events.rs",
    "crates/gitrun-gsr/src/agent.rs",
    "crates/gitrun-scheduler/src/docker.rs",
    "crates/gitrun-management/src/control_manager.rs",
    "crates/gitrun-core/src/github_auth.rs",
    "crates/gitrun-core/src/config.rs",
    "crates/gitrun-scheduler/src/reconcile.rs",
    "crates/gitrun-scheduler/src/vm_resolution.rs",
    "crates/gitrun-scheduler/src/logic_containers.rs",
    "crates/gitrun-scheduler/src/dock_registry.rs",
    "crates/gitrun-gsr/src/api_gate.rs",
    "crates/gitrun-exe/src/protocol.rs",
    "crates/gitrun-scheduler/src/resource_pressure.rs",
    "crates/gitrun-core/src/compatibility.rs",
    "crates/gitrun-core/src/settings.rs",
    "crates/gitrun-smart-scheduler/src/future_mapping.rs",
    "crates/gitrun-gsr/src/bin/gitrun-api.rs",
    "crates/gitrun-updater/src/release_policy.rs",
    "crates/gitrun-scheduler/src/vm.rs",
    "crates/gitrun-platform/src/lib.rs",
    "crates/gitrun-scheduler/src/github.rs",
    "crates/gitrun-scheduler/src/gtuu.rs",
    "crates/gitrun-gsr/src/exec_supervisor.rs",
    "crates/gitrun-core/src/state.rs",
    "crates/gitrun-management/src/backend.rs",
    "crates/gitrun-recovery/src/lib.rs",
    "crates/gitrun-scheduler/src/lib.rs",
    "crates/gitrun-scheduler/src/state.rs",
    "crates/gitrun-setup/src/lib.rs",
    "crates/gitrun-exe/src/lib.rs",
    "crates/gitrun-smart-scheduler/src/lib.rs",
    "crates/gitrun-updater/src/lib.rs",
    "crates/gitrun-updater/src/state.rs",
    "crates/gitrun-vault/src/lib.rs",
    "crates/gitrun-setup/src/resources.rs",
    "crates/gitrun-scheduler/src/gsr_poll.rs",
]
VERUS_SOURCES = [
    "crates/gitrun-core/src/api_policy.rs",
    "crates/gitrun-core/src/runner.rs",
    "crates/gitrun-gsr/src/watchdog.rs",
    "crates/gitrun-recovery/src/json_recovery.rs",
    "crates/gitrun-scheduler/src/backoff.rs",
    "crates/gitrun-smart-scheduler/src/queueing.rs",
    "crates/gitrun-core/src/workflow_validation.rs",
    "crates/gitrun-gsr/src/automation_gate.rs",
    "crates/gitrun-core/src/command_policy.rs",
    "crates/gitrun-core/src/hypervisor_decision.rs",
    "crates/gitrun-core/src/app_auth.rs",
    "crates/gitrun-gsr/src/events.rs",
    "crates/gitrun-gsr/src/agent.rs",
    "crates/gitrun-scheduler/src/docker.rs",
    "crates/gitrun-management/src/control_manager.rs",
    "crates/gitrun-core/src/github_auth.rs",
    "crates/gitrun-core/src/config.rs",
    "crates/gitrun-scheduler/src/reconcile.rs",
    "crates/gitrun-scheduler/src/vm_resolution.rs",
    "crates/gitrun-scheduler/src/logic_containers.rs",
    "crates/gitrun-scheduler/src/dock_registry.rs",
    "crates/gitrun-gsr/src/api_gate.rs",
    "crates/gitrun-exe/src/protocol.rs",
    "crates/gitrun-scheduler/src/resource_pressure.rs",
    "crates/gitrun-core/src/compatibility.rs",
    "crates/gitrun-core/src/settings.rs",
    "crates/gitrun-smart-scheduler/src/future_mapping.rs",
    "crates/gitrun-gsr/src/bin/gitrun-api.rs",
    "crates/gitrun-updater/src/policy_logic.rs",
    "crates/gitrun-updater/src/release_policy.rs",
    "crates/gitrun-scheduler/src/vm.rs",
    "crates/gitrun-cli/src/presenter.rs",
    "crates/gitrun-cli/src/repo_component.rs",
    "crates/gitrun-platform/src/lib.rs",
    "crates/gitrun-scheduler/src/github.rs",
    "crates/gitrun-scheduler/src/gtuu.rs",
    "crates/gitrun-gsr/src/exec_supervisor.rs",
    "crates/gitrun-core/src/state.rs",
    "crates/gitrun-management/src/backend.rs",
    "crates/gitrun-recovery/src/lib.rs",
    "crates/gitrun-scheduler/src/lib.rs",
    "crates/gitrun-scheduler/src/state.rs",
    "crates/gitrun-setup/src/lib.rs",
    "crates/gitrun-exe/src/lib.rs",
    "crates/gitrun-smart-scheduler/src/lib.rs",
    "crates/gitrun-updater/src/lib.rs",
    "crates/gitrun-updater/src/state.rs",
    "crates/gitrun-vault/src/lib.rs",
    "crates/gitrun-setup/src/resources.rs",
    "crates/gitrun-scheduler/src/gsr_poll.rs",
]


def cargo_console_line(line):
    """Render one Cargo output line without verbose compiler/build events."""
    if re.match(r"^Running .*/rustc(?:\s|$)", line):
        return ""
    try:
        item = __import__("json").loads(line)
    except ValueError:
        return line
    if not isinstance(item, dict):
        return line
    if item.get("reason") == "compiler-message":
        rendered = (item.get("message") or {}).get("rendered") or ""
        if rendered:
            return rendered if rendered.endswith("\n") else rendered + "\n"
        return ""
    if item.get("reason") in (
        "compiler-artifact",
        "build-script-executed",
        "build-finished",
    ):
        return ""
    return line


def run_stream(args, label, timeout_seconds=2700, env=None):
    logdir = TEMP / "gitrun-ci/logs"
    logdir.mkdir(parents=True, exist_ok=True)
    slug = re.sub(r"[^A-Za-z0-9_.-]", "_", label)
    log = logdir / (slug + ".log")
    print("::group::" + label)
    print("+", " ".join(map(str, args)), flush=True)
    proc = subprocess.Popen(
        list(map(str, args)),
        cwd=ROOT,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        bufsize=0,
        start_new_session=True,
    )
    output = []
    is_cargo = bool(args) and Path(str(args[0])).name == "cargo"
    pending_console_line = ""

    def emit_console(chunk, final=False):
        nonlocal pending_console_line
        if not is_cargo:
            if chunk:
                print(chunk, end="", flush=True)
            return
        pending_console_line += chunk
        while "\n" in pending_console_line:
            line, pending_console_line = pending_console_line.split("\n", 1)
            rendered = cargo_console_line(line + "\n")
            if rendered:
                print(rendered, end="", flush=True)
        if final and pending_console_line:
            rendered = cargo_console_line(pending_console_line)
            if rendered:
                print(rendered, end="", flush=True)
            pending_console_line = ""

    started = time.monotonic()
    selector = selectors.DefaultSelector()
    selector.register(proc.stdout, selectors.EVENT_READ)
    timed_out = False
    with log.open("w", encoding="utf-8") as stream:
        while selector.get_map():
            if time.monotonic() - started > timeout_seconds:
                timed_out = True
                try:
                    os.killpg(proc.pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
                try:
                    proc.wait(timeout=30)
                except subprocess.TimeoutExpired:
                    try:
                        os.killpg(proc.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                break
            for key, _ in selector.select(timeout=0.25):
                data = os.read(key.fd, 4096)
                if not data:
                    selector.unregister(key.fileobj)
                    continue
                chunk = data.decode("utf-8", errors="replace")
                output.append(chunk)
                stream.write(chunk)
                stream.flush()
                emit_console(chunk)
        if timed_out:
            tail = (
                proc.stdout.read().decode("utf-8", errors="replace")
                if proc.stdout
                else ""
            )
            if tail:
                output.append(tail)
                stream.write(tail)
                emit_console(tail)
        emit_console("", final=True)
    rc = proc.wait()
    if timed_out:
        rc = 124
    print("::endgroup::", flush=True)
    return rc, "".join(output), log


def diagnostic(step, command, rc, log):
    target = ROOT / "scripts/ci/ci-job-report.py"
    if target.is_file():
        subprocess.run(
            [
                sys.executable,
                str(target),
                "diagnostic",
                "--step",
                step,
                "--command",
                command,
                "--exit-code",
                str(rc),
                "--log-file",
                str(log),
            ],
            cwd=ROOT,
            check=False,
        )


def record(path, source, status):
    with path.open("a", encoding="utf-8") as f:
        f.write(f"{source}\t{status}\n")


def record_scoped_failure(path, sources, output):
    """Attribute failures only to sources named by target diagnostics.

    Other sources in a failed package/workspace invocation were not disproven.
    """
    output = output.replace("\\", "/")
    for source in sources:
        record(path, source, "FAILED" if source in output else "UNVERIFIED")


def report(title, results, phase, rc):
    counts = {"PROVEN": 0, "FAILED": 0, "UNVERIFIED": 0}
    if results.exists():
        with results.open(encoding="utf-8") as f:
            for line in f:
                parts = line.rstrip("\n").split("\t")
                if len(parts) == 2 and parts[1] in counts:
                    counts[parts[1]] += 1
    summary = os.getenv("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write(
                f"### {title} production proof coverage\n\n| Result | Sources |\n|---|---:|\n"
            )
            for key, value in counts.items():
                f.write(f"| {key} | {value} |\n")
            f.write(f"\nExecution phase: {phase} (exit {rc}).\n\n")
    return counts


def write_kani_coverage(inventory, coverage, results):
    statuses = {}
    if results.exists():
        with results.open(encoding="utf-8") as f:
            for line in f:
                row = line.rstrip("\n").split("\t")
                if len(row) == 2:
                    statuses[row[0]] = row[1]
    if not inventory.exists():
        return
    with (
        inventory.open(encoding="utf-8") as source,
        coverage.open("w", encoding="utf-8") as target,
    ):
        target.write("SOURCE_FILE\tKANI_STATUS\tPACKAGE\tROLE\n")
        for line in source:
            row = line.rstrip("\n").split("\t")
            if len(row) == 4 and row[0] == "INVENTORIED":
                target.write(
                    f"{row[1]}\t{statuses.get(row[1], 'UNVERIFIED')}\t{row[2]}\t{row[3]}\n"
                )


def kani():
    expected = "0.68.0"
    tool = shutil.which("kani")
    if not tool:
        raise RuntimeError(
            "Kani is not installed; refusing to report formal verification as successful"
        )
    rc, version, _ = run_stream([tool, "--version"], "kani-version", 30)
    if rc or expected not in version:
        raise RuntimeError(
            f"Unexpected Kani version: {version.strip()} (expected {expected})"
        )
    results = TEMP / "gitrun-kani-proof-results.tsv"
    coverage = TEMP / "gitrun-kani-source-coverage.tsv"
    inventory = TEMP / "gitrun-rust-source-inventory.tsv"
    results.write_text("", encoding="utf-8")
    phase = "preflight"
    failures = 0
    policy = "verification/kani/updater_policy.rs"
    for source in KANI_SOURCES + [
        policy,
        "crates/gitrun-updater/src/policy_logic.rs",
        "crates/gitrun-cli/src/presenter.rs",
        "crates/gitrun-cli/src/repo_component.rs",
    ]:
        if not (ROOT / source).is_file() or (ROOT / source).stat().st_size == 0:
            raise RuntimeError("Required Kani proof source is missing: " + source)
    for harness in KANI_REQUIRED:
        found = False
        for source in KANI_SOURCES + [
            "crates/gitrun-updater/src/policy_logic.rs",
            "crates/gitrun-cli/src/presenter.rs",
            "crates/gitrun-cli/src/repo_component.rs",
        ]:
            lines = (ROOT / source).read_text(encoding="utf-8").splitlines()
            for i, line in enumerate(lines):
                if re.search(r"\bfn\s+" + re.escape(harness) + r"\s*\(", line):
                    if any("#[kani::proof]" in x for x in lines[max(0, i - 5) : i]):
                        found = True
                        break
            if found:
                break
        if not found:
            raise RuntimeError(
                "Required Kani proof harness or its proof attribute is missing: "
                + harness
            )
    proof_count = sum(
        text.count("#[kani::proof]")
        for p in (ROOT / "crates").rglob("*.rs")
        for text in [p.read_text(encoding="utf-8", errors="replace")]
    )
    if proof_count < len(KANI_REQUIRED):
        raise RuntimeError(
            f"Formal verification has too few proof harnesses: {proof_count}"
        )
    tools = TEMP / "gitrun-ci/tools.tsv"
    tools.parent.mkdir(parents=True, exist_ok=True)
    with tools.open("a", encoding="utf-8") as f:
        f.write(f"Kani\t{version.strip()}\n")
    print(
        f"Kani version: {version.strip()}; required production harnesses: {len(KANI_REQUIRED)}; total proof annotations: {proof_count}"
    )
    phase = "proof"

    def execute(label, args, sources):
        nonlocal failures
        rc, out, log = run_stream(args, label, 2700)
        if rc == 0:
            for source in sources:
                record(results, source, "PROVEN")
        else:
            failures += 1
            record_scoped_failure(results, sources, out)
            diagnostic(label, " ".join(map(str, args)), rc, log)
            print(
                f"::error::{label} failed (exit {rc}); continuing with remaining proof targets"
            )

    execute(
        "kani-target-updater-policy",
        [tool, policy],
        ["crates/gitrun-updater/src/policy_logic.rs", policy],
    )
    execute(
        "kani-target-cli-presenter",
        [tool, "crates/gitrun-cli/src/presenter.rs"],
        ["crates/gitrun-cli/src/presenter.rs"],
    )
    execute(
        "kani-target-cli-repo-component",
        [tool, "crates/gitrun-cli/src/repo_component.rs"],
        ["crates/gitrun-cli/src/repo_component.rs"],
    )
    execute(
        "kani-binary-gitrun-gsr-gitrun-api",
        ["cargo", "--locked", "kani", "-p", "gitrun-gsr", "--bin", "gitrun-api"],
        ["crates/gitrun-gsr/src/bin/gitrun-api.rs"],
    )
    packages = []
    for source in KANI_SOURCES:
        package = source.split("/")[1]
        if package != "gitrun-cli" and package not in packages:
            packages.append(package)
    for package in packages:
        sources = [
            x
            for x in KANI_SOURCES
            if x.startswith("crates/" + package + "/")
            and x != "crates/gitrun-gsr/src/bin/gitrun-api.rs"
        ]
        execute(
            "kani-package-" + package,
            ["cargo", "--locked", "kani", "-p", package, "--lib"],
            sources,
        )
    write_kani_coverage(inventory, coverage, results)
    counts = report(
        "Kani", results, "complete" if failures == 0 else phase, 1 if failures else 0
    )
    print(f"Kani results: {counts}")
    if failures:
        raise SystemExit(1)


def parse_verus_counts(output):
    matches = re.findall(
        r"verification results::\s*([0-9]+)\s+verified,\s*([0-9]+)\s+errors", output
    )
    if not matches:
        return None
    return int(matches[-1][0]), int(matches[-1][1])


def verus():
    verus = os.getenv("VERUS_PATH", str(TEMP / "verus/installed/verus"))
    multiple = os.getenv("VERUS_MULTIPLE_ERRORS", "500")
    if not Path(verus).is_file() or not os.access(verus, os.X_OK):
        raise RuntimeError("Verus executable is missing or not executable: " + verus)
    if not shutil.which("cargo-verus"):
        raise RuntimeError(
            "cargo-verus is missing; multi-crate production proofs require Cargo integration"
        )
    results = TEMP / "gitrun-verus-proof-results.tsv"
    results.write_text("", encoding="utf-8")
    phase = "preflight"
    failures = 0
    env = os.environ.copy()
    env["CARGO_BUILD_JOBS"] = "1"
    for source in VERUS_SOURCES:
        if not (ROOT / source).is_file() or (ROOT / source).stat().st_size == 0:
            raise RuntimeError(
                "Required Verus production proof source is missing: " + source
            )
    scheduled = set(VERUS_SOURCES + ["verification/kani/updater_policy.rs"])
    manifest = ROOT / "verification/source-proof-map.tsv"
    if manifest.is_file():
        with manifest.open(encoding="utf-8", newline="") as f:
            for row in csv.DictReader(f, delimiter="\t"):
                if (
                    row.get("STATUS") == "IMPLEMENTED"
                    and row.get("SOURCE_FILE") not in scheduled
                ):
                    raise RuntimeError(
                        "IMPLEMENTED Verus source is not scheduled: "
                        + str(row.get("SOURCE_FILE"))
                    )
    version_rc, version, _ = run_stream([verus, "--version"], "verus-version", 30, env)
    if version_rc:
        raise RuntimeError("Could not read Verus version")
    tools = TEMP / "gitrun-ci/tools.tsv"
    tools.parent.mkdir(parents=True, exist_ok=True)
    with tools.open("a", encoding="utf-8") as f:
        f.write("Verus\t" + version.splitlines()[0] + "\n")
        cr = subprocess.run(
            ["cargo", "verus", "--version"],
            text=True,
            capture_output=True,
            env=env,
            check=False,
        )
        f.write(
            "cargo-verus\t"
            + (
                (cr.stdout or cr.stderr).splitlines()[0]
                if cr.stdout or cr.stderr
                else "unknown"
            )
            + "\n"
        )

    def target(entrypoint, sources):
        nonlocal failures
        args = [
            verus,
            "--expand-errors",
            "--time",
            "--time-expanded",
            "--log-all",
            "--multiple-errors",
            multiple,
            "--cfg",
            "verus",
            entrypoint,
        ]
        rc, out, log = run_stream(
            args, "verus-target-" + entrypoint.replace("/", "-"), 2700, env
        )
        if rc:
            failures += 1
            for source in sources:
                record(results, source, "FAILED")
            diagnostic("verus-target-" + entrypoint, " ".join(args), rc, log)
            return
        counts = parse_verus_counts(out)
        minimum = max(1, len(sources))
        if counts is None or counts[0] < minimum or counts[1] != 0:
            failures += 1
            for source in sources:
                record(results, source, "UNVERIFIED")
            diagnostic("verus-result-" + entrypoint, " ".join(args), 1, log)
            print(
                f"::error::Verus returned insufficient or invalid result counts for {entrypoint}"
            )
            return
        for source in sources:
            record(results, source, "PROVEN")

    phase = "smoke"
    smoke_args = [
        verus,
        "--expand-errors",
        "--time",
        "--time-expanded",
        "--log-all",
        "--multiple-errors",
        multiple,
        "--cfg",
        "verus",
        "verification/verus/smoke.rs",
    ]
    rc, out, log = run_stream(smoke_args, "verus-smoke", 2700, env)
    if rc:
        diagnostic("verus-smoke", " ".join(smoke_args), rc, log)
        raise SystemExit(rc)
    counts = parse_verus_counts(out)
    if counts is None or counts[0] < 1 or counts[1] != 0:
        diagnostic("verus-smoke-summary", " ".join(smoke_args), 1, log)
        raise RuntimeError("Verus smoke returned no valid proof summary")
    phase = "proof"
    target("crates/gitrun-cli/src/presenter.rs", ["crates/gitrun-cli/src/presenter.rs"])
    target(
        "crates/gitrun-cli/src/repo_component.rs",
        ["crates/gitrun-cli/src/repo_component.rs"],
    )
    target(
        "verification/kani/updater_policy.rs", ["verification/kani/updater_policy.rs"]
    )
    excluded = {
        "crates/gitrun-cli/src/presenter.rs",
        "crates/gitrun-cli/src/repo_component.rs",
        "crates/gitrun-gsr/src/bin/gitrun-api.rs",
    }
    package_order = []
    for source in VERUS_SOURCES:
        if source in excluded:
            continue
        package = source.split("/")[1]
        if package not in package_order:
            package_order.append(package)
    workspace_sources = [x for x in VERUS_SOURCES if x not in excluded]
    print(
        f"Verifying production invariants across the Cargo workspace ({len(package_order)} packages)."
    )
    for package in package_order:
        rc, out, log = run_stream(
            ["cargo", "clean", "-p", package], "verus-clean-" + package, 300, env
        )
        if rc:
            raise RuntimeError("Cargo clean failed for Verus package " + package)
    args = [
        "cargo",
        "-vv",
        "verus",
        "verify",
        "--locked",
        "--workspace",
        "--exclude",
        "gitrun-dashboard-tauri",
        "--lib",
        "--",
        "--expand-errors",
        "--time",
        "--time-expanded",
        "--log-all",
        "--multiple-errors",
        multiple,
        "--cfg",
        "verus",
    ]
    rc, out, log = run_stream(args, "verus-workspace", 2700, env)
    if rc:
        failures += 1
        record_scoped_failure(results, workspace_sources, out)
        diagnostic("verus-workspace", " ".join(args), rc, log)
    else:
        summaries = re.findall(
            r"verification results::\s*([0-9]+)\s+verified,\s*([0-9]+)\s+errors", out
        )
        if len(summaries) < len(package_order) + 1 or any(
            int(err) != 0 for _, err in summaries
        ):
            failures += 1
            for source in workspace_sources:
                record(results, source, "UNVERIFIED")
            diagnostic("verus-workspace-summary", " ".join(args), 1, log)
        else:
            for source in workspace_sources:
                record(results, source, "PROVEN")
    rc, out, log = run_stream(
        ["cargo", "clean", "-p", "gitrun-gsr"], "verus-clean-gitrun-gsr", 300, env
    )
    if rc:
        raise RuntimeError("Cargo clean failed for gitrun-gsr binary proof")
    args = [
        "cargo",
        "-vv",
        "verus",
        "verify",
        "--locked",
        "-p",
        "gitrun-gsr",
        "--bin",
        "gitrun-api",
        "--",
        "--expand-errors",
        "--time",
        "--time-expanded",
        "--log-all",
        "--multiple-errors",
        multiple,
        "--cfg",
        "verus",
    ]
    rc, out, log = run_stream(args, "verus-binary-gitrun-gsr-gitrun-api", 2700, env)
    source = "crates/gitrun-gsr/src/bin/gitrun-api.rs"
    if rc:
        failures += 1
        record(results, source, "FAILED")
        diagnostic("verus-binary-gitrun-api", " ".join(args), rc, log)
    else:
        counts = parse_verus_counts(out)
        if counts is None or counts[0] < 1 or counts[1] != 0:
            failures += 1
            record(results, source, "UNVERIFIED")
            diagnostic("verus-binary-result-gitrun-api", " ".join(args), 1, log)
        else:
            record(results, source, "PROVEN")
    counts = report(
        "Verus", results, "complete" if failures == 0 else phase, 1 if failures else 0
    )
    print(f"Verus results: {counts}")
    if failures:
        raise SystemExit(1)


if __name__ == "__main__":
    if len(sys.argv) != 2 or sys.argv[1] not in ("kani", "verus"):
        raise SystemExit("usage: ci-formal.py kani|verus")
    (kani if sys.argv[1] == "kani" else verus)()
