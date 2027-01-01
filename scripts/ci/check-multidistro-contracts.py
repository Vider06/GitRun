#!/usr/bin/env python3
"""Guard GitRun's multi-distro boundaries and package-format contracts.

This is a regression guard, not a claim that every host lifecycle is already
portable. Known legacy host integrations are inventoried with exact per-file
budgets until they are migrated to gitrun-platform. New or expanded direct
platform assumptions fail the check.
"""

from __future__ import annotations

import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

PATTERNS = {
    "apt-get": re.compile(r"\bapt-get\b"),
    "dpkg": re.compile(r"\bdpkg(?:-query)?\b"),
    "systemctl": re.compile(r"\bsystemctl\b"),
    "systemd-path": re.compile(r"/(?:etc|usr/lib|lib)/systemd/"),
    "systemd-run": re.compile(r"\bsystemd-run\b"),
}

# Temporary, explicit inventory of runtime paths not yet routed through the
# platform abstraction. Counts are upper bounds: a new occurrence in an
# existing file is a regression just as much as a new file would be.
RUNTIME_BASELINE = {
    "crates/gitrun-setup/src/lib.rs": {
        "apt-get": 13,
        "dpkg": 12,
        "systemctl": 38,
        "systemd-path": 31,
    },
    "crates/gitrun-updater/src/lib.rs": {"apt-get": 14},
    # Updater diagnostics: Debian package identity markers and Control Manager
    # unit-file probes. The latter are reached only after Systemd detection.
    "crates/gitrun-updater/src/state.rs": {"dpkg": 2, "systemd-path": 6},
    "crates/gitrun-cli/src/main.rs": {
        "apt-get": 2,
        "dpkg": 4,
        # Includes the Linux-only systemd snapshot integration test in
        # main.rs; production runtime references remain unchanged.
        "systemctl": 8,
        "systemd-path": 12,
    },
    "crates/gitrun-recovery/src/lib.rs": {
        "systemctl": 6,
        "systemd-path": 7,
    },
    "crates/gitrun-management/src/backend.rs": {
        "systemctl": 11,
        "systemd-path": 6,
    },
    "crates/gitrun-management/src/control_manager.rs": {
        "systemctl": 2,
        "systemd-path": 3,
        "systemd-run": 1,
    },
    "crates/gitrun-cli/src/manage.rs": {"systemctl": 1},
}

# Conditional host integrations are not migration debt: they are reachable
# only after explicit service-manager detection and have a tested native route.
CONDITIONAL_RUNTIME_ALLOWLIST = {
    "crates/gitrun-recovery/src/json_recovery.rs": {
        "systemd-run": 2,
        "description": "systemd-only transient-unit path; OpenRC/runit use direct privileged restore",
    },
}

# These occurrences are intentional and must remain isolated to their
# documented execution context rather than copied into host lifecycle code.
CONTEXT_ALLOWLIST = {
    "crates/gitrun-platform/src/lib.rs": "native package-manager and service-manager detection",
    "crates/gitrun-core/src/compatibility.rs": "command compatibility classifier; strings are not executed",
    "crates/gitrun-scheduler/src/api_service.rs": "package installation runs as container root inside the pinned Debian runner image",
    "scripts/ci/ci-lib.sh": "CI-only apt/dpkg helpers provision Debian-based GitHub Actions runners; they are not product runtime paths",
    "scripts/ci/force-ubuntu-archive-mirror.sh": "CI-only apt-get configures the Ubuntu archive mirror on the runner; it is not a product runtime path",
    "scripts/ci/apt-install-ubuntu.sh": "CI-only APT helper installs prerequisites from Ubuntu sources on the runner; it is not a product runtime path",
}

PREFIX_ALLOWLIST = (
    "scripts/ci/",  # CI-only scripts provision and inspect runners; they are not installed host runtime.
    ".github/workflows/",  # GitHub-hosted/self-hosted runner provisioning, not product runtime.
    "docker/",  # Pinned Debian container build environments.
    "Core/Dockers/",  # Pinned Debian runner/workbench container build environments.
    "systemd/",  # Native systemd unit definitions.
)

FILE_ALLOWLIST = {
    "packaging/gitrun-postinst": "DEB-only maintainer hook",
    "packaging/gitrun-prerm": "DEB-only maintainer hook",
    "scripts/build-deb.sh": "DEB-only package builder",
}

SCANNED_SUFFIXES = {".rs", ".sh", ".ps1", ".service"}


def tracked_files() -> list[str]:
    result = subprocess.run(
        ["git", "ls-files", "-z"], cwd=ROOT, check=True, capture_output=True
    )
    return [item.decode("utf-8") for item in result.stdout.split(b"\0") if item]


def read_text(path: Path) -> str | None:
    try:
        return path.read_text(encoding="utf-8")
    except (UnicodeDecodeError, OSError):
        return None


