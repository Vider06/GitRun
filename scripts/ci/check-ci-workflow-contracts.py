#!/usr/bin/env python3
"""Check GitRun CI orchestration and mandatory preflight dependency contracts."""

import re
from pathlib import Path

from workflow_contracts import ci_execution_contract_errors

workflow = Path(".github/workflows/ci.yml").read_text(encoding="utf-8")
lines = workflow.splitlines()
jobs_marker = next((i for i, line in enumerate(lines) if line == "jobs:"), None)
if jobs_marker is None:
    raise SystemExit("CI workflow has no jobs mapping")

job_starts = [
    (i, match.group(1))
    for i, line in enumerate(lines[jobs_marker + 1 :], jobs_marker + 1)
    if (match := re.fullmatch(r"  ([A-Za-z0-9_-]+):", line))
]
jobs = {}
for index, (start, name) in enumerate(job_starts):
    end = job_starts[index + 1][0] if index + 1 < len(job_starts) else len(lines)
    jobs[name] = "\n".join(lines[start:end])


def needs_for(block):
    match = re.search(r"(?m)^    needs:(.*)$", block)
    if not match:
        return set()
    value = match.group(1).strip()
    if value.startswith("["):
        return set(re.findall(r"[A-Za-z0-9_-]+", value))
    if value:
        return {value}
    result = set()
    for line in block[match.end() :].splitlines():
        if not line.startswith("      - "):
            if line.strip() and not line.startswith("      "):
                break
            continue
        result.add(line.removeprefix("      - ").strip())
    return result


errors = []
preflight = {"python-quality", "workflows"}
exempt = {
    "variables-verification",
    "environment",
    "detect",
    "cargo-lock",
    "python-quality",
    "workflows",
    "cache-gc",
    "verification-attestation",
    "summary",
}
for job in sorted(preflight):
    if job not in jobs:
        errors.append(f"missing mandatory preflight job: {job}")
    elif "cargo-lock" not in needs_for(jobs[job]):
        errors.append(f"{job} must wait for cargo-lock (detect + bootstrap)")

for name, block in jobs.items():
    if name in exempt:
        continue
    missing = preflight - needs_for(block)
    if missing:
        errors.append(
            f"{name} can start without mandatory preflight: {', '.join(sorted(missing))}"
        )

if not job_starts or job_starts[-1][1] != "summary":
    errors.append("summary must be the final workflow job")
elif "verification-attestation" not in needs_for(jobs["summary"]):
    errors.append("summary must wait for verification-attestation")

python_job = jobs.get("python-quality", "")
for command in (
    "python-quality-setup",
    "python-compile",
    "python-lint",
    "python-tests",
):
    if f"ci-workflow.py {command}" not in python_job:
        errors.append(f"Python quality job is missing step command: {command}")

workflow_job = jobs.get("workflows", "")
for command in ("actionlint", "zizmor-audit"):
    if f"ci-workflow.py {command}" not in workflow_job:
        errors.append(f"workflow preflight is missing validator: {command}")

for name, block in jobs.items():
    if re.search(r"(?m)^    strategy:\s*$", block) and re.search(
        r"(?m)^      matrix:\s*$", block
    ):
        if not re.search(r"(?m)^      max-parallel: 4\s*$", block):
            errors.append(f"{name} matrix must set max-parallel: 4")

errors.extend(ci_execution_contract_errors(workflow))

if errors:
    for error in errors:
        print("FAIL: " + error)
    raise SystemExit("CI workflow contract checks failed")

print(f"PASS: parsed {len(jobs)} CI jobs")
print("PASS: Python and workflow preflight wait for detect/bootstrap via cargo-lock")
print(
    f"PASS: all {len(jobs) - len(exempt)} downstream jobs require both preflight checks"
)
print("PASS: verification summary is the final job")
print("PASS: Python quality is split into setup, compile, lint and unit-test steps")
print("PASS: actionlint and zizmor are required workflow checks")
print("PASS: all workflow execution is delegated to Python entry points")
