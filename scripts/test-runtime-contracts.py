#!/usr/bin/env python3
"""Exercise the real CLI/GSR watchdog process-exit recovery contract."""

import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
binary = Path(
    sys.argv[1] if len(sys.argv) > 1 else ROOT / "target/debug/gitrun"
).resolve()

if not binary.is_file() or not os.access(binary, os.X_OK):
    raise SystemExit(f"GitRun binary missing or not executable: {binary}")

expected = "".join((ROOT / "version.txt").read_text().split())
version = subprocess.run(
    [str(binary), "--no-cat", "-V", "--gitrun"],
    text=True,
    capture_output=True,
    check=True,
).stdout.strip()
if version != f"GitRun {expected}":
    raise SystemExit(
        f"Version contract failed: expected GitRun {expected}, got {version}"
    )

with tempfile.TemporaryDirectory(prefix="gitrun-watchdog-") as temporary:
    base = Path(temporary)
    state = base / "state"
    logs = base / "log"
    state.mkdir()
    logs.mkdir()

    config = (ROOT / "config/config.example.env").read_text()

    def set_config_value(contents: str, key: str, value: Path) -> str:
        lines = contents.splitlines()
        matches = [
            index for index, line in enumerate(lines) if line.startswith(f"{key}=")
        ]
        if len(matches) != 1:
            raise RuntimeError(
                f"Expected exactly one {key} entry in config example, found {len(matches)}"
            )
        lines[matches[0]] = f"{key}={value}"
        return "\n".join(lines) + "\n"

    config = set_config_value(config, "GITRUN_STATE_DIR", state)
    config = set_config_value(config, "GITRUN_LOG_DIR", logs)
    envfile = base / "gitrun.env"
    envfile.write_text(config)
    env = os.environ.copy()
    env["GITRUN_CONFIG_FILE"] = str(envfile)

    watchdog_log = base / "watchdog.log"
    child = None
    with watchdog_log.open("w") as log:
        watchdog = subprocess.Popen(
            [str(binary), "gsr-watchdog"],
            env=env,
            stdout=log,
            stderr=subprocess.STDOUT,
        )
        try:
            ready = False
            for _ in range(50):
                log_text = watchdog_log.read_text(errors="replace")
                if "gitrun-gsr: watching gitrun-autoscaler" in log_text:
                    ready = True
                    break
                if watchdog.poll() is not None:
                    raise RuntimeError(
                        "GSR watchdog exited before reporting readiness: " + log_text
                    )
                time.sleep(0.2)
            if not ready:
                raise RuntimeError(
                    "GSR watchdog did not become ready: "
                    + watchdog_log.read_text(errors="replace")
                )

            child = subprocess.Popen(["sleep", "60"])
            (state / "gitrun-autoscaler.pid").write_text(str(child.pid) + "\n")
            time.sleep(11)
            if child.poll() is not None:
                raise RuntimeError(
                    "test child exited before watchdog observed it alive"
                )

            child.terminate()
            try:
                child.wait(timeout=3)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
            child = None

            for _ in range(30):
                events = (
                    path.read_text(errors="replace")
                    for path in state.rglob("*")
                    if path.is_file()
                )
                if any("exited unexpectedly" in event for event in events):
                    print(
                        "PASS: runtime CLI started a separate GSR watchdog "
                        "and recorded the unexpected child exit"
                    )
                    break
                if watchdog.poll() is not None:
                    raise RuntimeError(
                        "GSR watchdog exited before recording crash event: "
                        + watchdog_log.read_text(errors="replace")
                    )
                time.sleep(0.5)
            else:
                for path in state.rglob("*"):
                    if path.is_file():
                        print(
                            path,
                            path.read_text(errors="replace"),
                            file=sys.stderr,
                        )
                print(watchdog_log.read_text(errors="replace"), file=sys.stderr)
                raise RuntimeError(
                    "GSR watchdog did not persist the expected crash event"
                )
        finally:
            if child is not None and child.poll() is None:
                child.kill()
                child.wait()
            if watchdog.poll() is None:
                watchdog.terminate()
            try:
                watchdog.wait(timeout=5)
            except subprocess.TimeoutExpired:
                watchdog.kill()
                watchdog.wait()