def check_platform_catalog(errors: list[str]) -> None:
    source = (ROOT / "crates/gitrun-platform/src/lib.rs").read_text(encoding="utf-8")
    required = (
        "Apt",
        "Dnf",
        "Zypper",
        "Pacman",
        "Apk",
        "Xbps",
        "Emerge",
        "Systemd",
        "OpenRc",
        "Runit",
        "ManagedService",
        "ServiceAction",
        "service_command_candidates",
        "service_command",
        "service_is_installed",
        "trusted_privilege_escalation_binary",
        "known_distributions_prefer_their_native_package_manager",
    )
    missing = [item for item in required if item not in source]
    if missing:
        errors.append(
            "gitrun-platform is missing expected platform contracts: "
            + ", ".join(missing)
        )


def check_release_package_boundaries(errors: list[str]) -> None:
    release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
    expected_jobs = (
        "prepare",
        "build-server",
        "build-dashboard",
        "collect",
        "package-server",
        "package-dashboard",
        "migration-package",
        "verify-ci-attestation",
        "package-certification",
        "sign",
        "release",
    )
    for job in expected_jobs:
        count = release.count(f"\n  {job}:\n")
        if count != 1:
            errors.append(
                f"release workflow must declare {job} exactly once; found {count}"
            )

    install_notes = release.find('"## Install or update",')
    overview_notes = release.find('"## Release overview",')
    if install_notes < 0 or overview_notes < 0 or install_notes > overview_notes:
        errors.append(
            "release notes must put install/update instructions before the release overview"
        )

    required_targets = (
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        "x86_64-unknown-linux-musl",
        "aarch64-unknown-linux-musl",
    )
    for target in required_targets:
        if target not in release:
            errors.append(f"release matrix no longer declares {target}")

    desktop_targets = (
        "target: x86_64-unknown-linux-gnu",
        "target: aarch64-unknown-linux-gnu",
        "target: x86_64-unknown-linux-musl",
        "target: aarch64-unknown-linux-musl",
        "kind: gnu",
        "kind: musl",
        "ghcr.io/void-linux/void-musl-full:20260801r1",
        "libwebkit2gtk41-devel",
        "rustup-init",
        "runner: ubuntu-22.04-arm",
        "runner: ubuntu-22.04",
        "GitRun-Desktop-$VERSION-linux-$DESKTOP_ARCH-deb.deb",
        "GitRun-Desktop-$VERSION-linux-$DESKTOP_ARCH-rpm.rpm",
        "GitRun-Desktop-$VERSION-linux-$DESKTOP_ARCH-archlinux.pkg.tar.zst",
        "GitRun-Desktop-$VERSION-linux-$DESKTOP_ARCH-musl-apk.apk",
        'if [ "$DESKTOP_ARCH" = "x86_64" ]',
        "Alpine ARM64 Desktop APK must not be published",
        "GitRun-Desktop-$VERSION-linux-$DESKTOP_ARCH-musl-xbps.xbps",
        'desktop_package_formats:["deb","rpm","archlinux","appimage","apk","xbps"],desktop_package_arches:{apk:["x86_64"],xbps:["x86_64","aarch64"]}',
        'depends: ["(webkit2gtk4.1 or libwebkit2gtk-4_1-0)", polkit]',
        "grep -Fq libwebkit2gtk-4_1-0",
    )
    for target in desktop_targets:
        if target not in release:
            errors.append(f"Desktop release matrix is missing {target}")

    # Desktop GNU and musl targets are one matrix per lifecycle stage. Keep
    # the four target variants together while preserving distro-specific steps.
    build_job = release.split("  build-dashboard:\n", 1)[1].split("  collect:\n", 1)[0]
    package_job = release.split("  package-dashboard:\n", 1)[1].split(
        "  migration-package:\n", 1
    )[0]
    for legacy_job in ("build-dashboard-musl:", "package-dashboard-musl:"):
        if legacy_job in release:
            errors.append(
                f"Desktop matrix must not be split into the legacy job {legacy_job}"
            )
    for target in required_targets:
        if f"target: {target}" not in build_job:
            errors.append(f"Unified Desktop build matrix is missing {target}")
        if f"target: {target}" not in package_job:
            errors.append(f"Unified Desktop package matrix is missing {target}")
    if "kind: gnu" not in build_job or "kind: musl" not in build_job:
        errors.append(
            "Unified Desktop build matrix must retain GNU and musl build paths"
        )
    if "kind: gnu" not in package_job or "kind: musl" not in package_job:
        errors.append(
            "Unified Desktop package matrix must retain GNU and musl package paths"
        )
    native_package_contracts = (
        "package-server:\n    name: Package Server target matrix\n    needs: [prepare, collect]\n    runs-on: ${{ matrix.runner }}",
        "package-dashboard:\n    name: Package independent Desktop",
        "kind: gnu",
        "kind: musl",
        "runs-on: ${{ matrix.runner }}",
        "xbps_static_arch: aarch64",
        "XBPS_STATIC_ARCH: ${{ matrix.xbps_static_arch }}",
        "xbps-static-latest.${XBPS_STATIC_ARCH}-musl.tar.xz",
        '-D "musl libwebkit2gtk41 polkit"',
        'aarch64-unknown-linux-gnu) arch=arm64; formats="deb rpm archlinux"',
        '"GitRun-Server-$VERSION-linux-aarch64-arch.pkg.tar.zst"',
    )
    for contract in native_package_contracts:
        if contract not in release:
            errors.append(f"Native package matrix is missing {contract}")
    if "xbps-static-latest.x86_64-musl.tar.xz" in release:
        errors.append(
            "XBPS packaging must not hardcode the x86_64 static tool for ARM64 jobs"
        )
    if "pattern: dashboard-package-*" not in release:
        errors.append(
            "Desktop package collection must merge every target-specific package artifact"
        )

    if 'xbps_stage="$RUNNER_TEMP/xbps-stage"' not in release:
        errors.append("XBPS must use a dedicated init-neutral staging directory")
    if 'cp -a "$stage" "$xbps_stage"' not in release:
        errors.append("XBPS staging must be copied from the neutral Server stage")
    xbps_block = release.split('xbps_root="$RUNNER_TEMP/xbps"', 1)
    if len(xbps_block) != 2:
        errors.append("could not locate the XBPS packaging block")
    else:
        block = xbps_block[1].split("Upload immutable target packages", 1)[0]
        if '"$xbps_create"' not in block or '"$xbps_stage"' not in block:
            errors.append("XBPS archive creation must consume the init-neutral stage")
        if '"$xbps_create"' in block and '"$package_stage"' in block:
            errors.append(
                "XBPS archive must not consume the systemd-enabled package stage"
            )


