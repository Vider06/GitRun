#!/usr/bin/env python3
"""Format all explicitly supported tracked GitRun source and configuration files."""

from __future__ import annotations
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TOOL_DIR = (
    Path(os.environ.get("RUNNER_TEMP", tempfile.gettempdir())) / "gitrun-format-tools"
)
SHFMT_SHA256 = "".join(
    (
        "76e77641faa02581",
        "4b77f153b29796b8",
        "e6fa2fca03e0c76a",
        "691608b86c7ea7bf",
    )
)
DOCKERFMT_SHA256 = "".join(
    (
        "c77c7fe6c068de8d",
        "2132cbc00b3d17e5",
        "3e8bcd0ae2bb14f0",
        "dadf42c8f6206247",
    )
)


def execute(args: list[str], env: dict[str, str] | None = None) -> str:
    print("+ " + " ".join(str(arg) for arg in args), flush=True)
    result = subprocess.run(
        [str(arg) for arg in args],
        cwd=ROOT,
        env=env,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        check=False,
    )
    if result.stdout:
        print(result.stdout, end="" if result.stdout.endswith("\n") else "\n")
    if result.returncode:
        raise RuntimeError(f"command failed ({result.returncode}): {args[0]}")
    return result.stdout


def tracked_files() -> list[Path]:
    result = subprocess.run(
        ["git", "ls-files", "-z"], cwd=ROOT, stdout=subprocess.PIPE, check=True
    )
    return [ROOT / os.fsdecode(item) for item in result.stdout.split(b"\0") if item]


def download(url: str, destination: Path, expected_sha256: str) -> None:
    destination.parent.mkdir(parents=True, exist_ok=True)
    request = urllib.request.Request(
        url, headers={"User-Agent": "GitRun-Repository-Formatter"}
    )
    with urllib.request.urlopen(request, timeout=120) as response:
        payload = response.read()
    actual = hashlib.sha256(payload).hexdigest()
    if expected_sha256 and actual != expected_sha256:
        raise RuntimeError(
            f"download checksum mismatch for {url}: expected {expected_sha256}, got {actual}"
        )
    destination.write_bytes(payload)


def ensure_shfmt() -> Path:
    binary = TOOL_DIR / "shfmt"
    if not binary.is_file():
        archive = TOOL_DIR / "shfmt.download"
        download(
            "https://github.com/mvdan/sh/releases/download/v3.14.1/shfmt_v3.14.1_linux_amd64",
            archive,
            SHFMT_SHA256,
        )
        archive.replace(binary)
        binary.chmod(0o755)
    version = execute([binary, "--version"]).strip()
    if version.lstrip("v") != "3.14.1":
        raise RuntimeError(f"expected shfmt 3.14.1, got {version}")
    return binary


def ensure_dockerfmt() -> Path:
    binary = TOOL_DIR / "dockerfmt"
    if not binary.is_file():
        archive = TOOL_DIR / "dockerfmt.tar.gz"
        download(
            "https://github.com/reteps/dockerfmt/releases/download/v0.6.0/dockerfmt-v0.6.0-linux-amd64.tar.gz",
            archive,
            DOCKERFMT_SHA256,
        )
        with tarfile.open(archive, "r:gz") as bundle:
            member = next(
                (
                    item
                    for item in bundle.getmembers()
                    if item.isfile() and Path(item.name).name == "dockerfmt"
                ),
                None,
            )
            if member is None:
                raise RuntimeError("dockerfmt archive has no executable")
            source = bundle.extractfile(member)
            if source is None:
                raise RuntimeError("cannot read dockerfmt executable")
            binary.write_bytes(source.read())
        binary.chmod(0o755)
    version = execute([binary, "version"])
    if "0.6.0" not in version:
        raise RuntimeError(f"expected dockerfmt 0.6.0, got {version.strip()}")
    return binary


def ensure_taplo() -> Path:
    binary = TOOL_DIR / "taplo"
    if not binary.is_file():
        import gzip

        compressed = TOOL_DIR / "taplo.gz"
        download(
            "https://github.com/tamasfe/taplo/releases/download/0.10.0/taplo-linux-x86_64.gz",
            compressed,
            "",
        )
        binary.write_bytes(gzip.decompress(compressed.read_bytes()))
        binary.chmod(0o755)
    version = execute([binary, "--version"])
    if "0.10.0" not in version:
        raise RuntimeError(f"expected Taplo 0.10.0, got {version.strip()}")
    return binary


