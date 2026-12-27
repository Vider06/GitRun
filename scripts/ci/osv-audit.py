#!/usr/bin/env python3
"""Run checksum-pinned OSV-Scanner against all supported repository lockfiles."""

from __future__ import annotations
import hashlib
import os
import re
import subprocess
import sys
import urllib.request
from pathlib import Path

VERSION = "2.6.0"
URL = f"https://github.com/google/osv-scanner/releases/download/v{VERSION}/osv-scanner_linux_amd64"
CHECKSUM_FILE = (
    Path(__file__).resolve().parents[2] / "verification/osv-scanner-linux-amd64.sha256"
)


def expected_checksum() -> str:
    fields = CHECKSUM_FILE.read_text(encoding="ascii").strip().split()
    if (
        len(fields) != 2
        or fields[1] != "osv-scanner_linux_amd64"
        or not re.fullmatch(r"[0-9a-f]{64}", fields[0])
    ):
        raise RuntimeError("OSV-Scanner checksum manifest is malformed")
    return fields[0]


def main() -> int:
    checksum = expected_checksum()
    cache = Path.home() / ".cache/osv-scanner" / f"v{VERSION}"
    cache.mkdir(parents=True, exist_ok=True)
    binary = cache / "osv-scanner"
    digest = hashlib.sha256(binary.read_bytes()).hexdigest() if binary.is_file() else ""
    if not binary.is_file() or not os.access(binary, os.X_OK) or digest != checksum:
        temporary = cache / f"osv-scanner.{os.getpid()}.tmp"
        try:
            print(f"Downloading OSV-Scanner {VERSION}", flush=True)
            urllib.request.urlretrieve(URL, temporary)
            actual = hashlib.sha256(temporary.read_bytes()).hexdigest()
            if actual != checksum:
                raise RuntimeError(
                    f"checksum mismatch: expected {checksum}, got {actual}"
                )
            temporary.chmod(0o755)
            temporary.replace(binary)
        finally:
            temporary.unlink(missing_ok=True)

    command = [str(binary), "scan", "source", "--recursive", "--format", "table", "."]
    print("Scanning all supported dependency lockfiles recursively.", flush=True)
    result = subprocess.run(
        command,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        check=False,
    )
    output = result.stdout or ""
    print(output, end="" if not output or output.endswith("\n") else "\n")
    log = Path(os.environ.get("RUNNER_TEMP", "/tmp")) / "osv-audit.log"
    log.write_text(output, encoding="utf-8")
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as stream:
            stream.write("## OSV dependency audit\n\n")
            stream.write("OSV-Scanner " + VERSION + " · recursive lockfile scan\n\n")
            stream.write(
                chr(96) * 3 + "text\n" + output[-12000:] + "\n" + chr(96) * 3 + "\n"
            )
    if result.returncode == 0:
        print("OSV-Scanner completed without findings.")
        return 0
    if result.returncode != 1:
        print(
            f"OSV-Scanner technical failure: exit {result.returncode}", file=sys.stderr
        )
        return result.returncode
    match = re.search(r"\((\d+)\s+Critical,\s*(\d+)\s+High,", output, re.I)
    if not match:
        print("Cannot parse OSV severity summary; failing closed.", file=sys.stderr)
        return 2
    critical, high = map(int, match.groups())
    print(f"OSV findings: critical={critical}, high={high}")
    if critical or high:
        print("High or Critical vulnerabilities found.", file=sys.stderr)
        return 1
    print(
        "No High or Critical vulnerabilities found; lower severities remain reported."
    )
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as error:
        print(f"OSV audit failed: {error}", file=sys.stderr)
        raise SystemExit(2)
