"""Shared structural contracts for GitRun CI workflow execution."""

import re
import shlex

import yaml


def _python_entry_point(command: str) -> bool:
    """Accept one direct Python script invocation without shell composition."""
    if not command or "\n" in command or "\r" in command:
        return False
    if (
        any(token in command for token in (";", "&", "|", ">", "<", "$("))
        or chr(96) in command
    ):
        return False
    try:
        arguments = shlex.split(command, posix=True)
    except ValueError:
        return False
    if len(arguments) < 2 or arguments[0] != "python3":
        return False
    script = arguments[1]
    parts = script.split("/")
    return (
        script.startswith("scripts/")
        and script.endswith(".py")
        and all(part not in ("", ".", "..") for part in parts)
        and re.fullmatch(r"[A-Za-z0-9_.-]+", parts[-1][:-3]) is not None
    )


def ci_execution_contract_errors(workflow: str) -> list[str]:
    """Return violations of the strict CI execution contract."""
    errors: list[str] = []
    try:
        document = yaml.safe_load(workflow)
    except yaml.YAMLError as error:
        return [f"CI workflow is not valid YAML: {error}"]

    if not isinstance(document, dict):
        return ["CI workflow must be a YAML mapping"]
    jobs = document.get("jobs")
    if not isinstance(jobs, dict) or not jobs:
        return ["CI workflow must define jobs"]

    bootstrap = "python3 scripts/ci/ci-workflow.py bootstrap"
    bootstrap_step_ids: set[int] = set()
    run_count = 0
    for job_name, job in jobs.items():
        if not isinstance(job, dict):
            continue
        steps = job.get("steps", [])
        if not isinstance(steps, list):
            errors.append(f"job {job_name!r} steps must be a YAML sequence")
            continue
        for index, step in enumerate(steps):
            if not isinstance(step, dict) or "run" not in step:
                continue
            command = step["run"]
            if not isinstance(command, str):
                errors.append(f"job {job_name!r} step {index + 1} run must be a string")
                continue
            run_count += 1
            if not _python_entry_point(command):
                errors.append(
                    "every CI workflow run step must invoke a Python entry point"
                )
            if command == bootstrap:
                # PyYAML preserves alias identity, so repeated uses of the
                # shared &boot step count as one source-level bootstrap.
                bootstrap_step_ids.add(id(step))

    if not run_count:
        errors.append("CI workflow has no step-level run commands")
    if len(bootstrap_step_ids) != 1:
        errors.append(
            "CI workflow must define exactly one shared Python bootstrap step"
        )
    required_commands = {
        "python-quality": (
            "python-quality-setup",
            "python-compile",
            "python-lint",
            "python-tests",
        ),
        "workflows": (
            "check-secret-patterns.py",
            "--defer-failure",
            "--fail-on-findings",
            "check-ci-workflow-contracts.py",
            "actionlint",
            "zizmor-audit",
        ),
    }
    for job_name, required in required_commands.items():
        job = jobs.get(job_name)
        steps = job.get("steps", []) if isinstance(job, dict) else []
        commands = [
            step.get("run", "")
            for step in steps
            if isinstance(step, dict) and isinstance(step.get("run"), str)
        ]
        for token in required:
            if not any(token in command for command in commands):
                errors.append(
                    f"{job_name} is missing required validation command/token: {token}"
                )

    if list(jobs)[-1] != "summary":
        errors.append("summary must be the final workflow job")
    summary = jobs.get("summary")
    if not isinstance(summary, dict):
        errors.append("summary job must be defined")
    else:
        needs = summary.get("needs", [])
        if isinstance(needs, str):
            needs = [needs]
        if not isinstance(needs, list) or "verification-attestation" not in needs:
            errors.append("summary must depend on verification-attestation")
    return errors


def ci_matrix_parallelism_contract_errors(
    workflow: str, expected: int = 4
) -> list[str]:
    """Require every matrix job to declare the configured strategy parallelism."""
    try:
        document = yaml.safe_load(workflow)
    except yaml.YAMLError as error:
        return [f"CI workflow is not valid YAML: {error}"]
    if not isinstance(document, dict) or not isinstance(document.get("jobs"), dict):
        return ["CI workflow must define jobs before checking matrix parallelism"]
    errors: list[str] = []
    for name, job in document["jobs"].items():
        if not isinstance(job, dict):
            continue
        strategy = job.get("strategy")
        if not isinstance(strategy, dict) or "matrix" not in strategy:
            continue
        if strategy.get("max-parallel") != expected:
            errors.append(f"{name} matrix must set strategy.max-parallel: {expected}")
    return errors