def run_prettier(files: list[Path]) -> None:
    if files:
        execute(
            [
                "npm",
                "exec",
                "--yes",
                "--package=prettier@3.6.2",
                "--",
                "prettier",
                "--write",
                "--ignore-unknown",
                *[path.relative_to(ROOT) for path in files],
            ]
        )


def run_ruff(files: list[Path]) -> None:
    if not files:
        return
    environment = (
        Path(os.environ.get("RUNNER_TEMP", tempfile.gettempdir()))
        / "gitrun-format-venv"
    )
    python, ruff = environment / "bin" / "python", environment / "bin" / "ruff"
    if not ruff.is_file():
        execute([sys.executable, "-m", "venv", environment])
        execute(
            [
                python,
                "-m",
                "pip",
                "install",
                "--disable-pip-version-check",
                "ruff==0.17.3",
            ]
        )
    execute([ruff, "format", *[path.relative_to(ROOT) for path in files]])


def run_powershell(files: list[Path]) -> None:
    if not files:
        return
    pwsh = shutil.which("pwsh")
    if not pwsh:
        raise RuntimeError(
            "PowerShell runtime is required to format tracked PowerShell files"
        )
    script = (
        Path(os.environ.get("RUNNER_TEMP", tempfile.gettempdir()))
        / "gitrun-format-powershell.ps1"
    )
    script.write_text(
        "$ErrorActionPreference = 'Stop'\n"
        "Install-Module -Name PSScriptAnalyzer -RequiredVersion 1.24.0 -Scope CurrentUser -Force -AllowClobber\n"
        "$files = @(ConvertFrom-Json -InputObject $env:GITRUN_POWERSHELL_FILES)\n"
        "foreach ($file in $files) {\n"
        "  $source = Get-Content -LiteralPath $file -Raw\n"
        "  $formatted = Invoke-Formatter -ScriptDefinition $source\n"
        "  if ($null -ne $formatted -and $formatted -cne $source) {\n"
        "    Set-Content -LiteralPath $file -Value $formatted -NoNewline -Encoding utf8NoBOM\n"
        "  }\n}\n",
        encoding="utf-8",
    )
    env = os.environ.copy()
    env["GITRUN_POWERSHELL_FILES"] = json.dumps(
        [str(path.relative_to(ROOT)) for path in files]
    )
    execute([pwsh, "-NoLogo", "-NoProfile", "-NonInteractive", "-File", script], env)


def shell_language(path: Path) -> str | None:
    try:
        with path.open("r", encoding="utf-8", errors="replace") as source:
            first_line = source.readline().strip().lower()
    except OSError:
        return None
    if "bash" in first_line or path.suffix.lower() == ".bash":
        return "bash"
    if "zsh" in first_line:
        return "zsh"
    if "openrc-run" in first_line:
        return "posix"
    if "sh" in first_line or path.suffix.lower() == ".sh":
        return "posix"
    return None


def format_shell(files: list[Path]) -> None:
    selected = [
        path
        for path in files
        if path.suffix.lower() in {".sh", ".bash"}
        or (
            not path.name.startswith(".")
            and "." not in path.name
            and shell_language(path)
        )
    ]
    if not selected:
        return
    shfmt, grouped = ensure_shfmt(), {}
    for path in selected:
        grouped.setdefault(shell_language(path) or "posix", []).append(path)
    for language, paths in grouped.items():
        execute(
            [
                shfmt,
                "-w",
                "-i",
                "2",
                "-ln",
                language,
                *[path.relative_to(ROOT) for path in paths],
            ]
        )


def format_dockerfiles(files: list[Path]) -> None:
    selected = [
        path
        for path in files
        if path.name == "Dockerfile" or path.name.endswith(".Dockerfile")
    ]
    if selected:
        execute(
            [ensure_dockerfmt(), "-w", *[path.relative_to(ROOT) for path in selected]]
        )


def format_dprint(files: list[Path]) -> None:
    if any(path.suffix.lower() in {".svg", ".desktop"} for path in files):
        execute(
            ["npm", "exec", "--yes", "--package=dprint@0.67.2", "--", "dprint", "fmt"]
        )


def restore_executable_modes() -> None:
    manifest = ROOT / "scripts/ci/executable-files.txt"
    if not manifest.is_file():
        raise RuntimeError(f"missing executable-mode manifest: {manifest}")
    for raw in manifest.read_text(encoding="utf-8").splitlines():
        path = raw.strip()
        if not path or path.startswith("#"):
            continue
        target = ROOT / path
        execute(["git", "ls-files", "--error-unmatch", "--", path])
        if not target.is_file() or target.is_symlink():
            raise RuntimeError(
                f"required executable is missing or is a symlink: {path}"
            )
        target.chmod(0o755)
        execute(["git", "update-index", "--chmod=+x", "--", path])
        if not os.access(target, os.X_OK):
            raise RuntimeError(f"failed to restore executable mode: {path}")


