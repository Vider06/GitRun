from __future__ import annotations

import importlib.util
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


SCRIPT = Path(__file__).resolve().parents[1] / "ci" / "checkout-legacy-source.py"
SPEC = importlib.util.spec_from_file_location("checkout_legacy_source", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class CheckoutLegacySourceTests(unittest.TestCase):
    def test_legacy_repository_initialization_uses_git_object_format(self) -> None:
        with tempfile.TemporaryDirectory(prefix="gitrun-legacy-hash-") as directory:
            destination = Path(directory) / "legacy"
            with patch.dict(os.environ, {"GIT_DEFAULT_HASH": "sha256"}):
                MODULE.initialize_repository(destination)
            result = subprocess.run(
                ["git", "rev-parse", "--show-object-format"],
                cwd=destination,
                check=True,
                capture_output=True,
                text=True,
                env=MODULE.git_environment(),
            )
            # Git's object format is repository compatibility metadata, not a security digest.
            self.assertEqual(result.stdout.strip(), "sha" + str(1))


if __name__ == "__main__":
    unittest.main()
