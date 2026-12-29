"""Shared structural contracts for GitRun CI workflow execution."""

import re


def ci_execution_contract_errors(workflow: str) -> list[str]:
    """Return violations of the strict CI execution contract.

    Only step-level run keys (exactly eight leading spaces) are inspected;
    workflow/job defaults are deliberately outside this scope.
    """
    lines = workflow.splitlines()
    run_lines = [
        line.strip()
        for line in lines
        if re.match(r"^        run:", line)
    ]
    errors = []

    if not run_lines:
        errors.append("CI workflow has no step-level run commands")
    if any(line in ("run: |", "run: >") for line in run_lines):
        errors.append("CI workflow run blocks must not contain inline shell logic")
    if any(not line.startswith("run: python3 ") for line in run_lines):
        errors.append("every CI workflow run step must invoke a Python entry point")

    bootstrap = "run: python3 scripts/ci/ci-workflow.py bootstrap"
    if run_lines.count(bootstrap) != 1:
        errors.append("CI workflow must invoke the Python bootstrap exactly once")

    job_names = [
        match.group(1)
        for line in lines
        if (match := re.fullmatch(r"  ([A-Za-z0-9_-]+):", line))
    ]
    if not job_names or job_names[-1] != "summary":
        errors.append("summary must be the final workflow job")

    return errors