def check_native_init_package_resources(errors: list[str]) -> None:
    """Validate the packaged OpenRC/runit files as executable service contracts."""
    release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
    resources = (ROOT / "crates/gitrun-setup/src/resources.rs").read_text(
        encoding="utf-8"
    )
    setup = (ROOT / "crates/gitrun-setup/src/lib.rs").read_text(encoding="utf-8")

    expected = {
        "packaging/gitrun-service": (
            "GITHUB_TOKEN|GITRUN_*",
            "/usr/bin/gitrun",
            'exec "$executable" "$@"',
        ),
        "packaging/openrc/gitrun": (
            "#!/sbin/openrc-run",
            'command_args_foreground="scheduler"',
            "supervisor=supervise-daemon",
            "respawn_delay=5",
            "mkdir -p /var/log/gitrun",
            "need net docker",
        ),
        "packaging/openrc/gitrun-gsr": (
            "#!/sbin/openrc-run",
            'command_args_foreground="gsr-watchdog"',
            "supervisor=supervise-daemon",
            "respawn_delay=5",
            "mkdir -p /var/log/gitrun",
            "need gitrun",
        ),
        "packaging/runit/gitrun/run": ("#!/bin/sh", "gitrun-service scheduler"),
        "packaging/runit/gitrun/log/run": (
            "#!/bin/sh",
            "svlogd -tt /var/log/gitrun/gitrun",
        ),
        "packaging/runit/gitrun-gsr/run": ("#!/bin/sh", "gitrun-service gsr-watchdog"),
        "packaging/runit/gitrun-gsr/log/run": (
            "#!/bin/sh",
            "svlogd -tt /var/log/gitrun/gitrun-gsr",
        ),
        "packaging/apk-pre-remove": ("rc-service", "rc-update del"),
        "packaging/apk-pre-upgrade": (
            "control-manager-pre-upgrade-v1",
            "legacy",
            "enabled",
            "disabled",
        ),
        "packaging/apk-post-upgrade": ("rc-service", "restart"),
        "packaging/xbps/INSTALL": (
            "${1:-}",
            "sv -w 15 down",
            "sv -w 30 up",
            "${4:-no}",
            "control-manager-pre-upgrade-v1",
        ),
        "packaging/xbps/REMOVE": ("${1:-}", "sv down", "${4:-no}"),
        "packaging/gitrun-migration-prerm": (
            "in-favour",
            "gitrun-server",
            "systemctl disable --now",
        ),
    }
    launcher = read_text(ROOT / "packaging/gitrun-service") or ""
    if "gitrun-recovery" in launcher:
        errors.append(
            "native service launcher must not invoke the separate Recovery application"
        )

    for relative, markers in expected.items():
        path = ROOT / relative
        source = read_text(path)
        mode = subprocess.run(
            ["git", "ls-files", "--stage", "--", relative],
            cwd=ROOT,
            check=False,
            capture_output=True,
            text=True,
        )
        if mode.returncode or not mode.stdout.startswith("100755 "):
            errors.append(f"{relative} must be tracked with executable mode 100755")
        if source is None:
            errors.append(f"missing native init resource: {relative}")
            continue
        for marker in markers:
            # Shell case patterns permit formatting whitespace around the
            # alternation operator. Validate this contract as shell syntax,
            # not as one byte-for-byte spelling.
            if (
                relative == "packaging/gitrun-service"
                and marker == "GITHUB_TOKEN|GITRUN_*"
            ):
                present = (
                    re.search(r"(?m)^\s*GITHUB_TOKEN\s*\|\s*GITRUN_\*\s*\)", source)
                    is not None
                )
            else:
                present = marker in source
            if not present:
                errors.append(
                    f"{relative} is missing required contract marker: {marker}"
                )
        syntax = subprocess.run(
            ["sh", "-n", str(path)], check=False, capture_output=True, text=True
        )
        if syntax.returncode:
            errors.append(
                f"{relative} failed shell syntax validation: {syntax.stderr.strip()}"
            )

    resource_markers = (
        'include_str!("../../../packaging/gitrun-service")',
        'include_str!("../../../packaging/openrc/gitrun")',
        'include_str!("../../../packaging/openrc/gitrun-gsr")',
        'include_str!("../../../packaging/runit/gitrun/run")',
        'include_str!("../../../packaging/runit/gitrun/log/run")',
        'include_str!("../../../packaging/runit/gitrun-gsr/run")',
        'include_str!("../../../packaging/runit/gitrun-gsr/log/run")',
    )
    for marker in resource_markers:
        if marker not in resources:
            errors.append(
                f"setup resources are not sourced from the packaged file: {marker}"
            )

    for marker in (
        "resources::GITRUN_SERVICE",
        "resources::OPENRC_GITRUN",
        "resources::OPENRC_GITRUN_GSR",
        "resources::RUNIT_GITRUN_RUN",
        "resources::RUNIT_GITRUN_LOG_RUN",
        "resources::RUNIT_GITRUN_GSR_RUN",
        "resources::RUNIT_GITRUN_GSR_LOG_RUN",
        'Path::new("/etc/init.d/gitrun")',
        'Path::new("/etc/sv").join(service)',
        'Path::new("/var/service")',
    ):
        if marker not in setup:
            errors.append(
                f"setup lifecycle is missing packaged native-init contract: {marker}"
            )

    workflow_markers = (
        'install -m 0755 packaging/gitrun-service "$package_stage/usr/libexec/gitrun/gitrun-service"',
        'install -m 0755 packaging/openrc/gitrun "$package_stage/etc/init.d/gitrun"',
        'install -m 0755 packaging/openrc/gitrun-gsr "$package_stage/etc/init.d/gitrun-gsr"',
        "usr/libexec/gitrun/gitrun-service",
        "etc/init.d/gitrun etc/init.d/gitrun-gsr",
        "preremove: packaging/apk-pre-remove",
        "postupgrade: packaging/apk-post-upgrade",
        ".pre-deinstall$",
        ".post-upgrade$",
        'install -m 0755 packaging/xbps/INSTALL "$xbps_stage/INSTALL"',
        'install -m 0755 packaging/xbps/REMOVE "$xbps_stage/REMOVE"',
        "python3 scripts/ci/build-xbps-server-package.py",
        'install -m 0755 packaging/runit/gitrun/run "$xbps_stage/etc/sv/gitrun/run"',
        'install -m 0755 packaging/runit/gitrun/log/run "$xbps_stage/etc/sv/gitrun/log/run"',
        'install -m 0755 packaging/runit/gitrun-gsr/run "$xbps_stage/etc/sv/gitrun-gsr/run"',
        'install -m 0755 packaging/runit/gitrun-gsr/log/run "$xbps_stage/etc/sv/gitrun-gsr/log/run"',
        'install -m 0755 packaging/gitrun-migration-prerm "$root/DEBIAN/prerm"',
        'test ! -s "$mock_log"',
        "grep -Fq 'disable --now gitrun-gsr.service gitrun.service' \"$mock_log\"",
    )
    for marker in workflow_markers:
        if marker not in release:
            errors.append(
                f"release packaging is missing native-init integration: {marker}"
            )

    xbps_builder = read_text(ROOT / "scripts/ci/build-xbps-server-package.py") or ""
    xbps_builder_markers = (
        '["tar", "-xOf", str(archive), "./INSTALL"]',
        '["tar", "-xOf", str(archive), "./REMOVE"]',
        '"./INSTALL"',
        '"./REMOVE"',
        '"-R"',
        '"sv -w 15 down"',
        '"sv -w 30 up"',
        '"sv down"',
        "REQUIRED_ARCHIVE_PATHS",
        "args.rindex",
        '["tar", "-tf", str(archive)]',
        'path.startswith("./etc/systemd/")',
        'path.startswith("./usr/lib/systemd/")',
    )
    for marker in xbps_builder_markers:
        if marker not in xbps_builder:
            errors.append(
                f"XBPS package certification helper is missing lifecycle contract: {marker}"
            )

    nfpm_marker = 'cat > "$RUNNER_TEMP/nfpm.yaml" <<NFPM'
    nfpm_source = (
        release.split(nfpm_marker, 1)[1].split("\n          NFPM", 1)[0]
        if nfpm_marker in release
        and "\n          NFPM" in release.split(nfpm_marker, 1)[1]
        else ""
    )
    nfpm_config = re.sub(r"(?m)^ {10}", "", nfpm_source)
    apk_section = re.search(r"(?ms)^apk:\n(.*?)(?=^[^ \t]|\Z)", nfpm_config)
    apk_section_text = apk_section.group(0) if apk_section else ""
    if not (
        re.search(r"(?m)^  scripts:$", apk_section_text)
        and re.search(
            r"(?m)^    preupgrade: packaging/apk-pre-upgrade$",
            apk_section_text,
        )
        and re.search(
            r"(?m)^    postupgrade: packaging/apk-post-upgrade$",
            apk_section_text,
        )
    ):
        errors.append(
            "APK post-upgrade hook must use the dedicated top-level APK scripts section"
        )

    overrides = re.search(r"(?ms)^overrides:\n(.*)\Z", nfpm_config)
    apk_override = (
        re.search(r"(?ms)^  apk:\n(.*?)(?=^  [A-Za-z0-9_-]+:|\Z)", overrides.group(1))
        if overrides
        else None
    )
    if not apk_override or not re.search(
        r"(?m)^    depends: \[musl\]$", apk_override.group(0)
    ):
        errors.append("APK musl dependency must remain under overrides.apk")
    if apk_override and "scripts:" in apk_override.group(0):
        errors.append("APK lifecycle scripts must not be nested under overrides.apk")
    if apk_override and "preremove:" in apk_override.group(0):
        errors.append(
            "nFPM APK overrides must not contain a preremove hook; use the generic preremove hook"
        )

    if "init-neutral" in release:
        errors.append("native APK/XBPS packages must not be described as init-neutral")


