#!/usr/bin/env python3
"""Discover the workflow graph and retrieve this run's real job results."""

from __future__ import annotations
import json
import os
import re
import sys
import time
import urllib.error
import urllib.request
from datetime import datetime
from pathlib import Path

STARTED = time.monotonic()
REPO = os.environ["GITHUB_REPOSITORY"]
RUN_ID = os.environ["GITHUB_RUN_ID"]
TOKEN = os.environ["GH_TOKEN"]
API = os.environ.get("GITHUB_API_URL", "https://api.github.com").rstrip("/")
HEADERS = {
    "Authorization": "Bearer " + TOKEN,
    "Accept": "application/vnd.github+json",
    "X-GitHub-Api-Version": "2022-11-28",
    "User-Agent": "GitRun-CI-summary",
}
MARKER = "<!-- gitrun-ci-summary -->"


def api(url):
    request = urllib.request.Request(url, headers=HEADERS)
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


def workflow_jobs():
    lines = Path(".github/workflows/ci.yml").read_text(encoding="utf-8").splitlines()
    start = lines.index("jobs:") + 1
    jobs, current, reading = {}, None, False
    for line in lines[start:]:
        match = re.match(r"^  ([A-Za-z0-9_-]+):\s*$", line)
        if match:
            current = match.group(1)
            jobs[current] = {"name": current, "needs": []}
            reading = False
            continue
        if current is None:
            continue
        if line and not line.startswith(" "):
            break
        match = re.match(r"^    name:\s*(.*?)\s*$", line)
        if match:
            value = match.group(1).strip().strip('"').strip("'")
            jobs[current]["name"] = re.sub(r"^&[A-Za-z0-9_-]+\s+", "", value)
        match = re.match(r"^    needs:\s*(.*?)\s*$", line)
        if match:
            value = match.group(1).strip()
            reading = not value
            if value.startswith("[") and value.endswith("]"):
                jobs[current]["needs"] = [
                    v.strip().strip("'").strip('"')
                    for v in value[1:-1].split(",")
                    if v.strip()
                ]
            elif value:
                jobs[current]["needs"] = [value.lstrip("*")]
            continue
        if reading:
            match = re.match(r"^      -\s+([A-Za-z0-9_-]+)\s*$", line)
            if match:
                jobs[current]["needs"].append(match.group(1))
            elif line.strip():
                reading = False
    if not jobs:
        raise RuntimeError("No jobs discovered in ci.yml")
    return jobs


def all_run_jobs():
    result, page = [], 1
    while True:
        payload = api(
            f"{API}/repos/{REPO}/actions/runs/{RUN_ID}/jobs?per_page=100&page={page}"
        )
        batch = payload.get("jobs", [])
        result.extend(batch)
        if len(batch) < 100:
            return result
        page += 1


def map_job(name, definitions):
    matches = []
    for job_id, definition in definitions.items():
        configured = (
            re.sub(r"\$\{\{.*?\}\}", "", definition["name"]).strip().rstrip(" -·:")
        )
        for candidate in (configured, job_id):
            if candidate and (
                name == candidate
                or name.startswith(candidate + " ")
                or name.startswith(candidate + " (")
                or name.startswith(candidate + " /")
            ):
                matches.append((len(candidate), job_id))
    return (
        max(matches)[1]
        if matches
        else "unmapped-" + re.sub(r"[^A-Za-z0-9_-]+", "-", name)[:60]
    )


def elapsed(job):
    if not job.get("started_at") or not job.get("completed_at"):
        return None
    try:
        delta = datetime.fromisoformat(
            job["completed_at"].replace("Z", "+00:00")
        ) - datetime.fromisoformat(job["started_at"].replace("Z", "+00:00"))
        return max(0, int(delta.total_seconds()))
    except ValueError:
        return None


def fmt(seconds):
    if seconds is None:
        return "—"
    return f"{seconds // 60}m {seconds % 60:02d}s" if seconds >= 60 else f"{seconds}s"


