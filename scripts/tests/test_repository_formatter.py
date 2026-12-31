from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).resolve().parents[1] / "ci" / "repository-formatter.py"
SPEC = importlib.util.spec_from_file_location("repository_formatter", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class FormatterDownloadTests(unittest.TestCase):
    def test_download_rejects_missing_checksum_before_network_access(self) -> None:
        with tempfile.TemporaryDirectory(
            prefix="gitrun-formatter-checksum-"
        ) as directory:
            destination = Path(directory) / "tool.gz"
            with self.assertRaisesRegex(RuntimeError, "pinned 64-character SHA-256"):
                MODULE.download("https://invalid.example/tool.gz", destination, "")
            self.assertFalse(destination.exists())

    def test_taplo_checksum_is_pinned(self) -> None:
        self.assertEqual(len(MODULE.TAPLO_SHA256), 64)
        self.assertTrue(all(c in "0123456789abcdef" for c in MODULE.TAPLO_SHA256))


if __name__ == "__main__":
    unittest.main()