def check_portable_privilege_helpers(errors: list[str]) -> None:
    cli = (ROOT / "crates/gitrun-cli/src/main.rs").read_text(encoding="utf-8")
    updater = (ROOT / "crates/gitrun-updater/src/lib.rs").read_text(encoding="utf-8")
    if (
        "run_privileged_cli_action(" not in cli
        or "trusted_privilege_command()" not in cli
    ):
        errors.append(
            "CLI uninstall/reinstall must use the trusted platform privilege helper directly"
        )
    if "run_embedded_privileged_helper(" in cli:
        errors.append(
            "CLI must not execute user-owned temporary scripts with elevated privileges"
        )
    if "trusted_privilege_escalation_binary()" not in updater:
        errors.append(
            "updater dependency installation must support the platform privilege helper"
        )

    for relative in ("scripts/uninstall.sh", "scripts/reinstall-latest.sh"):
        source = read_text(ROOT / relative)
        if source is None:
            errors.append(f"missing portable privilege script: {relative}")
            continue
        if not source.startswith("#!/bin/sh"):
            errors.append(f"{relative} must use the POSIX shell")
        if "[[ " in source or "(( " in source or "bash" in source:
            errors.append(f"{relative} contains Bash-only syntax")
        if "trusted_helper" not in source or "/usr/bin/doas" not in source:
            errors.append(
                f"{relative} must validate and support doas as a privilege helper"
            )
        syntax = subprocess.run(
            ["sh", "-n", str(ROOT / relative)],
            check=False,
            capture_output=True,
            text=True,
        )
        if syntax.returncode:
            errors.append(
                f"{relative} failed POSIX shell syntax validation: {syntax.stderr.strip()}"
            )


