#!/usr/bin/env python3
"""Regression tests for the XBPS runit upgrade hook."""

from __future__ import annotations

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HOOK = ROOT / "packaging/xbps/INSTALL"


class XbpsInstallHookTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.log = self.root / "sv.log"
        self.service_root = self.root / "var-service"
        self.service_root.mkdir()
        target = self.root / "service-definition"
        target.mkdir()
        for service in ("gitrun-control", "gitrun", "gitrun-gsr"):
            (self.service_root / service).symlink_to(target, target_is_directory=True)

        source = HOOK.read_text(encoding="utf-8")
        original_path = 'path="/var/service/$service"'
        if original_path not in source:
            raise AssertionError("XBPS hook service path contract changed")
        self.test_hook = self.root / "INSTALL"
        self.test_hook.write_text(
            source.replace(original_path, 'path="$TEST_SERVICE_ROOT/$service"'),
            encoding="utf-8",
        )

        fake_sv = self.bin / "sv"
        fake_sv.write_text(
            "#!/bin/sh\n"
            'printf "%s\\n" "$*" >>"$SV_LOG"\n'
            'if [ "$1" = status ]; then\n'
            '  if [ "${SV_INITIAL_STATUS:-run}" = run ]; then\n'
            '    printf "run: %s: (pid 123) 1s\\n" "$2"\n'
            "  else\n"
            '    printf "down: %s: 0s, normally up, want down\\n" "$2"\n'
            "  fi\n"
            "  exit 0\n"
            "fi\n"
            'if [ "$1" = -w ] && [ "$3" = down ] && [ "${SV_FAIL_DOWN:-0}" = 1 ]; then exit 1; fi\n'
            'if [ "$1" = -w ] && [ "$3" = up ] && [ "${SV_FAIL_UP:-0}" = 1 ]; then exit 1; fi\n'
            "exit 0\n",
            encoding="utf-8",
        )
        fake_sv.chmod(0o755)

    def run_hook(self, **extra_env: str) -> subprocess.CompletedProcess[str]:
        env = os.environ.copy()
        env.update(
            {
                "PATH": f"{self.bin}:{env.get('PATH', '')}",
                "SV_LOG": str(self.log),
                "TEST_SERVICE_ROOT": str(self.service_root),
                **extra_env,
            }
        )
        return subprocess.run(
            ["/bin/sh", str(self.test_hook), "post", "", "", "yes"],
            check=False,
            capture_output=True,
            text=True,
            env=env,
        )

    def test_active_services_are_stopped_and_started_with_waits(self) -> None:
        result = self.run_hook()
        self.assertEqual(result.returncode, 0, result.stderr)
        commands = self.log.read_text(encoding="utf-8").splitlines()
        self.assertEqual(
            commands,
            [
                f"status {self.service_root}/gitrun-control",
                f"-w 15 down {self.service_root}/gitrun-control",
                f"-w 30 up {self.service_root}/gitrun-control",
                f"status {self.service_root}/gitrun",
                f"-w 15 down {self.service_root}/gitrun",
                f"-w 30 up {self.service_root}/gitrun",
                f"status {self.service_root}/gitrun-gsr",
                f"-w 15 down {self.service_root}/gitrun-gsr",
                f"-w 30 up {self.service_root}/gitrun-gsr",
            ],
        )

    def test_inactive_services_are_not_enabled_or_restarted(self) -> None:
        result = self.run_hook(SV_INITIAL_STATUS="down")
        self.assertEqual(result.returncode, 0, result.stderr)
        commands = self.log.read_text(encoding="utf-8").splitlines()
        self.assertTrue(commands)
        self.assertTrue(all(command.startswith("status ") for command in commands))

    def test_missing_service_link_is_left_untouched(self) -> None:
        (self.service_root / "gitrun").unlink()
        result = self.run_hook()
        self.assertEqual(result.returncode, 0, result.stderr)
        commands = self.log.read_text(encoding="utf-8").splitlines()
        self.assertEqual(
            commands,
            [
                f"status {self.service_root}/gitrun-control",
                f"-w 15 down {self.service_root}/gitrun-control",
                f"-w 30 up {self.service_root}/gitrun-control",
                f"status {self.service_root}/gitrun-gsr",
                f"-w 15 down {self.service_root}/gitrun-gsr",
                f"-w 30 up {self.service_root}/gitrun-gsr",
            ],
        )

    def test_stop_timeout_restores_up_intent_before_failing(self) -> None:
        result = self.run_hook(SV_FAIL_DOWN="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("failed to stop active gitrun-control", result.stderr)
        commands = self.log.read_text(encoding="utf-8").splitlines()
        self.assertEqual(
            commands,
            [
                f"status {self.service_root}/gitrun-control",
                f"-w 15 down {self.service_root}/gitrun-control",
                f"up {self.service_root}/gitrun-control",
            ],
        )

    def test_failed_restart_fails_the_package_hook(self) -> None:
        result = self.run_hook(SV_FAIL_UP="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("failed to restart active gitrun-control", result.stderr)


if __name__ == "__main__":
    unittest.main()
