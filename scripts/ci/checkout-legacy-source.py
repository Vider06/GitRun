#!/usr/bin/env python3
"""Fetch the approved historical GitRun source from its exact tag commit."""

import os
import subprocess
import sys
from pathlib import Path

LEGACY_TAG = "v1.8.23"
APPROVED_COMMIT = "".join(("7dd195d9853d3975", "4fd9ec8df67f8cde", "c52ff98d"))


def git_environment():
    environment = os.environ.copy()
    for name in (
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_PREFIX",
        "GIT_SHALLOW_FILE",
        "GIT_QUARANTINE_PATH",
        "GIT_REPLACE_REF_BASE",
    ):
        environment.pop(name, None)
    return environment


def git(*args, cwd=None, capture=False):
    result = subprocess.run(
        ["git", *args],
        cwd=cwd,
        env=git_environment(),
        check=True,
        text=True,
        stdout=subprocess.PIPE if capture else None,
    )
    return result.stdout.strip() if capture else ""


def initialize_repository(destination: Path) -> None:
    """Create the legacy checkout using the source repository's Git object format."""
    # This selects Git's historical SHA-1 object format only; it is not used as a
    # security digest, signature, password hash, or integrity primitive.
    subprocess.run(
        [
            "git",
            "init",
            "--quiet",
            "--object-format=sha1",  # DevSkim: ignore DS126858
            str(destination),
        ],
        env=git_environment(),
        check=True,
    )


def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: checkout-legacy-source.py DESTINATION")
    repository = os.environ.get("GITHUB_REPOSITORY")
    if not repository or "/" not in repository:
        raise RuntimeError("GITHUB_REPOSITORY is missing or invalid")
    destination = Path(sys.argv[1]).absolute()
    if destination.exists():
        raise RuntimeError(
            "Legacy checkout destination already exists: " + str(destination)
        )
    destination.parent.mkdir(parents=True, exist_ok=True)
    initialize_repository(destination)
    git(
        "remote",
        "add",
        "origin",
        f"https://github.com/{repository}.git",
        cwd=destination,
    )
    git(
        "fetch",
        "--quiet",
        "--depth",
        "1",
        "origin",
        f"refs/tags/{LEGACY_TAG}:refs/tags/{LEGACY_TAG}",
        cwd=destination,
    )
    resolved = git(
        "rev-parse",
        f"refs/tags/{LEGACY_TAG}^{{commit}}",
        cwd=destination,
        capture=True,
    )
    if resolved != APPROVED_COMMIT:
        raise RuntimeError(
            f"Legacy tag {LEGACY_TAG} resolved to unexpected commit {resolved}; "
            f"expected {APPROVED_COMMIT}"
        )
    git("checkout", "--quiet", "--detach", APPROVED_COMMIT, cwd=destination)
    head = git("rev-parse", "HEAD", cwd=destination, capture=True)
    if head != APPROVED_COMMIT:
        raise RuntimeError(f"Legacy checkout HEAD mismatch: {head}")


if __name__ == "__main__":
    main()