def check_dashboard_service_manager_contract(errors: list[str]) -> None:
    backend = (ROOT / "crates/gitrun-management/src/backend.rs").read_text(
        encoding="utf-8"
    )
    control = (ROOT / "crates/gitrun-management/src/control_manager.rs").read_text(
        encoding="utf-8"
    )
    platform = (ROOT / "crates/gitrun-platform/src/lib.rs").read_text(encoding="utf-8")
    required_backend = (
        "gitrun_platform::detect_service_manager()",
        "gitrun_platform::service_command(",
        "gitrun_platform::service_is_installed(",
        "gitrun_platform::ManagedService::Scheduler",
        "gitrun_platform::ManagedService::Gsr",
    )
    missing = [item for item in required_backend if item not in backend]
    required_platform = (
        "ServiceManager::Systemd",
        "ServiceManager::OpenRc",
        "ServiceManager::Runit",
    )
    missing.extend(item for item in required_platform if item not in platform)
    if missing:
        errors.append(
            "Dashboard service operations are missing native init-system routing: "
            + ", ".join(missing)
        )
    if (
        "pkexec_path()" not in backend
        or "gitrun_platform::trusted_privilege_escalation_binary" not in backend
    ):
        errors.append(
            "Dashboard service controls must retain a trusted pkexec/sudo/doas privilege fallback"
        )
    if (
        'PathBuf::from("/usr/bin/systemctl")' in backend
        or 'PathBuf::from("/bin/systemctl")' in backend
    ):
        errors.append(
            "Dashboard service controls must not hardcode systemctl executable paths"
        )
    if (
        "detect_service_manager()" not in control
        or "ManagedService::ControlManager" not in control
        or "service_is_installed(" not in control
    ):
        errors.append(
            "Control Manager IPC must use the active manager's trusted service definition"
        )