def collect(definitions, executions):
    grouped = {}
    for execution in executions:
        job_id = map_job(execution.get("name", ""), definitions)
        grouped.setdefault(job_id, []).append(execution)
    states = {}
    for job_id, definition in definitions.items():
        items = grouped.pop(job_id, [])
        conclusions = [
            item.get("conclusion") or item.get("status") or "unknown" for item in items
        ]
        if not items:
            state = "skipped"
        elif any(
            value in ("failure", "timed_out", "action_required")
            for value in conclusions
        ):
            state = "failure"
        elif any(value == "cancelled" for value in conclusions):
            state = "cancelled"
        elif all(value == "success" for value in conclusions):
            state = "success"
        elif any(
            value in ("queued", "in_progress", "waiting", "pending")
            for value in conclusions
        ):
            state = "in_progress"
        elif all(value == "skipped" for value in conclusions):
            state = "skipped"
        else:
            state = "unknown"
        durations = [elapsed(item) for item in items]
        duration = (
            sum(value for value in durations if value is not None)
            if any(value is not None for value in durations)
            else None
        )
        runners = sorted({item.get("runner_name") or "unassigned" for item in items})
        failures = []
        for item in items:
            for step in item.get("steps", []):
                if step.get("conclusion") in (
                    "failure",
                    "timed_out",
                    "action_required",
                ):
                    failures.append(f"{item.get('name')}: {step.get('name')}")
        states[job_id] = {
            "name": definition["name"],
            "state": state,
            "duration": duration,
            "runner": ", ".join(runners) or "—",
            "instances": len(items),
            "details": "; ".join(failures),
        }
    for job_id, items in grouped.items():
        states[job_id] = {
            "name": items[0].get("name", job_id),
            "state": "unknown",
            "duration": sum(elapsed(item) or 0 for item in items),
            "runner": ", ".join(
                sorted({item.get("runner_name") or "unassigned" for item in items})
            ),
            "instances": len(items),
            "details": "Actions job did not match a workflow job ID.",
        }
    return states


def graph(definitions, states, verdict):
    lines = ["flowchart TD"]
    for job_id, item in states.items():
        node = re.sub(r"[^A-Za-z0-9_]", "_", job_id)
        label = (
            item["name"]
            + "<br/>"
            + item["state"].upper()
            + " · "
            + fmt(item["duration"])
        ).replace('"', "'")
        lines.append(f'  {node}["{label}"]:::{item["state"]}')
    lines.append(
        f'  verdict{{"Verification {verdict.upper()}"}}:::{"failure" if verdict == "failure" else "cancelled" if verdict == "cancelled" else "success"}'
    )
    for job_id in states:
        node = re.sub(r"[^A-Za-z0-9_]", "_", job_id)
        for dependency in definitions.get(job_id, {}).get("needs", []):
            if dependency in states:
                parent = re.sub(r"[^A-Za-z0-9_]", "_", dependency)
                lines.append(f"  {parent} --> {node}")
        lines.append(f"  {node} --> verdict")
    lines += [
        "  classDef success fill:#dafbe1,stroke:#1a7f37,color:#0a3622",
        "  classDef failure fill:#ffebe9,stroke:#cf222e,color:#82071e",
        "  classDef cancelled fill:#eaeef2,stroke:#57606a,color:#24292f",
        "  classDef skipped fill:#f6f8fa,stroke:#8c959f,color:#57606a",
        "  classDef in_progress fill:#fff8c5,stroke:#bf8700,color:#633c01",
        "  classDef unknown fill:#fff8c5,stroke:#bf8700,color:#633c01",
    ]
    return "\n".join(lines)


