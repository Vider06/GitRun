#!/usr/bin/env python3
"""Verify the installer-pinned runner Dockerfile and assemble its minimal build context."""

from __future__ import annotations

import email.utils
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def run(command: list[str], *, cwd: Path = ROOT) -> None:
    subprocess.run(command, cwd=cwd, check=True)


def fetch_pinned_file(
    url: str,
    destination: Path,
    *,
    attempts: int = 5,
    timeout: int = 30,
    sleep=time.sleep,
    opener=urllib.request.urlopen,
) -> None:
    """Fetch an immutable HTTPS file, retrying transient failures only."""
    if attempts < 1:
        raise ValueError("attempts must be at least one")
    if not url.startswith("https://"):
        raise RuntimeError("Pinned download URL must use HTTPS")

    destination = Path(destination)
    destination.parent.mkdir(parents=True, exist_ok=True)
    temporary = destination.with_name(destination.name + ".download")
    for attempt in range(1, attempts + 1):
        started = time.monotonic()
        try:
            request = urllib.request.Request(
                url, headers={"User-Agent": "GitRun-CI/1.0", "Accept": "text/plain"}
            )
            with opener(request, timeout=timeout) as response:
                final_url = response.geturl()
                if not final_url.startswith("https://"):
                    raise RuntimeError("Pinned download redirected away from HTTPS")
                status = getattr(response, "status", 200)
                headers = response.headers
                body = response.read()
            if status < 200 or status >= 300:
                raise RuntimeError(f"unexpected HTTP status {status}")
            if not body:
                raise RuntimeError("server returned an empty response body")
            temporary.write_bytes(body)
            temporary.replace(destination)
            print(
                f"Pinned Dockerfile download succeeded: HTTP {status}; attempt {attempt}/{attempts}; elapsed={time.monotonic() - started:.2f}s; server={headers.get('Server', 'unknown')}; via={headers.get('Via', 'none')}; request-id={headers.get('X-GitHub-Request-Id', 'unavailable')}"
            )
            return
        except urllib.error.HTTPError as error:
            status = error.code
            retryable = status == 429 or 500 <= status <= 599
            headers = error.headers or {}
            detail = f"HTTP {status}; attempt {attempt}/{attempts}; request-id={headers.get('X-GitHub-Request-Id', 'unavailable')}; server={headers.get('Server', 'unknown')}; via={headers.get('Via', 'none')}"
            if not retryable or attempt == attempts:
                raise RuntimeError(
                    f"Pinned Dockerfile download failed ({detail})"
                ) from error
            delay = min(16, 2 ** (attempt - 1))
            retry_after = headers.get("Retry-After")
            if retry_after:
                try:
                    delay = max(0, min(60, int(retry_after)))
                except ValueError:
                    try:
                        retry_at = email.utils.parsedate_to_datetime(retry_after)
                        if retry_at.tzinfo is None:
                            retry_at = retry_at.replace(tzinfo=timezone.utc)
                        delay = max(
                            0,
                            min(
                                60,
                                int(
                                    (
                                        retry_at - datetime.now(timezone.utc)
                                    ).total_seconds()
                                ),
                            ),
                        )
                    except (TypeError, ValueError, OverflowError):
                        pass
            print(
                f"::warning::Transient pinned Dockerfile failure ({detail}); retrying in {delay}s"
            )
            sleep(delay)
        except (urllib.error.URLError, TimeoutError, OSError) as error:
            if attempt == attempts:
                raise RuntimeError(
                    f"Pinned Dockerfile download failed after {attempts} attempts: {type(error).__name__}: {error}"
                ) from error
            delay = min(16, 2 ** (attempt - 1))
            print(
                f"::warning::Transient pinned Dockerfile network failure; attempt {attempt}/{attempts}; {type(error).__name__}: {error}; retrying in {delay}s"
            )
            sleep(delay)
        finally:
            temporary.unlink(missing_ok=True)