def check_setup_native_lifecycle_contract(errors: list[str]) -> None:
    setup = (ROOT / "crates/gitrun-setup/src/lib.rs").read_text(encoding="utf-8")
    required = (
        "current_package_manager()",
        "package_install_spec(",
        "docker_packages(",
        "buildx_packages(",
        "package_remove_spec(",
        "package_is_registered(",
        "install_gitrun_service_definitions(",
        "start_gitrun_services()",
        "stop_gitrun_services()",
        "trusted_service_manager_binary(manager)",
        "gitrun_platform::PackageManager::Apt",
        "gitrun_platform::PackageManager::Dnf",
        "gitrun_platform::PackageManager::Zypper",
        "gitrun_platform::PackageManager::Pacman",
        "gitrun_platform::PackageManager::Apk",
        "gitrun_platform::PackageManager::Xbps",
        "gitrun_platform::PackageManager::Emerge",
        "docker_packages(manager: gitrun_platform::PackageManager)",
        "buildx_packages(manager: gitrun_platform::PackageManager)",
        'PackageManager::Dnf => &["moby-engine", "docker-compose"]',
        "ServiceManager::Systemd",
        "ServiceManager::OpenRc",
        "ServiceManager::Runit",
    )
    missing = [item for item in required if item not in setup]
    if missing:
        errors.append(
            "Setup must use native package/service manager lifecycle operations; "
            "missing: " + ", ".join(missing)
        )
    if 'Command::new("/usr/bin/apt-get").args(["install"' in setup:
        errors.append(
            "Docker bootstrap must not invoke apt-get outside the Apt package-manager branch"
        )
    if '"-Syu"' in setup:
        errors.append("Docker bootstrap must not trigger a full Arch system upgrade")

    install_services = setup.split("fn install_gitrun_service_definitions", 1)[1].split(
        "fn start_gitrun_service", 1
    )[0]
    start_services = setup.split("fn start_gitrun_services", 1)[1].split(
        "fn stop_gitrun_services", 1
    )[0]
    if "ensure_runit_service_link(service)" in install_services:
        errors.append(
            "runit service links must not be enabled while setup is still writing configuration"
        )
    single_start = setup.split("fn start_gitrun_service", 1)[1].split(
        "fn start_gitrun_services", 1
    )[0]
    if "ensure_runit_service_link(service)" not in single_start:
        errors.append(
            "runit service links must be created by the shared service-start helper"
        )
    if "start_gitrun_service(manager, &program, service" not in start_services:
        errors.append("bootstrap must use the shared single-service start helper")
    if "prepare_system_directories(owner_uid)" not in setup:
        errors.append(
            "bootstrap must use the shared persistent-directory preparation helper"
        )


def check_updater_native_package_contract(errors: list[str]) -> None:
    updater = (ROOT / "crates/gitrun-updater/src/lib.rs").read_text(encoding="utf-8")
    required = (
        "current_linux_package_manager()",
        "linux_dependency_packages(",
        "run_linux_package_command(",
        "P::Apt",
        "P::Dnf",
        "P::Zypper",
        "P::Pacman",
        "P::Apk",
        "P::Xbps",
        "P::Emerge",
        '(P::Dnf, "Docker") => &["moby-engine", "docker-compose", "docker-buildx"][..]',
    )
    missing = [item for item in required if item not in updater]
    if missing:
        errors.append(
            "Dependency updates must use native Linux package managers; missing: "
            + ", ".join(missing)
        )
    if '"-Syu"' in updater:
        errors.append("Dependency updates must not trigger a full Arch system upgrade")


