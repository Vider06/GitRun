#!/usr/bin/env python3
"""Verify Tauri v2 native build dependencies on representative Linux families.

These are isolated dependency probes, not claims that package installation or
service lifecycle is supported on every distribution. The probes use the
package names documented by Tauri for Debian, Fedora, Arch, openSUSE and Alpine,
plus the Void musl packages used for the ARM64 Desktop build.
"""

from __future__ import annotations

import subprocess
import sys

PROBES = (
    (
        "Debian/Ubuntu (glibc)",
        "ubuntu:24.04",
        "apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "
        "pkg-config build-essential curl wget file libxdo-dev libssl-dev "
        "libayatana-appindicator3-dev librsvg2-dev libwebkit2gtk-4.1-dev",
    ),
    (
        "Fedora (glibc)",
        "fedora:latest",
        "dnf install -y pkgconf-pkg-config gcc gcc-c++ make curl wget file openssl-devel "
        "libayatana-appindicator-gtk3-devel librsvg2-devel libxdo-devel webkit2gtk4.1-devel",
    ),
    (
        "Arch Linux (glibc)",
        "archlinux:latest",
        "pacman -Syu --noconfirm --needed pkgconf base-devel curl wget file openssl "
        "appmenu-gtk-module libayatana-appindicator librsvg xdotool webkit2gtk-4.1",
    ),
    (
        "openSUSE (glibc)",
        "opensuse/tumbleweed:latest",
        # Use fixed official mirrors as fallbacks. The default Tumbleweed
        # redirector can select a mirror whose rolling snapshot is temporarily
        # missing repodata files; one failed mirror must not hide a healthy one.
        "zypper --non-interactive modifyrepo --disable --all && "
        "printf '%s\\n' "
        "'[gitrun-oss]' "
        "'name=GitRun Tumbleweed OSS dependency probe' "
        "'enabled=1' "
        "'autorefresh=1' "
        "'baseurl=https://ftp.tu-chemnitz.de/pub/linux/opensuse/tumbleweed/repo/oss/' "
        "'baseurl=https://ftp.gwdg.de/pub/opensuse/tumbleweed/repo/oss/' "
        "'baseurl=https://ftp.halifax.rwth-aachen.de/opensuse/tumbleweed/repo/oss/' "
        "'gpgcheck=1' "
        "'repo_gpgcheck=1' "
        "'gpgkey=https://download.opensuse.org/tumbleweed/repo/oss/repodata/repomd.xml.key' "
        "> /etc/zypp/repos.d/gitrun-oss.repo && "
        "zypper --non-interactive --gpg-auto-import-keys refresh --force gitrun-oss && "
        # The rolling image can be newer than the repository snapshot served
        # during this run. Permit the solver to align already-installed runtime
        # libraries with the matching -devel packages from the refreshed repos.
        "zypper --non-interactive install --no-recommends --allow-downgrade "
        "pkgconf-pkg-config gcc gcc-c++ make gtk3-devel webkitgtk3-devel "
        "libopenssl-devel libayatana-appindicator3-devel librsvg-devel "
        "curl wget file",
    ),
    (
        "Alpine Linux (musl, x86_64 APK)",
        "alpine:3.24",
        "apk add --no-cache pkgconf build-base curl wget file openssl "
        "libayatana-appindicator-dev librsvg font-dejavu webkit2gtk-4.1-dev "
        "openssl-libs-static cairo-static harfbuzz-static glib-static wayland-static zlib-static",
    ),
    (
        "Void Linux (musl, XBPS)",
        "ghcr.io/void-linux/void-musl-full:20260801r1",
        "xbps-install -Suy && "
        "for package in pkg-config curl ca-certificates libwebkit2gtk41-devel "
        "libayatana-appindicator-devel librsvg-devel gtk+3-devel openssl-devel; do "
        'xbps-query -p pkgver "$package" >/dev/null 2>&1 || { '
        'xbps-install -y "$package" || exit $?; }; done',
    ),
)


PKG_CONFIG_CHECKS = (
    "pkg-config --exists webkit2gtk-4.1",
    "pkg-config --exists gtk+-3.0",
    "pkg-config --exists openssl",
    "pkg-config --exists ayatana-appindicator3-0.1",
    "printf 'WebKitGTK %s\\n' \"$(pkg-config --modversion webkit2gtk-4.1)\"",
    "printf 'AppIndicator %s\\n' \"$(pkg-config --modversion ayatana-appindicator3-0.1)\"",
)


def build_probe_command(install: str) -> str:
    """Keep package installation and all pkg-config checks in one fail-fast chain."""
    return "set -eu; " + " && ".join((install, *PKG_CONFIG_CHECKS))


def main() -> int:
    try:
        subprocess.run(["docker", "info"], check=True, stdout=subprocess.DEVNULL)
    except (FileNotFoundError, subprocess.CalledProcessError):
        print(
            "Dashboard distro dependency probes require a working Docker daemon.",
            file=sys.stderr,
        )
        return 2

    failed: list[str] = []
    for label, image, install in PROBES:
        print(f"::group::Dashboard native dependencies: {label}", flush=True)
        command = build_probe_command(install)
        result = subprocess.run(
            ["docker", "run", "--rm", "--pull=always", image, "sh", "-ec", command],
            check=False,
        )
        print("::endgroup::", flush=True)
        if result.returncode:
            failed.append(label)
            print(f"FAIL: {label} (exit {result.returncode})", file=sys.stderr)
        else:
            print(f"PASS: {label}")

    if failed:
        print(
            "Dashboard dependency probes failed: " + ", ".join(failed), file=sys.stderr
        )
        return 1
    print("Dashboard native dependency probes: PASS")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
