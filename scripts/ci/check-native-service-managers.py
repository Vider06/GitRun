#!/usr/bin/env python3
"""Static and shell-level contracts for native Linux service managers.

This check validates the shared service contract across systemd, OpenRC
(Alpine) and runit (Void), their setup integration, and release-package wiring.
It does not replace distro-native lifecycle tests on real hosts.
"""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

SHELL_FILES = (
    "packaging/gitrun-service",
    "packaging/openrc/gitrun",
    "packaging/openrc/gitrun-gsr",
    "packaging/openrc/gitrun-control",
    "packaging/runit/gitrun-control/run",
    "packaging/runit/gitrun-control/log/run",
    "packaging/runit/gitrun/run",
    "packaging/runit/gitrun/log/run",
    "packaging/runit/gitrun-gsr/run",
    "packaging/runit/gitrun-gsr/log/run",
    "packaging/apk-pre-upgrade",
    "packaging/apk-post-upgrade",
    "packaging/apk-pre-remove",
    "packaging/xbps/INSTALL",
    "packaging/xbps/REMOVE",
)

REQUIRED = {
    "packaging/openrc/gitrun": (
        "#!/sbin/openrc-run",
        "supervisor=supervise-daemon",
        'command_args_foreground="scheduler"',
        "respawn_delay=",
        "output_log=",
        "start_pre()",
        "need net docker",
    ),
    "packaging/openrc/gitrun-gsr": (
        "#!/sbin/openrc-run",
        "supervisor=supervise-daemon",
        'command_args_foreground="gsr-watchdog"',
        "respawn_delay=",
        "output_log=",
        "start_pre()",
        "need gitrun",
    ),
    "packaging/openrc/gitrun-control": (
        "#!/sbin/openrc-run",
        'command_args_foreground="control-manager"',
        'command_user="root:gitrun-control"',
        "supervisor=supervise-daemon",
        "if [ -L /run/gitrun-control ]",
        "checkpath --directory --owner root:gitrun-control --mode 2750 /run/gitrun-control",
        "before gitrun gitrun-gsr",
    ),
    "packaging/runit/gitrun-control/run": (
        "exec 2>&1",
        "chpst -u root:gitrun-control",
        "/run/gitrun-control",
        "chmod 2750",
        "control-manager",
    ),
    "packaging/runit/gitrun-control/log/run": (
        "exec svlogd",
        "/var/log/gitrun/gitrun-control",
    ),
    "packaging/runit/gitrun/run": (
        "exec /usr/libexec/gitrun/gitrun-service scheduler",
    ),
    "packaging/runit/gitrun-gsr/run": (
        "exec /usr/libexec/gitrun/gitrun-service gsr-watchdog",
    ),
    "packaging/runit/gitrun/log/run": ("exec svlogd", "/var/log/gitrun/gitrun"),
    "packaging/runit/gitrun-gsr/log/run": ("exec svlogd", "/var/log/gitrun/gitrun-gsr"),
    "packaging/apk-pre-upgrade": (
        "control-manager-pre-upgrade-v1",
        "legacy",
        "enabled",
        "disabled",
    ),
    "packaging/apk-post-upgrade": (
        "rc-service",
        "status",
        "restart",
    ),
    "packaging/apk-pre-remove": (
        "rc-service",
        "stop",
        "rc-update del",
    ),
    "packaging/xbps/INSTALL": (
        '"${1:-}"',
        '"${4:-no}"',
        "control-manager-pre-upgrade-v1",
        'status="$(sv status "$path" 2>&1 || true)"',
        '"run: "*)',
        "sv -w 15 down",
        "sv -w 30 up",
    ),
    "packaging/xbps/REMOVE": (
        '"${1:-}"',
        '"${4:-no}"',
        "sv down",
        '"/etc/sv/$service"',
    ),
    "packaging/gitrun-service": (
        "/etc/gitrun/gitrun.env",
        "GITHUB_TOKEN | GITRUN_*",
        'exec "$executable"',
    ),
}


def fail(message: str, errors: list[str]) -> None:
    errors.append(message)