def check_recovery_service_manager_contract(errors: list[str]) -> None:
    recovery = (ROOT / "crates/gitrun-recovery/src/json_recovery.rs").read_text(
        encoding="utf-8"
    )
    required = (
        "main_library_restore_mode",
        "ServiceManager::Systemd",
        "ServiceManager::OpenRc",
        "ServiceManager::Runit",
        "MainLibraryRestoreMode::DirectRoot",
        "run_json_recovery_root_action(action.as_str())",
    )
    missing = [item for item in required if item not in recovery]
    if missing:
        errors.append(
            "Main Library restore must route systemd, OpenRC, and runit explicitly; "
            "missing: " + ", ".join(missing)
        )

    recovery_service = (ROOT / "crates/gitrun-recovery/src/lib.rs").read_text(
        encoding="utf-8"
    )
    setup_service = (ROOT / "crates/gitrun-setup/src/lib.rs").read_text(
        encoding="utf-8"
    )
    service_markers = (
        "ManagedService::ControlManager",
        "ServiceManager::Systemd",
        "ServiceManager::OpenRc",
        "ServiceManager::Runit",
        "installed_service_resource_matches",
        "expected_native_service_resources(manager, &binary)",
        "ensure_control_manager_service_with_binary",
    )
    missing = [item for item in service_markers if item not in recovery_service]
    missing.extend(
        item
        for item in (
            "resources::OPENRC_GITRUN_CONTROL",
            "resources::RUNIT_GITRUN_CONTROL_RUN",
        )
        if item not in setup_service
    )
    if missing:
        errors.append(
            "Recovery service validation/repair must cover all native managers; "
            "missing: " + ", ".join(missing)
        )


def strip_rust_comments(source: str) -> str:
    """Remove Rust comments without deleting text inside normal/raw strings."""
    chars = list(source)
    index = 0
    length = len(chars)

    def starts(value: str, at: int) -> bool:
        return "".join(chars[at : at + len(value)]) == value

    def blank(start: int, end: int) -> None:
        for position in range(start, end):
            if chars[position] not in "\r\n":
                chars[position] = " "

    while index < length:
        raw_start = index + 1 if starts("br", index) else index
        if raw_start < length and chars[raw_start] == "r":
            cursor = raw_start + 1
            while cursor < length and chars[cursor] == "#":
                cursor += 1
            if cursor < length and chars[cursor] == '"':
                hashes = cursor - raw_start - 1
                closing = '"' + "#" * hashes
                end = cursor + 1
                while end < length and not starts(closing, end):
                    end += 1
                index = min(length, end + len(closing))
                continue

        if chars[index] == '"':
            index += 1
            while index < length:
                if chars[index] == "\\":
                    index += 2
                elif chars[index] == '"':
                    index += 1
                    break
                else:
                    index += 1
            continue

        if chars[index] == "'":
            cursor = index + 1
            if cursor < length and chars[cursor] == "\\":
                cursor += 2
            else:
                cursor += 1
            if cursor < length and chars[cursor] == "'":
                index = cursor + 1
                continue

        if starts("//", index):
            end = index + 2
            while end < length and chars[end] not in "\r\n":
                end += 1
            blank(index, end)
            index = end
            continue

        if starts("/*", index):
            start = index
            index += 2
            depth = 1
            while index < length and depth:
                if starts("/*", index):
                    depth += 1
                    index += 2
                elif starts("*/", index):
                    depth -= 1
                    index += 2
                else:
                    index += 1
            blank(start, index)
            continue

        index += 1

    return "".join(chars)


def check_rust_comment_stripper(errors: list[str]) -> None:
    probe = (
        'let line = "// apt-get"; // dpkg\n'
        'let raw = r#"// systemctl"#; /* systemd-run */\n'
        'let nested = r###"/* dnf */"###; // pacman\n'
    )
    stripped = strip_rust_comments(probe)
    for retained in ("apt-get", "systemctl", "dnf"):
        if retained not in stripped:
            errors.append(
                f"Rust comment scanner removed string literal content: {retained}"
            )
    for removed in ("dpkg", "systemd-run", "pacman"):
        if removed in stripped:
            errors.append(f"Rust comment scanner retained comment content: {removed}")


def check_platform_support_contract(errors: list[str]) -> None:
    platform = read_text(ROOT / "docs/PLATFORM_SUPPORT.md") or ""
    required = (
        "Windows is unsupported in every role",
        "Runner containers are created only on the local Linux Docker daemon",
        "VM-backed runner routing is not supported",
        "Runner-home storage defaults to bounded tmpfs, which is currently the only accepted backend.",
        "XFS project-quota and Btrfs qgroup-backed runner homes are disabled until their runtime enforcement is protected against changes from inside the runner container.",
        "Btrfs qgroup-backed runner homes are currently rejected",
        "The privileged Control Manager is available on all three supported service managers.",
        "runner_home_storage_status",
    )
    for marker in required:
        if marker not in platform:
            errors.append(
                f"docs/PLATFORM_SUPPORT.md is missing platform contract marker: {marker}"
            )

    forbidden = (
        "Windows runner workloads are supported",
        "Windows management clients are supported",
        "route selected workloads to virtual machines",
    )
    for marker in forbidden:
        if marker in platform:
            errors.append(
                f"docs/PLATFORM_SUPPORT.md contains an unsupported platform claim: {marker}"
            )

    readme = read_text(ROOT / "README.md") or ""
    if "GITRUN_RUNNER_WINDOWS_HYPERV_ISOLATION" in readme:
        errors.append("README.md must not advertise Windows runner configuration")
    if (
        "Route Windows workloads" in readme
        or "VM-backed workflows additionally require" in readme
    ):
        errors.append(
            "README.md must not advertise unsupported Windows or VM-backed runner workloads"
        )

    logic_containers = (
        read_text(ROOT / "crates/gitrun-scheduler/src/logic_containers.rs") or ""
    )
    if "remote VM runner routing is unsupported" not in logic_containers:
        errors.append(
            "Logic Containers must reject remote VM runner routing explicitly"
        )


