from __future__ import annotations

import subprocess
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
MANIFEST = ROOT / "scripts" / "ci" / "executable-files.txt"
WORKFLOW = ROOT / ".github" / "workflows" / "rustfmt-autofix.yml"
FORMATTER = ROOT / "scripts" / "ci" / "repository-formatter.py"


class ExecutableModeManifestTests(unittest.TestCase):
    def test_executable_manifest_is_unique_and_tracks_only_executable_files(
        self,
    ) -> None:
        paths = [
            line.strip()
            for line in MANIFEST.read_text(encoding="utf-8").splitlines()
            if line.strip() and not line.lstrip().startswith("#")
        ]
        self.assertTrue(paths)
        self.assertEqual(len(paths), len(set(paths)))
        self.assertIn("scripts/ci/ci-lib.sh", paths)

        for path in paths:
            result = subprocess.run(
                ["git", "ls-files", "-s", "--", path],
                cwd=ROOT,
                check=True,
                capture_output=True,
                text=True,
            )
            metadata = result.stdout.split("\t", 1)[0].split()
            self.assertTrue(
                metadata and metadata[0] == "100755", f"{path} is not mode 100755"
            )
            entry = ROOT / path
            self.assertTrue(entry.is_file() and not entry.is_symlink(), path)

    def test_formatting_workflow_delegates_to_formatter_and_restores_modes_before_push(
        self,
    ) -> None:
        workflow = WORKFLOW.read_text(encoding="utf-8")
        formatter = FORMATTER.read_text(encoding="utf-8")
        self.assertIn("python3 scripts/ci/repository-formatter.py", workflow)
        restore = formatter.index("    restore_executable_modes()")
        commit = formatter.index("    commit_and_push()")
        self.assertLess(restore, commit)
        self.assertIn("scripts/ci/executable-files.txt", formatter)
        self.assertIn("update-index", formatter)
        self.assertIn("--chmod=+x", formatter)


if __name__ == "__main__":
    unittest.main()
