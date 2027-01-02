#!/usr/bin/env python3
"""Validate repository assets with format-aware native validators."""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CHECKSUM_MANIFESTS = (
    "scripts/ci/tool-checksums.sha256",
    "verification/osv-scanner-linux-amd64.sha256",
)


def tracked_files() -> list[Path]:
    # GitHub Actions and nested tooling may export repository-location
    # overrides for another checkout. This validator must inspect this
    # repository root, not an inherited GIT_DIR or alternate index.
    env = os.environ.copy()
    for name in (
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CEILING_DIRECTORIES",
        "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    ):
        env.pop(name, None)
    result = subprocess.run(
        ["git", "ls-files", "-z"],
        cwd=ROOT,
        env=env,
        stdout=subprocess.PIPE,
        check=True,
    )
    return [ROOT / item.decode("utf-8") for item in result.stdout.split(b"\0") if item]


def require_tool(name: str) -> str:
    executable = shutil.which(name)
    if not executable:
        raise RuntimeError(
            f"required repository asset validator is unavailable: {name}"
        )
    return executable


def validate_with(tool: str, files: list[Path], arguments: list[str]) -> None:
    if not files:
        print(f"No tracked files require {tool}.")
        return
    executable = require_tool(tool)
    failed = False
    for path in files:
        relative = path.relative_to(ROOT)
        result = subprocess.run(
            [executable, *arguments, str(relative)],
            cwd=ROOT,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            check=False,
        )
        if result.stdout:
            print(result.stdout, end="" if result.stdout.endswith("\n") else "\n")
        if result.returncode:
            print(f"::error file={relative},title={tool} validation::validation failed")
            failed = True
    if failed:
        raise SystemExit(1)
    print(f"{tool}: validated {len(files)} tracked file(s).")


def validate_checksums() -> None:
    sha256sum = require_tool("sha256sum")
    for relative in CHECKSUM_MANIFESTS:
        manifest = ROOT / relative
        if not manifest.is_file():
            raise RuntimeError(f"tracked checksum manifest is missing: {relative}")
        valid_lines = []
        checked = 0
        for number, line in enumerate(
            manifest.read_text(encoding="utf-8").splitlines(), 1
        ):
            if not line.strip() or line.lstrip().startswith("#"):
                continue
            match = re.fullmatch(r"([0-9a-fA-F]{64})\s+[* ]?(.+?)\s*", line)
            if not match:
                raise RuntimeError(
                    f"{relative}:{number}: malformed SHA-256 manifest entry"
                )
            filename = match.group(2)
            if (ROOT / filename).is_file():
                valid_lines.append(line)
                checked += 1
            else:
                print(
                    f"CHECKSUM SKIP {relative}:{number}: referenced artifact is not present "
                    f"({filename})"
                )
        if valid_lines:
            with tempfile.NamedTemporaryFile(
                mode="w", encoding="utf-8", suffix=".sha256", delete=False
            ) as temporary:
                temporary.write("\n".join(valid_lines) + "\n")
                temporary_path = Path(temporary.name)
            try:
                result = subprocess.run(
                    [sha256sum, "--check", "--strict", str(temporary_path)],
                    cwd=ROOT,
                    text=True,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.STDOUT,
                    check=False,
                )
                if result.stdout:
                    print(
                        result.stdout, end="" if result.stdout.endswith("\n") else "\n"
                    )
                if result.returncode:
                    raise SystemExit(f"checksum verification failed: {relative}")
            finally:
                temporary_path.unlink(missing_ok=True)
        print(
            f"SHA-256 manifest {relative}: syntax valid; "
            f"verified {checked} present artifact(s)."
        )


def main() -> None:
    files = tracked_files()
    svg = [path for path in files if path.suffix.lower() == ".svg"]
    desktop = [path for path in files if path.suffix.lower() == ".desktop"]
    png = [path for path in files if path.suffix.lower() == ".png"]
    validate_with("xmllint", svg, ["--noout", "--nonet"])
    validate_with("desktop-file-validate", desktop, [])
    validate_with("pngcheck", png, ["-q"])
    validate_checksums()


if __name__ == "__main__":
    main()