def main() -> int:
    errors: list[str] = []
    known: list[str] = []
    conditional: list[str] = []
    files = tracked_files()
    check_rust_comment_stripper(errors)

    for relative in files:
        path = Path(relative)
        if path.suffix not in SCANNED_SUFFIXES and path.name != "Dockerfile":
            continue
        if relative in FILE_ALLOWLIST or relative.startswith(PREFIX_ALLOWLIST):
            continue
        content = read_text(ROOT / path)
        if content is None:
            continue

        # A platform command mentioned only in a Rust source comment is not
        # an executable runtime dependency. Other formats are left untouched.
        # Strip comments only from Rust with a lexer that preserves string
        # literals. Other scanned formats may execute lines beginning with //.
        executable_content = (
            strip_rust_comments(content) if path.suffix == ".rs" else content
        )
        counts = {
            name: len(pattern.findall(executable_content))
            for name, pattern in PATTERNS.items()
        }
        counts = {name: count for name, count in counts.items() if count}
        if not counts:
            continue

        if relative in CONDITIONAL_RUNTIME_ALLOWLIST:
            contract = CONDITIONAL_RUNTIME_ALLOWLIST[relative]
            limits = {
                key: value for key, value in contract.items() if key != "description"
            }
            for name, count in counts.items():
                limit = limits.get(name, 0)
                if count != limit:
                    errors.append(
                        f"{relative}: conditional integration {name} count changed "
                        f"from the reviewed contract ({limit} -> {count})"
                    )
            conditional.append(
                f"- `{relative}`: {contract['description']} "
                f"({', '.join(f'{name}={count}' for name, count in counts.items())})"
            )
            continue

        if relative in RUNTIME_BASELINE:
            limits = RUNTIME_BASELINE[relative]
            for name, count in counts.items():
                limit = limits.get(name, 0)
                if count > limit:
                    errors.append(
                        f"{relative}: {name} occurrences grew from the reviewed baseline "
                        f"({limit} -> {count})"
                    )
            remaining = ", ".join(f"{name}={count}" for name, count in counts.items())
            known.append(f"- `{relative}`: {remaining}")
            continue

        if relative in CONTEXT_ALLOWLIST:
            known.append(f"- `{relative}`: {CONTEXT_ALLOWLIST[relative]}")
            continue

        errors.append(
            f"{relative}: unclassified platform-specific command/path occurrence(s): "
            + ", ".join(f"{name}={count}" for name, count in counts.items())
        )

    check_platform_catalog(errors)
    check_platform_support_contract(errors)
    check_release_package_boundaries(errors)
    check_native_init_package_resources(errors)
    check_dashboard_service_manager_contract(errors)
    check_portable_privilege_helpers(errors)
    check_setup_native_lifecycle_contract(errors)
    check_updater_native_package_contract(errors)
    check_recovery_service_manager_contract(errors)

    summary = [
        "# Multi-distro contract audit",
        "",
        "The release package matrix and platform detection catalog are checked on every run.",
        "",
        "## Explicitly scoped platform-specific contexts",
        "",
        "- Debian-based Dockerfiles are intentional container build environments.",
        "- GitHub workflow package-manager commands provision the CI runner, not the installed product.",
        "- DEB maintainer hooks are package-format-specific.",
        "- The runner API package-install operation executes inside the pinned Debian runner image.",
        "",
        "## Conditional host-runtime integrations",
        "",
        "These references are intentionally limited to a service-manager-specific branch and are not classified as migration debt.",
        "",
        *(conditional or ["- No conditional host-runtime integrations found."]),
        "",
        "## Known host-runtime migration debt",
        "",
        "These reviewed legacy references remain and must be migrated to the shared platform layer. "
        "This guard prevents their spread; it does not certify every package lifecycle, updater, recovery or runner workload across all targets.",
        "",
        *(known or ["- No known direct platform-specific references found."]),
        "",
    ]
    summary_text = "\n".join(summary)
    summary_path = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary_path:
        with open(summary_path, "a", encoding="utf-8") as stream:
            stream.write(summary_text)

    print(summary_text)
    if errors:
        print("Multi-distro contract violations:", file=sys.stderr)
        for error in errors:
            print(f"- {error}", file=sys.stderr)
        return 1
    print(
        "Multi-distro contract audit: PASS (conditional integrations and known runtime debt are reported separately)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
