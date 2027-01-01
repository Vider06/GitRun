from __future__ import annotations

import importlib.util
import os
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "ci" / "ci-workflow.py"
SPEC = importlib.util.spec_from_file_location("gitrun_ci_workflow", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class CiWorkflowTimeoutTests(unittest.TestCase):
    def test_timeout_kills_descendant_and_preserves_partial_diagnostic(self) -> None:
        child = "import time; time.sleep(5)"
        parent = (
            "import subprocess,sys,time; "
            f"subprocess.Popen([sys.executable, '-c', {child!r}]); "
            "print('last diagnostic without newline', end='', flush=True); "
            "time.sleep(5)"
        )
        with tempfile.TemporaryDirectory(prefix="gitrun-ci-timeout-") as directory:
            with patch.dict(os.environ, {"CI_LOGS": directory}):
                started = time.monotonic()
                result = MODULE.run_logged(
                    "timeout descendant regression",
                    [sys.executable, "-c", parent],
                    timeout=0.2,
                )
                elapsed = time.monotonic() - started
            self.assertFalse(result)
            self.assertLess(elapsed, 2.0)
            log = Path(directory) / "timeout_descendant_regression.log"
            self.assertIn(
                "last diagnostic without newline", log.read_text(encoding="utf-8")
            )

    def test_invalid_utf8_output_is_replaced_and_preserved(self) -> None:
        script = "import sys; sys.stdout.buffer.write(b'before\\xffafter\\n')"
        with tempfile.TemporaryDirectory(prefix="gitrun-ci-invalid-utf8-") as directory:
            with patch.dict(os.environ, {"CI_LOGS": directory}):
                result = MODULE.run_logged(
                    "invalid utf8 reader regression",
                    [sys.executable, "-c", script],
                    timeout=2.0,
                )
            self.assertTrue(result)
            log = Path(directory) / "invalid_utf8_reader_regression.log"
            self.assertEqual(log.read_text(encoding="utf-8"), "before\\ufffdafter\\n")

    def test_timeout_still_applies_after_child_closes_both_output_streams(self) -> None:
        script = "import os,time; os.close(1); os.close(2); time.sleep(5)"
        with tempfile.TemporaryDirectory(
            prefix="gitrun-ci-closed-streams-"
        ) as directory:
            with patch.dict(os.environ, {"CI_LOGS": directory}):
                started = time.monotonic()
                result = MODULE.run_logged(
                    "timeout closed streams regression",
                    [sys.executable, "-c", script],
                    timeout=0.2,
                )
                elapsed = time.monotonic() - started
            self.assertFalse(result)
            self.assertLess(elapsed, 2.0)


if __name__ == "__main__":
    unittest.main()
