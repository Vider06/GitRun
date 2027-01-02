#!/usr/bin/env python3
"""Regression tests for the dashboard Linux dependency probes."""

from __future__ import annotations

import importlib.util
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MODULE_PATH = ROOT / "scripts" / "ci" / "check-dashboard-distro-dependencies.py"
SPEC = importlib.util.spec_from_file_location(
    "dashboard_distro_dependencies", MODULE_PATH
)
assert SPEC is not None and SPEC.loader is not None
PROBES = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(PROBES)


class DashboardDistroDependencyTests(unittest.TestCase):
    def test_failed_install_short_circuits_pkg_config_checks(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            bin_dir = root / "bin"
            bin_dir.mkdir()
            marker = root / "pkg-config-called"
            pkg_config = bin_dir / "pkg-config"
            pkg_config.write_text(
                '#!/bin/sh\nprintf called >"$PKG_CONFIG_MARKER"\nexit 0\n',
                encoding="utf-8",
            )
            pkg_config.chmod(0o755)
            env = os.environ.copy()
            env["PATH"] = f"{bin_dir}:{env.get('PATH', '')}"
            env["PKG_CONFIG_MARKER"] = str(marker)
            result = subprocess.run(
                [
                    "sh",
                    "-ec",
                    PROBES.build_probe_command("sh -c 'exit 23' && true"),
                ],
                check=False,
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(result.returncode, 23, result.stderr)
            self.assertFalse(marker.exists())

    def test_void_probe_skips_packages_already_installed_by_the_base_image(
        self,
    ) -> None:
        install = next(
            command
            for label, _image, command in PROBES.PROBES
            if label == "Void Linux (musl, XBPS)"
        )
        self.assertIn("xbps-query -p pkgver", install)
        self.assertIn('xbps-install -y "$package"', install)
        self.assertIn("for package in", install)

    def test_opensuse_probe_uses_verified_mirror_fallbacks(self) -> None:
        install = next(
            command
            for label, _image, command in PROBES.PROBES
            if label == "openSUSE (glibc)"
        )
        for marker in (
            "ftp.tu-chemnitz.de/pub/linux/opensuse/tumbleweed/repo/oss/",
            "ftp.gwdg.de/pub/opensuse/tumbleweed/repo/oss/",
            "ftp.halifax.rwth-aachen.de/opensuse/tumbleweed/repo/oss/",
            "repo_gpgcheck=1",
            "gpgcheck=1",
        ):
            self.assertIn(marker, install)
        self.assertIn("modifyrepo --disable --all", install)


if __name__ == "__main__":
    unittest.main()
