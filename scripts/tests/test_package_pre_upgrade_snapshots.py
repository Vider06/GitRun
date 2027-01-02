#!/usr/bin/env python3
"""Regression tests for APK/XBPS pre-upgrade service-state snapshots."""

from __future__ import annotations

import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


class PackagePreUpgradeSnapshotTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.state_dir = self.root / "var-lib-gitrun"
        self.state_dir.mkdir(mode=0o700)
        self.service_definition = self.root / "etc-sv-gitrun-control"
        self.service_definition.mkdir()
        (self.service_definition / "run").write_text("#!/bin/sh\n", encoding="utf-8")
        self.service_root = self.root / "var-service"
        self.service_root.mkdir()
        self.runlevel_root = self.root / "runlevels-default"
        self.runlevel_root.mkdir()
        self.init_script = self.root / "init.d-gitrun-control"

    def run_rewritten_hook(
        self,
        source_path: Path,
        hook_name: str,
        replacements: tuple[tuple[str, str], ...],
        args: tuple[str, ...] = (),
    ) -> subprocess.CompletedProcess[str]:
        source = source_path.read_text(encoding="utf-8")
        for old, new in replacements:
            if old not in source:
                raise AssertionError(f"{hook_name} hook contract changed: {old}")
            source = source.replace(old, new)
        # The real hooks require a root-owned state directory. The test uses a
        # private temporary directory and preserves the ownership check's result.
        source = source.replace('stat -c %u "$state_dir"', "printf 0")
        test_hook = self.root / hook_name
        test_hook.write_text(source, encoding="utf-8")
        return subprocess.run(
            ["/bin/sh", str(test_hook), *args],
            check=False,
            capture_output=True,
            text=True,
        )

    def assert_repeated_snapshot_refreshes_disabled_state(
        self,
        hook_path: Path,
        hook_name: str,
        replacements: tuple[tuple[str, str], ...],
        args: tuple[str, ...] = (),
        enabled_link: Path | None = None,
    ) -> None:
        marker = self.state_dir / "control-manager-pre-upgrade-v1"
        marker.write_text("legacy\n", encoding="utf-8")

        first = self.run_rewritten_hook(hook_path, hook_name, replacements, args)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(marker.read_text(encoding="utf-8"), "disabled\n")

        if enabled_link is not None:
            enabled_link.symlink_to(self.service_definition, target_is_directory=True)
            second = self.run_rewritten_hook(hook_path, hook_name, replacements, args)
            self.assertEqual(second.returncode, 0, second.stderr)
            self.assertEqual(marker.read_text(encoding="utf-8"), "enabled\n")

    def test_xbps_refreshes_stale_legacy_snapshot(self) -> None:
        self.assert_repeated_snapshot_refreshes_disabled_state(
            ROOT / "packaging/xbps/INSTALL",
            "xbps-INSTALL",
            (
                ("state_dir=/var/lib/gitrun", f'state_dir="{self.state_dir}"'),
                ("/etc/sv/gitrun-control/run", f"{self.service_definition}/run"),
                ("/var/service/gitrun-control", f"{self.service_root}/gitrun-control"),
            ),
            args=("pre", "", "", "yes"),
            enabled_link=self.service_root / "gitrun-control",
        )

    def test_apk_refreshes_stale_legacy_snapshot(self) -> None:
        self.assert_repeated_snapshot_refreshes_disabled_state(
            ROOT / "packaging/apk-pre-upgrade",
            "apk-pre-upgrade",
            (
                ("/var/lib/gitrun", str(self.state_dir)),
                ("/etc/init.d/gitrun-control", str(self.init_script)),
                ("/etc/sv/gitrun-control/run", f"{self.service_definition}/run"),
                (
                    "/etc/runlevels/default/gitrun-control",
                    str(self.runlevel_root / "gitrun-control"),
                ),
                (
                    "/var/service/gitrun-control",
                    str(self.service_root / "gitrun-control"),
                ),
            ),
            enabled_link=self.runlevel_root / "gitrun-control",
        )


if __name__ == "__main__":
    unittest.main()
