from __future__ import annotations

import subprocess
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
MANIFEST = ROOT / "scripts" / "ci" / "executable-files.txt"
WORKFLOW = ROOT / ".github" / "workflows" / "rustfmt-autofix.yml"


def test_executable_manifest_is_unique_and_tracks_only_executable_files() -> None:
    paths = [
        line.strip()
        for line in MANIFEST.read_text(encoding="utf-8").splitlines()
        if line.strip() and not line.lstrip().startswith("#")
    ]
    assert paths
    assert len(paths) == len(set(paths))
    assert "scripts/ci/ci-lib.sh" in paths

    for path in paths:
        result = subprocess.run(
            ["git", "ls-files", "-s", "--", path],
            cwd=ROOT,
            check=True,
            capture_output=True,
            text=True,
        )
        metadata = result.stdout.split("\t", 1)[0].split()
        assert metadata and metadata[0] == "100755", f"{path} is not mode 100755"
        entry = ROOT / path
        assert entry.is_file() and not entry.is_symlink(), path


def test_formatting_workflow_restores_modes_after_formatting_before_push() -> None:
    workflow = WORKFLOW.read_text(encoding="utf-8")
    assert "finalize:" in workflow
    assert "needs: format" in workflow
    restore = workflow.index("- name: Restore required executable modes")
    commit = workflow.index("- name: Commit and push formatting changes")
    assert restore < commit
    assert "scripts/ci/executable-files.txt" in workflow
    assert "git update-index --chmod=+x" in workflow
