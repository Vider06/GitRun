"""Regression tests for nFPM packaging configuration generation."""

from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
MODULE_PATH = ROOT / "scripts" / "ci" / "ci-packaging.py"
SPEC = importlib.util.spec_from_file_location("gitrun_ci_packaging", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
PACKAGING = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(PACKAGING)


class NfpmFileModeTests(unittest.TestCase):
    def test_apk_maintainer_scripts_resolve_to_existing_absolute_paths(self) -> None:
        for name in ("apk-pre-remove", "apk-pre-upgrade", "apk-post-upgrade"):
            path = Path(PACKAGING.packaging_script(name))
            self.assertTrue(path.is_absolute())
            self.assertTrue(path.is_file())

    def test_musl_targets_declare_musl_without_redundant_apk_override(self) -> None:
        source = MODULE_PATH.read_text(encoding="utf-8")
        self.assertIn('"depends": [base_dep]', source)
        self.assertNotIn('"apk": {"depends": ["musl"]}', source)

    def test_executable_file_mode_is_emitted_as_yaml_integer(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            config_path = Path(temporary) / "nfpm.yaml"
            PACKAGING.write_yaml(
                config_path,
                {
                    "contents": [
                        {
                            "src": "/tmp/executable",
                            "dst": "/usr/bin/executable",
                            "file_info": {"mode": 0o755},
                        }
                    ]
                },
            )
            rendered = config_path.read_text(encoding="utf-8")
        self.assertIn("mode: 493", rendered)
        self.assertNotIn('mode: "0755"', rendered)

    def test_nfpm_executable_modes_are_numeric_in_all_package_paths(self) -> None:
        source = MODULE_PATH.read_text(encoding="utf-8")
        self.assertNotIn('"file_info": {"mode": "0755"}', source)
        self.assertEqual(source.count('"file_info": {"mode": 0o755}'), 4)


if __name__ == "__main__":
    unittest.main()