def main() -> int:
    updater = (ROOT / "crates/gitrun-updater/src/lib.rs").read_text(encoding="utf-8")
    ref_match = re.search(
        r'pub const CANONICAL_PREMADE_RUNNER_REF: &str = "([0-9a-f]{40})";',
        updater,
    )
    path_match = re.search(
        r'pub const CANONICAL_PREMADE_RUNNER_PATH: &str = "([^"]+)";',
        updater,
    )
    if not ref_match or not path_match:
        raise RuntimeError(
            "canonical Premade runner ref/path constants are missing or malformed"
        )
    pinned_ref = ref_match.group(1)
    pinned_path = path_match.group(1)

    runner_temp = Path(os.environ["RUNNER_TEMP"])
    premade = runner_temp / "premade-runner.Dockerfile"
    adapted = runner_temp / "premade-runner-adapted.Dockerfile"
    url = f"https://raw.githubusercontent.com/Vider06/GitRun/{pinned_ref}/{pinned_path}"
    fetch_pinned_file(url, premade)

    source = premade.read_text(encoding="utf-8")
    for marker in (
        "COPY Cargo.toml Cargo.lock ./",
        "COPY crates ./crates",
        'ENTRYPOINT ["/entrypoint.sh"]',
    ):
        if marker not in source:
            raise RuntimeError(
                f"installer-pinned Dockerfile is missing required marker: {marker}"
            )

    old_copy = "COPY Cargo.toml Cargo.lock ./\nCOPY crates ./crates"
    new_copy = (
        "COPY Cargo.toml Cargo.lock ./\n"
        "COPY crates/gitrun-core ./crates/gitrun-core\n"
        "COPY crates/gitrun-exe ./crates/gitrun-exe\n"
        "COPY crates/gitrun-gsr ./crates/gitrun-gsr\n"
        "COPY crates/gitrun-platform ./crates/gitrun-platform"
    )
    if old_copy not in source:
        raise RuntimeError(
            "installer Dockerfile workspace COPY block changed unexpectedly"
        )
    adapted_source = source.replace(old_copy, new_copy, 1)
    if "COPY crates ./crates" in adapted_source:
        raise RuntimeError("adapted Dockerfile still copies the full crates workspace")
    for marker in (
        "COPY crates/gitrun-core ./crates/gitrun-core",
        "COPY crates/gitrun-exe ./crates/gitrun-exe",
        "COPY crates/gitrun-gsr ./crates/gitrun-gsr",
        "COPY crates/gitrun-platform ./crates/gitrun-platform",
    ):
        if marker not in adapted_source:
            raise RuntimeError(
                f"adapted Dockerfile is missing required marker: {marker}"
            )
    adapted.write_text(adapted_source, encoding="utf-8")

    print(f"Linting immutable installer-pinned Dockerfile: {pinned_path}@{pinned_ref}")
    run(["hadolint", "--no-color", "--failure-threshold", "error", str(premade)])
    print("Linting setup-adapted installer Dockerfile")
    run(["hadolint", "--no-color", "--failure-threshold", "error", str(adapted)])

    context = runner_temp / "premade-runner-context"
    shutil.rmtree(context, ignore_errors=True)
    (context / "docker/runner").mkdir(parents=True)

    resources = (ROOT / "crates/gitrun-setup/src/resources.rs").read_text(
        encoding="utf-8"
    )
    targets: list[str] = []
    inside_inventory = False
    for line in resources.splitlines():
        if "RUNNER_BUILD_FILES:" in line:
            inside_inventory = True
            continue
        if inside_inventory and line.startswith("];"):
            break
        if inside_inventory:
            match = re.search(r'"([^"]+)"', line)
            if match:
                item = match.group(1)
                if item in ("Cargo.toml", "Cargo.lock") or item.startswith("crates/"):
                    targets.append(item)
    if not inside_inventory:
        raise RuntimeError(
            "RUNNER_BUILD_FILES inventory is missing from setup resources"
        )
    if not targets:
        raise RuntimeError(
            "RUNNER_BUILD_FILES inventory produced no build-context files"
        )

    for target in targets:
        destination = context / target
        if target == "Cargo.toml":
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_text(
                '[workspace]\nresolver = "2"\n'
                'members = ["crates/gitrun-core", "crates/gitrun-exe", '
                '"crates/gitrun-gsr", "crates/gitrun-platform"]\n',
                encoding="utf-8",
            )
        elif target == "Cargo.lock":
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(
                ROOT / "crates/gitrun-setup/src/runner-bootstrap.lock",
                destination,
            )
        else:
            source_path = ROOT / target
            if not source_path.is_file():
                raise RuntimeError(
                    f"runner build inventory references missing file: {target}"
                )
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(source_path, destination)

    shutil.copy2(
        ROOT / "docker/runner/entrypoint.sh", context / "docker/runner/entrypoint.sh"
    )
    shutil.copy2(adapted, context / "Dockerfile")

    required = (
        "Cargo.toml",
        "Cargo.lock",
        "crates/gitrun-core/Cargo.toml",
        "crates/gitrun-exe/src/lib.rs",
        "crates/gitrun-gsr/src/bin/gitrun-gsr-agent.rs",
        "crates/gitrun-gsr/src/bin/gitrun-api.rs",
        "crates/gitrun-platform/Cargo.toml",
        "crates/gitrun-platform/src/lib.rs",
        "docker/runner/entrypoint.sh",
    )
    missing = [
        item
        for item in required
        if not (context / item).is_file() or (context / item).stat().st_size == 0
    ]
    if missing:
        raise RuntimeError(
            "installer runner build context is missing: " + ", ".join(missing)
        )

    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with Path(summary).open("a", encoding="utf-8") as stream:
            stream.write(
                "### Installer Dockerfile source\n\n"
                "- Fetched the exact immutable Premade Dockerfile pinned by gitrun-updater.\n"
                "- Applied the same workspace-copy adaptation as gitrun-setup.\n"
                "- Prepared the minimal four-crate workspace and pinned bootstrap lockfile for the actual image build below.\n\n"
            )
    print(f"Prepared installer-pinned runner build context at {context}")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        print(f"::error::{error}", file=sys.stderr)
        raise SystemExit(1)
