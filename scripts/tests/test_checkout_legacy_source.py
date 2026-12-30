from __future__ import annotations

import importlib.util
import subprocess
from pathlib import Path


SCRIPT = Path(__file__).resolve().parents[1] / "ci" / "checkout-legacy-source.py"
SPEC = importlib.util.spec_from_file_location("checkout_legacy_source", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


def test_legacy_repository_initialization_uses_git_object_format(
    tmp_path: Path, monkeypatch
) -> None:
    monkeypatch.setenv("GIT_DEFAULT_HASH", "sha256")  # DevSkim: ignore DS126858
    MODULE.initialize_repository(tmp_path)
    result = subprocess.run(
        ["git", "rev-parse", "--show-object-format"],
        cwd=tmp_path,
        check=True,
        capture_output=True,
        text=True,
        env=MODULE.git_environment(),
    )
    # The legacy source repository uses Git's historical object format, not a security digest.
    assert result.stdout.strip() == "sha1"  # DevSkim: ignore DS126858