def read(relative: str, errors: list[str]) -> str:
    path = ROOT / relative
    try:
        return path.read_text(encoding="utf-8")
    except OSError as exc:
        fail(f"{relative}: cannot read ({exc})", errors)
        return ""


def main() -> int:
    errors: list[str] = []
    for relative in SHELL_FILES:
        path = ROOT / relative
        if not path.is_file():
            fail(f"missing service-manager resource: {relative}", errors)
            continue
        result = subprocess.run(
            ["sh", "-n", str(path)],
            cwd=ROOT,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )
        if result.returncode:
            fail(f"{relative}: shell syntax failed: {result.stderr.strip()}", errors)
        mode = subprocess.run(
            ["git", "ls-files", "--stage", "--", relative],
            cwd=ROOT,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )
        if mode.returncode or not mode.stdout.strip():
            fail(f"{relative}: file is not tracked by git", errors)
        elif not mode.stdout.split()[0].endswith("100755"):
            fail(f"{relative}: expected executable git mode 100755", errors)

    for relative, markers in REQUIRED.items():
        content = read(relative, errors)
        for marker in markers:
            if marker not in content:
                fail(f"{relative}: missing lifecycle marker {marker!r}", errors)

    resources = read("crates/gitrun-setup/src/resources.rs", errors)
    for symbol, path in (
        ("GITRUN_SERVICE", "packaging/gitrun-service"),
        ("OPENRC_GITRUN", "packaging/openrc/gitrun"),
        ("OPENRC_GITRUN_GSR", "packaging/openrc/gitrun-gsr"),
        ("OPENRC_GITRUN_CONTROL", "packaging/openrc/gitrun-control"),
        ("RUNIT_GITRUN_CONTROL_RUN", "packaging/runit/gitrun-control/run"),
        ("RUNIT_GITRUN_CONTROL_LOG_RUN", "packaging/runit/gitrun-control/log/run"),
        ("RUNIT_GITRUN_RUN", "packaging/runit/gitrun/run"),
        ("RUNIT_GITRUN_LOG_RUN", "packaging/runit/gitrun/log/run"),
        ("RUNIT_GITRUN_GSR_RUN", "packaging/runit/gitrun-gsr/run"),
        ("RUNIT_GITRUN_GSR_LOG_RUN", "packaging/runit/gitrun-gsr/log/run"),
    ):
        if f"const {symbol}" not in resources or path not in resources:
            fail(f"resources.rs: {symbol} must include {path}", errors)

    setup = read("crates/gitrun-setup/src/lib.rs", errors)
    for symbol in (
        "resources::GITRUN_SERVICE",
        "resources::OPENRC_GITRUN",
        "resources::OPENRC_GITRUN_GSR",
        "resources::OPENRC_GITRUN_CONTROL",
        "resources::RUNIT_GITRUN_CONTROL_RUN",
        "resources::RUNIT_GITRUN_CONTROL_LOG_RUN",
        "resources::RUNIT_GITRUN_RUN",
        "resources::RUNIT_GITRUN_LOG_RUN",
        "resources::RUNIT_GITRUN_GSR_RUN",
        "resources::RUNIT_GITRUN_GSR_LOG_RUN",
    ):
        if symbol not in setup:
            fail(f"gitrun-setup must install shared resource {symbol}", errors)
    install_block = setup.split("fn install_gitrun_service_definitions", 1)
    start_block = setup.split("fn start_gitrun_services", 1)
    if len(install_block) != 2 or len(start_block) != 2:
        fail("gitrun-setup service install/start functions are missing", errors)
    else:
        install_body = install_block[1].split("fn start_gitrun_service", 1)[0]
        start_body = start_block[1].split("fn stop_gitrun_services", 1)[0]
        if "ensure_runit_service_link(service)" in install_body:
            fail(
                "runit links must not be enabled while setup is still writing resources",
                errors,
            )
        single_start = setup.split("fn start_gitrun_service", 1)[1].split(
            "fn start_gitrun_services", 1
        )[0]
        if "ensure_runit_service_link(service)" not in single_start:
            fail(
                "runit links must be created by the shared service-start helper", errors
            )
        if "start_gitrun_service(manager, &program, service" not in start_body:
            fail("bootstrap must use the shared single-service start helper", errors)
        if "prepare_system_directories(owner_uid)" not in setup:
            fail(
                "bootstrap must use the shared persistent-directory preparation helper",
                errors,
            )
        if "start_control_manager_service" not in setup:
            fail("E2E must be able to start the control manager through GitRun", errors)
        if "/etc/init.d/gitrun" not in install_body or "/etc/sv" not in install_body:
            fail("setup must install native OpenRC and runit service trees", errors)

    # The real PID-1 E2E must exercise the same setup/start path and the
    # package-owned version payload rather than manufacturing runtime state.
    runtime_e2e = read("scripts/ci/test-native-service-manager-runtime.py", errors)
    for required in (
        "iproute2",
        '"version": ROOT / "version.txt"',
        '"/usr/share/gitrun/ci-hooks/deb-postinst"',
        '"/usr/share/gitrun/ci-hooks/xbps-install"',
        '"/usr/share/gitrun/version.txt"',
        "--start-control-manager",
    ):
        if required not in runtime_e2e:
            fail(f"native service-manager E2E is missing {required!r}", errors)
    if "&& mkdir -p /var/service" in runtime_e2e:
        fail("E2E fixture must preserve the native runit /var/service link", errors)
    if "/tmp/gitrun-" in runtime_e2e:
        fail("E2E package hooks must survive container reboot outside /tmp", errors)
    if "test -L /var/service && test -d /var/service" not in runtime_e2e:
        fail(
            "E2E must verify the package-provided runit service directory after init",
            errors,
        )

    cross_config = read("Cross.toml", errors)
    if "RUSTUP_TOOLCHAIN" not in cross_config or "dockerfile" not in cross_config:
        fail(
            "Cross must pass through the pinned toolchain and use its pinned image Dockerfile",
            errors,
        )
    cross_dockerfile = read("docker/cross/x86_64-unknown-linux-musl.Dockerfile", errors)
    if "rustup toolchain install 1.99.0" not in cross_dockerfile:
        fail(
            "Cross E2E image must install the repository-pinned Rust toolchain", errors
        )
    ci_workflow = read(".github/workflows/ci.yml", errors)
    if "RUSTUP_TOOLCHAIN: ${{ env.RUST_VERSION }}" not in ci_workflow:
        fail(
            "native service-manager E2E must pass the pinned toolchain to Cross", errors
        )

    # Systemd remains a first-class service manager on Debian, Fedora, Arch,
    # openSUSE and other systemd-based distributions; do not infer it from the
    # package manager or distro ID.
    platform = read("crates/gitrun-platform/src/lib.rs", errors)
    for marker in (
        "Systemd",
        '"systemd"',
        '"/usr/bin/systemctl"',
        '"/bin/systemctl"',
        "systemd_unit_paths",
        "systemd_unit()",
        '"/run/systemd/system"',
        'init_name == "systemd"',
        '"show"',
        '"--property=ActiveState"',
        '"--value"',
        "trusted_service_manager_binary",
    ):
        if marker not in platform:
            fail(
                f"gitrun-platform: missing systemd service contract {marker!r}", errors
            )

    # The same action contract must be available to all supported native
    # managers, including the status probe used by updater diagnostics.
    for manager in ("Systemd", "OpenRc", "Runit"):
        if f"ServiceManager::{manager}" not in platform:
            fail(f"gitrun-platform: missing {manager} service-manager branch", errors)
    for action in ("Start", "Stop", "Restart", "Status"):
        if f"ServiceAction::{action}" not in platform:
            fail(f"gitrun-platform: missing {action} service action", errors)

    control_unit = read("systemd/gitrun-control.service", errors)
    for marker in (
        "ExecStart=/usr/local/bin/gitrun control-manager",
        "Group=gitrun-control",
        "RuntimeDirectory=gitrun-control",
        "RuntimeDirectoryMode=2750",
    ):
        if marker not in control_unit:
            fail(f"systemd Control Manager unit: missing contract {marker!r}", errors)

    control_manager = read("crates/gitrun-management/src/control_manager.rs", errors)
    for marker in (
        '"/run/gitrun-control/manager.sock"',
        "service_is_installed(",
        "ManagedService::ControlManager",
        "PR_SET_NO_NEW_PRIVS",
        "libc::umask(0o007)",
        "schedule_detached_maintenance_task(",
        "libc::flock(",
        "libc::setsid()",
        '"/run/gitrun-control-maintenance.lock"',
        'log_parent.join("gitrun-control-maintenance")',
        'log_dir.join("maintenance.log")',
    ):
        if marker not in control_manager:
            fail(f"Control Manager: missing shared service contract {marker!r}", errors)

    for marker in (
        "ManagedService::ControlManager",
        '"/etc/systemd/system/gitrun-control.service"',
        '"/etc/init.d/gitrun-control"',
        '"/etc/sv/gitrun-control/run"',
        '"/var/service/gitrun-control"',
    ):
        if marker not in platform:
            fail(
                f"gitrun-platform: missing Control Manager definition {marker!r}",
                errors,
            )

    for marker in (
        '"/etc/init.d/gitrun-control"',
        '"/etc/sv/gitrun-control"',
        '"gitrun-control"',
        "resources::OPENRC_GITRUN_CONTROL",
        "resources::RUNIT_GITRUN_CONTROL_RUN",
    ):
        if marker not in setup:
            fail(
                f"gitrun-setup: missing Control Manager lifecycle marker {marker!r}",
                errors,
            )

    for manager in ("OpenRc", "Runit"):
        if f"ServiceManager::{manager} =>" not in setup:
            fail(
                f"gitrun-setup: missing {manager} Control Manager setup branch", errors
            )

    runit_restart_block = setup.split("fn restart_active_gitrun_services", 1)
    if len(runit_restart_block) != 2:
        fail("gitrun-setup: missing active-service repair implementation", errors)
    else:
        runit_restart_body = runit_restart_block[1].split(
            "fn systemd_unit_for_binary", 1
        )[0]
        status_helper = setup.split("fn service_status_is_active", 1)
        if len(status_helper) != 2:
            fail(
                "gitrun-setup: missing shared service-status interpretation helper",
                errors,
            )
            status_helper_body = ""
        else:
            status_helper_body = status_helper[1].split(
                "fn restart_active_gitrun_services", 1
            )[0]
        if (
            "expected_runit_service_link(&link, service_name)" not in runit_restart_body
            or "service_status_is_active(manager, output.status.success(), &output.stdout)"
            not in runit_restart_body
            or "ServiceManager::Runit => runit_status_is_running(output)"
            not in status_helper_body
            or "read_link(link)" not in setup
            or "symlink_metadata(link)" not in setup
        ):
            fail(
                "gitrun-setup: runit upgrade repair must verify the exact managed "
                "service symlink before invoking sv status",
                errors,
            )

    stop_block = setup.split("fn stop_gitrun_services", 1)
    stop_body = (
        stop_block[1].split("fn cleanup_residual_paths", 1)[0]
        if len(stop_block) == 2
        else ""
    )
    if '"gitrun-control"' not in stop_body:
        fail(
            "gitrun-setup: Control Manager is missing from native service shutdown",
            errors,
        )

    start_block = setup.split("fn start_gitrun_services", 1)
    start_body = (
        start_block[1].split("const RUNNER_BUILD_FINGERPRINT_LABEL", 1)[0]
        if len(start_block) == 2
        else ""
    )
    if '"gitrun-control"' not in start_body:
        fail(
            "gitrun-setup: Control Manager is missing from native service startup",
            errors,
        )

    cli = read("crates/gitrun-cli/src/main.rs", errors)
    for marker in (
        "ManagedService::ControlManager",
        "doctor_control_runtime_check",
        "doctor_service_check(service_name)",
    ):
        if marker not in cli:
            fail(
                f"gitrun-cli doctor: missing shared Control Manager check {marker!r}",
                errors,
            )
    cleanup_block = setup.split("fn cleanup_residual_paths", 1)
    cleanup_body = (
        cleanup_block[1].split("fn cleanup_user_application_data", 1)[0]
        if len(cleanup_block) == 2
        else ""
    )
    if '"/etc/init.d/gitrun-control"' not in cleanup_body:
        fail(
            "gitrun-setup: Control Manager OpenRC definition is missing from uninstall cleanup",
            errors,
        )

    for marker in (
        'fs::read_to_string("/etc/group")',
        '"/usr/sbin/addgroup"',
        '"gitrun-control"',
    ):
        if marker not in setup:
            fail(
                f"gitrun-setup: missing cross-distribution group provisioning marker {marker!r}",
                errors,
            )

    launcher = read("packaging/gitrun-service", errors)
    if 'exec "$executable" "$@"' not in launcher:
        fail(
            "native service launcher must dispatch to the canonical GitRun CLI", errors
        )
    if "gitrun-recovery" in launcher:
        fail(
            "native service launcher must not invoke the separate Recovery application",
            errors,
        )

    for hook_path in (
        "packaging/apk-pre-upgrade",
        "packaging/apk-post-upgrade",
        "packaging/apk-pre-remove",
        "packaging/xbps/INSTALL",
        "packaging/xbps/REMOVE",
    ):
        hook = read(hook_path, errors)
        if "gitrun-control" not in hook:
            fail(f"{hook_path} does not manage the Control Manager lifecycle", errors)

    xbps_builder = read("scripts/ci/build-xbps-server-package.py", errors)
    for marker in (
        '"./etc/sv/gitrun-control/run"',
        '"./etc/sv/gitrun-control/log/run"',
        '"gitrun-control" not in install_hook_text',
        '"gitrun-control" not in remove_hook_text',
    ):
        if marker not in xbps_builder:
            fail(f"XBPS package builder does not enforce {marker}", errors)

    xbps_packaging = read("scripts/ci/ci-packaging.py", errors)
    apk_openrc_loops = '("gitrun", "gitrun-gsr", "gitrun-control")'
    if xbps_packaging.count(apk_openrc_loops) < 2:
        fail("APK packaging must stage and certify all three OpenRC services", errors)
    if xbps_packaging.count('"etc/init.d/gitrun-control"') < 2:
        fail("both APK archive checks must require gitrun-control", errors)

    xbps_stage = xbps_packaging.split('xbps_stage = TEMP / "xbps-stage"', 1)
    if len(xbps_stage) != 2:
        fail("Server XBPS packaging must create its dedicated staging tree", errors)
    else:
        xbps_stage_body = xbps_stage[1].split('xroot = TEMP / "xbps"', 1)[0]
        for marker in (
            '"etc/sv/gitrun-control"',
            '"etc/sv/gitrun-control/log"',
            '("packaging/runit/gitrun-control/run", "etc/sv/gitrun-control/run")',
            '("packaging/runit/gitrun-control/log/run", "etc/sv/gitrun-control/log/run")',
        ):
            if marker not in xbps_stage_body:
                fail(
                    f"Server XBPS staging omits Control Manager resource {marker}",
                    errors,
                )

    release = read(".github/workflows/release.yml", errors)
    for marker in (
        "packaging/openrc/gitrun",
        "packaging/openrc/gitrun-gsr",
        "packaging/openrc/gitrun-control",
        "etc/init.d/gitrun-control",
        "packaging/apk-pre-upgrade",
        "packaging/apk-post-upgrade",
        "packaging/apk-pre-remove",
        "packaging/runit/gitrun/run",
        "packaging/runit/gitrun-gsr/run",
        "packaging/runit/gitrun-control/run",
        "packaging/runit/gitrun-control/log/run",
        "packaging/xbps/INSTALL",
        "packaging/xbps/REMOVE",
    ):
        if marker not in release:
            fail(f"release workflow does not package {marker}", errors)

    if errors:
        print("Native service-manager contracts: FAIL", file=sys.stderr)
        for error in errors:
            print(f"- {error}", file=sys.stderr)
        return 1
    print(
        "Native service-manager contracts: PASS (systemd, OpenRC, runit, setup lifecycle and package wiring)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