def dispatch_ci(branch: str) -> None:
    token = os.environ.get("GITHUB_TOKEN")
    repository = os.environ.get("GITHUB_REPOSITORY")
    if not token or not repository:
        raise RuntimeError(
            "GITHUB_TOKEN and GITHUB_REPOSITORY are required to dispatch CI"
        )
    api = os.environ.get("GITHUB_API_URL", "https://api.github.com")
    url = f"{api}/repos/{repository}/actions/workflows/ci.yml/dispatches"
    request = urllib.request.Request(
        url,
        data=json.dumps({"ref": branch}).encode("utf-8"),
        method="POST",
        headers={
            "Accept": "application/vnd.github+json",
            "Authorization": f"Bearer {token}",
            "Content-Type": "application/json",
            "X-GitHub-Api-Version": "2022-11-28",
        },
    )
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            if response.status != 204:
                raise RuntimeError(
                    f"GitRun CI dispatch returned HTTP {response.status}"
                )
    except urllib.error.HTTPError as error:
        detail = error.read().decode("utf-8", errors="replace")
        raise RuntimeError(
            f"GitRun CI dispatch failed: HTTP {error.code}: {detail}"
        ) from error
    print(f"Dispatched GitRun CI for latest branch head: {branch}")


def commit_and_push() -> None:
    execute(["git", "add", "-u", "--", "."])
    status = subprocess.run(
        ["git", "diff", "--cached", "--quiet", "--exit-code"], cwd=ROOT, check=False
    )
    branch = os.environ.get("GITHUB_HEAD_REF") or os.environ.get("GITHUB_REF_NAME")
    if not branch:
        raise RuntimeError("GitHub branch context is missing; refusing formatter push")
    if status.returncode == 0:
        print(
            "No formatting or executable-mode changes detected; skipping commit and push."
        )
        if os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch":
            dispatch_ci(branch)
        return
    if status.returncode != 1:
        raise RuntimeError("cannot inspect staged formatter changes")
    execute(["git", "config", "user.name", "github-actions[bot]"])
    execute(
        [
            "git",
            "config",
            "user.email",
            "41898282+github-actions[bot]@users.noreply.github.com",
        ]
    )
    execute(["git", "commit", "-m", "style: format repository sources"])
    execute(["git", "push", "origin", f"HEAD:{branch}"])
    dispatch_ci(branch)


def main() -> None:
    files = tracked_files()
    prettier_exts = {
        ".js",
        ".jsx",
        ".mjs",
        ".cjs",
        ".ts",
        ".tsx",
        ".mts",
        ".cts",
        ".json",
        ".jsonc",
        ".yml",
        ".yaml",
        ".md",
        ".mdx",
        ".css",
        ".scss",
        ".less",
        ".html",
        ".htm",
        ".graphql",
        ".gql",
    }
    prettier_files = [
        path
        for path in files
        if path.suffix.lower() in prettier_exts
        and ".github/workflows/" not in path.relative_to(ROOT).as_posix()
    ]
    python_files = [path for path in files if path.suffix.lower() == ".py"]
    rust_files = [path for path in files if path.suffix.lower() == ".rs"]
    toml_files = [path for path in files if path.suffix.lower() == ".toml"]
    powershell_files = [
        path for path in files if path.suffix.lower() in {".ps1", ".psm1", ".psd1"}
    ]
    print(
        f"Formatter inventory: {len(prettier_files)} Prettier, {len(python_files)} Python, "
        f"{len(rust_files)} Rust, {len(toml_files)} TOML, {len(powershell_files)} PowerShell, "
        f"{sum(path.suffix.lower() in {'.sh', '.bash'} or ('.' not in path.name and bool(shell_language(path))) for path in files)} shell, "
        f"{sum(path.name == 'Dockerfile' or path.name.endswith('.Dockerfile') for path in files)} Dockerfile, "
        f"{sum(path.suffix.lower() in {'.svg', '.desktop'} for path in files)} SVG/desktop."
    )
    run_prettier(prettier_files)
    run_ruff(python_files)
    if rust_files:
        execute(["cargo", "fmt", "--all"])
    format_shell(files)
    format_dockerfiles(files)
    format_dprint(files)
    if toml_files:
        execute(
            [ensure_taplo(), "fmt", *[path.relative_to(ROOT) for path in toml_files]]
        )
    run_powershell(powershell_files)
    restore_executable_modes()
    commit_and_push()


if __name__ == "__main__":
    main()
