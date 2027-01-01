"""Shared structural contracts for GitRun CI workflow execution."""

import re
import shlex

import yaml


def _python_entry_point(command: str) -> bool:
    """Accept only one direct Python CI entry-point invocation."""
    if not command or "\\n" in command or "\\r" in command:
        return False
    if any(token in command for token in (";", "&&", "||", "|", ">", "<", "$(", "`")):
        return False
    try:
        arguments = shlex.split(command, posix=True)
    except ValueError:
        return False
    return (
        len(arguments) >= 2
        and arguments[0] == "python3"
        and re.fullmatch(r"scripts/ci/[A-Za-z0-9_.-]+\\.py", arguments[1]) is not None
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

    run_commands: list[str] = []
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
            run_commands.append(command)
            if not _python_entry_point(command):
                errors.append(
                    f"job {job_name!r} step {index + 1} must invoke exactly one Python CI entry point"
                )

    if not run_commands:
        errors.append("CI workflow has no step-level run commands")
    bootstrap = "python3 scripts/ci/ci-workflow.py bootstrap"
    if run_commands.count(bootstrap) != 1:
        errors.append("CI workflow must invoke the Python bootstrap exactly once")
    if list(jobs)[-1] != "summary":
        errors.append("summary must be the final workflow job")
    return errors
