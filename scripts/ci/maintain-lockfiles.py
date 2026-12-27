#!/usr/bin/env python3
"""Discover, repair, and validate every supported tracked lockfile in GitRun."""

from __future__ import annotations

import argparse
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BOOTSTRAP_LOCK = Path("crates/gitrun-setup/src/runner-bootstrap.lock")
BOOTSTRAP_MEMBERS = (
    "gitrun-core",
    "gitrun-exe",
    "gitrun-gsr",
    "gitrun-platform",
)


def run(command: list[str], cwd: Path = ROOT) -> None:
    print("+", " ".join(command), flush=True)
    subprocess.run(command, cwd=cwd, check=True)


def tracked_files() -> list[Path]:
    result = subprocess.run(
        ["git", "ls-files", "-z"], cwd=ROOT, check=True, capture_output=True
    )
    return [Path(item.decode()) for item in result.stdout.split(b"\0") if item]


def discover(files: list[Path]) -> dict[str, list[Path]]:
    supported = {
        "cargo": [],
        "npm": [],
        "unsupported": [],
    }
    names = {
        "Cargo.lock": "cargo",
        "package-lock.json": "npm",
        "pnpm-lock.yaml": "unsupported",
        "yarn.lock": "unsupported",
        "bun.lock": "unsupported",
        "bun.lockb": "unsupported",
        "uv.lock": "unsupported",
        "poetry.lock": "unsupported",
        "Pipfile.lock": "unsupported",
    }
    for path in files:
        if path == BOOTSTRAP_LOCK:
            supported["cargo"].append(path)
            continue
        kind = names.get(path.name)
        if kind:
            supported[kind].append(path)
    return supported


def update_bootstrap_lock(lock_path: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="gitrun-bootstrap-lock-") as temp:
        workspace = Path(temp)
        (workspace / "crates").mkdir()
        manifest = workspace / "Cargo.toml"
        manifest.write_text(
            '[workspace]\nresolver = "2"\nmembers = [\n'
            + "".join(f'    "crates/{name}",\n' for name in BOOTSTRAP_MEMBERS)
            + "]\n",
            encoding="utf-8",
        )
        for name in BOOTSTRAP_MEMBERS:
            source = ROOT / "crates" / name
            if not source.is_dir():
                raise RuntimeError(f"bootstrap workspace member is missing: {source}")
            shutil.copytree(source, workspace / "crates" / name)
        shutil.copy2(ROOT / lock_path, workspace / "Cargo.lock")
        run(
            [
                "cargo",
                "update",
                "--workspace",
                "--verbose",
                "--manifest-path",
                str(manifest),
            ],
            cwd=workspace,
        )
        shutil.copy2(workspace / "Cargo.lock", ROOT / lock_path)


def maintain_cargo_lock(path: Path) -> None:
    if path == BOOTSTRAP_LOCK:
        update_bootstrap_lock(path)
        return
    manifest = path.parent / "Cargo.toml"
    if not (ROOT / manifest).is_file():
        raise RuntimeError(f"no Cargo.toml beside {path}")
    run(
        [
            "cargo",
            "update",
            "--workspace",
            "--verbose",
            "--manifest-path",
            str(manifest),
        ]
    )


def maintain_npm_lock(path: Path) -> None:
    manifest = path.parent / "package.json"
    lockfile = ROOT / path
    manifest_file = ROOT / manifest
    if not manifest_file.is_file():
        raise RuntimeError(f"no package.json beside {path}")
    run(
        [
            "npm",
            "install",
            "--package-lock-only",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
        ],
        cwd=ROOT / path.parent,
    )
    package = json.loads(manifest_file.read_text(encoding="utf-8"))
    lock = json.loads(lockfile.read_text(encoding="utf-8"))
    root_package = lock.get("packages", {}).get("", {})
    expected = (package.get("name"), package.get("version"))
    actual = (lock.get("name"), lock.get("version"))
    locked_root = (root_package.get("name"), root_package.get("version"))
    if actual != expected or locked_root != expected:
        raise RuntimeError(
            f"{path} root metadata {actual!r}/{locked_root!r} "
            f"does not match package.json {expected!r}"
        )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=("check", "repair"), default="repair")
    args = parser.parse_args()

    try:
        files = tracked_files()
        groups = discover(files)
        discovered = groups["cargo"] + groups["npm"] + groups["unsupported"]
        print("Lockfile discovery:")
        for path in discovered:
            if path in groups["unsupported"]:
                label = "UNSUPPORTED"
            elif path in groups["npm"]:
                label = "npm"
            else:
                label = "Cargo"
            print(f"  {label:11} {path}")
        print(
            f"Discovered {len(discovered)} tracked lockfiles "
            f"({len(groups['cargo'])} Cargo, {len(groups['npm'])} npm, "
            f"{len(groups['unsupported'])} unsupported)."
        )

        if groups["unsupported"]:
            paths = ", ".join(str(path) for path in groups["unsupported"])
            raise RuntimeError(
                "lockfiles were discovered but have no safe maintenance adapter: "
                + paths
            )
        if not discovered:
            raise RuntimeError("no supported tracked lockfiles were discovered")

        originals = {path: (ROOT / path).read_bytes() for path in discovered}
        errors: list[str] = []
        for path in groups["cargo"]:
            try:
                maintain_cargo_lock(path)
            except (OSError, subprocess.CalledProcessError, RuntimeError) as error:
                errors.append(f"{path}: {error}")
        for path in groups["npm"]:
            try:
                maintain_npm_lock(path)
            except (OSError, subprocess.CalledProcessError, RuntimeError) as error:
                errors.append(f"{path}: {error}")

        changed = [
            path
            for path, content in originals.items()
            if (ROOT / path).read_bytes() != content
        ]
        if errors:
            for path, content in originals.items():
                (ROOT / path).write_bytes(content)
            raise RuntimeError(
                "one or more lockfiles could not be maintained:\n  "
                + "\n  ".join(errors)
            )

        if args.mode == "check":
            for path, content in originals.items():
                (ROOT / path).write_bytes(content)
            if changed:
                print("Lockfile drift detected:")
                for path in changed:
                    print(f"  OUTDATED {path}")
                return 1
            print("All tracked lockfiles are consistent.")
            return 0

        print("Lockfile maintenance result:")
        for path in changed:
            print(f"  REPAIRED {path}")
        if not changed:
            print("  No changes required.")
        output = __import__("os").environ.get("GITHUB_OUTPUT")
        if output:
            with open(output, "a", encoding="utf-8") as stream:
                stream.write(f"changed={'true' if changed else 'false'}\n")
                stream.write("files<<GITRUN_LOCKFILES\n")
                stream.write("".join(f"{path}\n" for path in changed))
                stream.write("GITRUN_LOCKFILES\n")
        return 0
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        print(f"lockfile-maintenance: ERROR: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
