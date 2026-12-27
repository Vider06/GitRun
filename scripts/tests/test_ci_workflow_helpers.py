"""Regression tests for shared CI workflow helpers."""

from __future__ import annotations

import importlib.util
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[2]
MODULE_PATH = ROOT / "scripts" / "ci" / "ci-workflow.py"
SPEC = importlib.util.spec_from_file_location("gitrun_ci_workflow", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
CI = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CI)


class CacheNoteTests(unittest.TestCase):
    def test_cache_note_accepts_path_objects(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            cache = root / "rustup"
            cache.mkdir()
            (cache / "marker").write_text("cached", encoding="utf-8")
            report = root / "caches.tsv"
            with patch.dict(os.environ, {"CI_CACHES": str(report)}):
                CI.cache_note("toolchain", "primary", "partial", cache)
            row = report.read_text(encoding="utf-8").strip().split("\t")
            self.assertEqual(row[0:2], ["toolchain", "partial"])
            self.assertEqual(row[2], "0.0 MB")

    def test_cache_note_accepts_multiple_paths(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            first = root / "first"
            second = root / "second"
            first.mkdir()
            second.mkdir()
            (first / "one").write_bytes(b"1")
            (second / "two").write_bytes(b"22")
            report = root / "caches.tsv"
            with patch.dict(os.environ, {"CI_CACHES": str(report)}):
                CI.cache_note("registry", "primary", "partial", [first, second])
            self.assertIn(
                "registry\tpartial\t0.0 MB", report.read_text(encoding="utf-8")
            )


class ArchiveMemberTests(unittest.TestCase):
    def test_archive_directory_is_not_selected_as_executable(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            docker_dir = root / "docker"
            docker_dir.mkdir()
            executable = docker_dir / "docker"
            executable.write_bytes(b"docker binary")
            result = CI.find_archive_file(root, "docker", "docker-cli")
            self.assertEqual(result, executable)
            self.assertTrue(result.is_file())

    def test_ambiguous_archive_executables_fail_closed(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for directory in ("one", "two"):
                child = root / directory
                child.mkdir()
                (child / "docker").write_bytes(directory.encode())
            with self.assertRaisesRegex(RuntimeError, "found 2"):
                CI.find_archive_file(root, "docker", "docker-cli")


if __name__ == "__main__":
    unittest.main()