def report(definitions, states, executions):
    counts = {
        key: sum(
            item["state"] == key
            for job_id, item in states.items()
            if job_id != "summary"
        )
        for key in (
            "success",
            "failure",
            "cancelled",
            "skipped",
            "in_progress",
            "unknown",
        )
    }
    verdict = (
        "failure"
        if counts["failure"] or counts["unknown"] or counts["in_progress"]
        else "cancelled"
        if counts["cancelled"]
        else "success"
    )
    heading = {
        "success": "All completed applicable jobs passed",
        "failure": "Verification failed or returned incomplete results",
        "cancelled": "Run cancelled",
    }[verdict]
    lines = [
        f"## {heading} — GitRun CI",
        "",
        f"Commit: {os.environ.get('GITHUB_SHA', '')[:12]} · ref: {os.environ.get('GITHUB_REF_NAME', '')} · event: {os.environ.get('GITHUB_EVENT_NAME', '')}",
        f"Run: {os.environ.get('GITHUB_SERVER_URL', 'https://github.com')}/{REPO}/actions/runs/{RUN_ID}",
        "",
        "### Dynamic workflow discovery",
        "",
        f"Discovered **{len(definitions)} jobs** from ci.yml and retrieved **{len(executions)} executions** from the Actions API.",
        "",
        " · ".join(
            f"**{value}** {key.replace('_', ' ')}" for key, value in counts.items()
        ),
        "",
        "### Pipeline graph",
        "",
        chr(96) * 3 + "mermaid",
        graph(definitions, states, verdict),
        chr(96) * 3,
        "",
        "### Job results",
        "",
        "| Status | Job | Instances | Duration | Runner | Depends on | Details |",
        "|---|---|---:|---:|---|---|---|",
    ]
    for job_id, item in states.items():
        deps = ", ".join(definitions.get(job_id, {}).get("needs", [])) or "—"
        details = (item["details"] or "—").replace("|", "\\|").replace("\n", " ")
        lines.append(
            f"| {item['state'].upper()} | {job_id} — {item['name']} | {item['instances']} | {fmt(item['duration'])} | {item['runner']} | {deps} | {details} |"
        )
    if verdict == "failure":
        lines += ["", "### Failed or unresolved jobs", ""]
        for job_id, item in states.items():
            if item["state"] in ("failure", "unknown", "in_progress"):
                lines.append(f"- **{job_id}**: {item['details'] or item['state']}")
    return "\n".join(lines) + "\n", verdict, counts


def update_comment(body):
    pr = os.environ.get("PR_NUMBER")
    if not pr:
        return
    base = f"{API}/repos/{REPO}"
    comment_id = None
    for page in range(1, 6):
        comments = api(f"{base}/issues/{pr}/comments?per_page=100&page={page}")
        found = next(
            (item for item in comments if MARKER in item.get("body", "")), None
        )
        if found:
            comment_id = found["id"]
            break
        if len(comments) < 100:
            break
    url = (
        f"{base}/issues/comments/{comment_id}"
        if comment_id
        else f"{base}/issues/{pr}/comments"
    )
    payload = json.dumps({"body": MARKER + "\n" + body[:60000]}).encode()
    request = urllib.request.Request(
        url,
        data=payload,
        headers={**HEADERS, "Content-Type": "application/json"},
        method="PATCH" if comment_id else "POST",
    )
    with urllib.request.urlopen(request, timeout=30) as response:
        response.read()


def main():
    definitions = workflow_jobs()
    executions = all_run_jobs()
    states = collect(definitions, executions)
    body, verdict, counts = report(definitions, states, executions)
    path = Path(os.environ.get("RUNNER_TEMP", "/tmp")) / "gitrun-ci-report.md"
    path.write_text(body, encoding="utf-8")
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as stream:
            stream.write(body)
    print(body, end="")
    try:
        update_comment(body)
    except (OSError, KeyError, urllib.error.URLError, json.JSONDecodeError) as error:
        print(f"Warning: PR summary comment update failed: {error}", file=sys.stderr)
    print(f"Verdict: {verdict}; counts={counts}")
    return 1 if verdict == "failure" else 0


if __name__ == "__main__":
    status = 0
    try:
        status = main()
    except Exception as error:
        print(f"Dynamic verification summary failed: {error}", file=sys.stderr)
        status = 1
    steps = Path(
        os.environ.get(
            "CI_STEPS", Path(os.environ.get("RUNNER_TEMP", "/tmp")) / "ci-steps.tsv"
        )
    )
    steps.parent.mkdir(parents=True, exist_ok=True)
    with steps.open("a", encoding="utf-8") as stream:
        stream.write(
            "Dynamic workflow verification summary\t"
            + ("ok" if status == 0 else "fail")
            + "\t"
            + str(int(time.monotonic() - STARTED))
            + "\n"
        )
    raise SystemExit(status)
