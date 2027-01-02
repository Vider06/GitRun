#!/usr/bin/env python3
"""Real PID-1 integration tests for GitRun's native service managers."""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SOCKET = "/run/gitrun-control/manager.sock"
IMAGES = {
    "systemd": (
        "ubuntu:24.04",
        "systemd",
        "apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y "
        "systemd systemd-sysv python3 util-linux passwd procps",
    ),
    "openrc": (
        "alpine:3.25",
        "openrc-init",
        "apk add --no-cache openrc openrc-init python3 shadow runuser procps "
        "&& mkdir -p /run/openrc /etc/runlevels/sysinit /etc/runlevels/boot "
        "/etc/runlevels/default /etc/runlevels/shutdown "
        "&& rc-update add devfs sysinit "
        "&& rc-update add procfs sysinit "
        "&& rc-update add localmount boot",
    ),
    "runit": (
        "voidlinux/voidlinux:latest",
        "runit",
        "mkdir -p /etc/xbps.d "
        "&& cp /usr/share/xbps.d/*-repository-*.conf /etc/xbps.d/ "
        "&& sed -E -i 's|https://[^/]+/current|"
        "https://repo-fastly.voidlinux.org/current|g' /etc/xbps.d/*-repository-*.conf "
        "&& grep -q 'repo-fastly.voidlinux.org/current' /etc/xbps.d/*-repository-*.conf "
        "&& ! grep -R -q 'alpha.de.repo.voidlinux.org' /etc/xbps.d "
        "&& xbps-install -S "
        "&& xbps-install -y -u xbps "
        "&& xbps-install -S "
        "&& xbps-install -y runit-void python3 shadow util-linux procps-ng iproute2 "
        "&& test -L /var/service",
    ),
}

IPC_PROBE = r"""
import grp
import os
import socket
import stat

socket_dir = os.lstat("/run/gitrun-control")
socket_meta = os.lstat("/run/gitrun-control/manager.sock")
expected_gid = grp.getgrnam("gitrun-control").gr_gid
if not stat.S_ISDIR(socket_dir.st_mode) or socket_dir.st_uid != 0:
    raise SystemExit("runtime directory ownership or type is incorrect")
if socket_dir.st_gid != expected_gid or stat.S_IMODE(socket_dir.st_mode) != 0o2750:
    raise SystemExit("runtime directory group or mode is incorrect")
if not stat.S_ISSOCK(socket_meta.st_mode):
    raise SystemExit("IPC endpoint is not a Unix socket")
if socket_meta.st_uid != 0 or socket_meta.st_gid != expected_gid:
    raise SystemExit("IPC socket ownership is incorrect")
if stat.S_IMODE(socket_meta.st_mode) != 0o660:
    raise SystemExit("IPC socket mode is not 0660")

request = {"operation": "read", "action": "first_run", "args": {}}
with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
    stream.settimeout(8)
    stream.connect("/run/gitrun-control/manager.sock")
    import json
    stream.sendall(json.dumps(request).encode() + b"\n")
    response = b""
    while b"\n" not in response:
        chunk = stream.recv(65536)
        if not chunk:
            raise SystemExit("Control Manager closed the IPC connection")
        response += chunk

reply = json.loads(response.split(b"\n", 1)[0])
if reply.get("ok") is not True or "result" not in reply:
    raise SystemExit("authorized IPC request was rejected")
print("IPC_OK")
"""

IPC_DENY = r"""
import socket

with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
    try:
        stream.connect("/run/gitrun-control/manager.sock")
    except PermissionError:
        print("DENIED")
    else:
        raise SystemExit("unprivileged outsider connected to the IPC socket")
"""

IPC_MALFORMED = r"""
import json
import socket

with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
    stream.settimeout(8)
    stream.connect("/run/gitrun-control/manager.sock")
    stream.sendall(b"{not-json}\n")
    response = b""
    while b"\n" not in response:
        chunk = stream.recv(65536)
        if not chunk:
            raise SystemExit("server closed malformed IPC request without a reply")
        response += chunk
reply = json.loads(response.split(b"\n", 1)[0])
if reply.get("ok") is not False or not reply.get("error"):
    raise SystemExit("malformed IPC request did not receive a structured error")
print("MALFORMED_REJECTED")
"""

IPC_UNSUPPORTED = r"""
import json
import socket

request = {"operation": "delete", "action": "first_run", "args": {}}
with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
    stream.settimeout(8)
    stream.connect("/run/gitrun-control/manager.sock")
    stream.sendall(json.dumps(request).encode() + b"\n")
    response = b""
    while b"\n" not in response:
        chunk = stream.recv(65536)
        if not chunk:
            raise SystemExit("server closed unsupported IPC request without a reply")
        response += chunk
reply = json.loads(response.split(b"\n", 1)[0])
if reply.get("ok") is not False:
    raise SystemExit("unsupported IPC operation was accepted")
print("UNSUPPORTED_REJECTED")
"""

IPC_OVERSIZED = r"""
import json
import socket

with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
    stream.settimeout(15)
    stream.connect("/run/gitrun-control/manager.sock")
    stream.sendall(b"x" * (1024 * 1024 + 1) + b"\n")
    response = b""
    while b"\n" not in response:
        chunk = stream.recv(65536)
        if not chunk:
            raise SystemExit("server closed oversized IPC request without a reply")
        response += chunk
reply = json.loads(response.split(b"\n", 1)[0])
if reply.get("ok") is not False:
    raise SystemExit("oversized IPC request was accepted")
print("OVERSIZED_REJECTED")
"""


def run(
    args: list[str],
    timeout: int = 120,
    check: bool = True,
    capture: bool = False,
) -> subprocess.CompletedProcess[str]:
    result = subprocess.run(
        args,
        text=True,
        stdout=subprocess.PIPE if capture else None,
        stderr=subprocess.STDOUT if capture else None,
        timeout=timeout,
        check=False,
    )
    if check and result.returncode:
        raise RuntimeError(
            f"{' '.join(args)} exited {result.returncode}\n{result.stdout or ''}"
        )
    return result


def shell_quote(value: str) -> str:
    return "'" + value.replace("'", "'\\''") + "'"


class ServiceManagerCase:
    def __init__(self, manager: str, binary: Path, installer: Path) -> None:
        self.manager = manager
        self.image, self.init_name, self.prepare = IMAGES[manager]
        self.init_binary = {
            "systemd": "/sbin/init",
            "openrc": "/sbin/openrc-init",
            "runit": "/usr/bin/runit-init",
        }[manager]
        self.binary = binary
        self.installer = installer
        self.container = f"gitrun-e2e-{manager}-{uuid.uuid4().hex[:8]}"
        self.temporary = tempfile.TemporaryDirectory()
        self.directory = Path(self.temporary.name)
        self.phase = "container_setup"

    def docker(self, *args: str, **kwargs: object) -> subprocess.CompletedProcess[str]:
        return run(["docker", *args], **kwargs)

    def exec_root(
        self, command: str, **kwargs: object
    ) -> subprocess.CompletedProcess[str]:
        return self.docker(
            "exec", "-u", "0", self.container, "sh", "-ec", command, **kwargs
        )

    def copy(self, source: Path, destination: str) -> None:
        self.docker("cp", str(source), f"{self.container}:{destination}")

    def start_container(self) -> None:
        self.docker("pull", self.image, timeout=900)
        # Register the name before asking the daemon to create the detached
        # container. The surviving CI parent can then clean it up even if this
        # process group is killed before case.close() runs.
        registry = os.environ.get("GITRUN_NATIVE_SERVICE_E2E_CONTAINER_REGISTRY")
        if registry:
            registry_path = Path(registry)
            with registry_path.open("a", encoding="utf-8") as handle:
                handle.write(self.container + "\\n")
                handle.flush()
                os.fsync(handle.fileno())
        self.docker(
            "run",
            "-d",
            "--privileged",
            "--cgroupns=host",
            "--name",
            self.container,
            "--tmpfs",
            "/run",
            "--tmpfs",
            "/run/lock",
            "-v",
            "/sys/fs/cgroup:/sys/fs/cgroup:rw",
            "-e",
            "container=docker",
            "--entrypoint",
            "/bin/sh",
            self.image,
            "-ec",
            self.prepare
            + " && mkdir -p /run /run/lock /sys/fs/cgroup "
            + f"&& exec {self.init_binary}",
            timeout=180,
        )
        deadline = time.monotonic() + 180
        while time.monotonic() < deadline:
            process = self.exec_root("ps -p 1 -o comm=", check=False, capture=True)
            if process.returncode == 0 and self.init_name in process.stdout.lower():
                if self.manager == "runit":
                    self.exec_root("test -L /var/service && test -d /var/service")
                print(f"{self.manager}: real PID 1 is {process.stdout.strip()}")
                return
            time.sleep(2)
        logs = self.docker("logs", self.container, check=False, capture=True).stdout
        raise RuntimeError(
            f"{self.manager}: expected {self.init_name} as PID 1; {logs}"
        )

    def stage_resources(self) -> None:
        # Runner registration is intentionally excluded: it requires live GitHub credentials.
        # This suite exercises native service supervision and package lifecycle hooks.
        resources = {
            "binary": self.binary,
            "launcher": ROOT / "packaging/gitrun-service",
            "deb_postinst": ROOT / "packaging/gitrun-postinst",
            "deb_prerm": ROOT / "packaging/gitrun-prerm",
            "apk_post_upgrade": ROOT / "packaging/apk-post-upgrade",
            "apk_pre_remove": ROOT / "packaging/apk-pre-remove",
            "xbps_install": ROOT / "packaging/xbps/INSTALL",
            "xbps_remove": ROOT / "packaging/xbps/REMOVE",
            "version": ROOT / "version.txt",
        }
        for name, source in resources.items():
            if not source.is_file():
                raise RuntimeError(f"required native resource is missing: {source}")
            shutil.copy2(source, self.directory / name)

    def install_fixture(self) -> None:
        self.stage_resources()
        if self.manager == "systemd":
            # gitrun.service has Requires=docker.service. This lifecycle-only
            # fixture does not exercise Docker itself, so satisfy that hard
            # dependency with a harmless long-running unit instead of
            # installing or starting a nested Docker daemon.
            unit_lines = (
                "[Unit]",
                "Description=GitRun E2E Docker dependency placeholder",
                "[Service]",
                "Type=simple",
                "ExecStart=/bin/sleep infinity",
            )
            write_unit = (
                "printf '%s\\n' "
                + " ".join(shell_quote(line) for line in unit_lines)
                + " > /etc/systemd/system/docker.service"
            )
            self.exec_root(write_unit + " && systemctl daemon-reload")
        elif self.manager == "openrc":
            # Keep the OpenRC fixture aligned with the systemd dependency
            # placeholder: no nested Docker daemon is needed for lifecycle
            # supervision, package hooks, or uninstall coverage.
            service_lines = (
                "#!/sbin/openrc-run",
                'description="GitRun E2E Docker dependency placeholder"',
                'command="/bin/sleep"',
                'command_args="2147483647"',
                'command_background="yes"',
                'pidfile="/run/docker-e2e.pid"',
            )
            write_service = (
                "printf '%s\\n' "
                + " ".join(shell_quote(line) for line in service_lines)
                + " > /etc/init.d/docker"
            )
            self.exec_root(
                write_service
                + " && chmod 0755 /etc/init.d/docker "
                + "&& rc-update add docker default"
            )
        self.exec_root(
            "mkdir -p /usr/bin /usr/local/bin /usr/libexec/gitrun "
            "/etc/gitrun /var/lib /var/cache /var/log/gitrun /opt/gitrun "
            "/usr/share/gitrun/ci-hooks"
        )
        self.copy(self.directory / "binary", "/usr/bin/gitrun")
        self.copy(self.directory / "launcher", "/usr/libexec/gitrun/gitrun-service")
        self.copy(self.installer, "/usr/bin/gitrun-service-manager-install")
        self.copy(self.directory / "version", "/usr/share/gitrun/version.txt")
        for name, destination in (
            ("deb_postinst", "/usr/share/gitrun/ci-hooks/deb-postinst"),
            ("deb_prerm", "/usr/share/gitrun/ci-hooks/deb-prerm"),
            ("apk_post_upgrade", "/usr/share/gitrun/ci-hooks/apk-post-upgrade"),
            ("apk_pre_remove", "/usr/share/gitrun/ci-hooks/apk-pre-remove"),
            ("xbps_install", "/usr/share/gitrun/ci-hooks/xbps-install"),
            ("xbps_remove", "/usr/share/gitrun/ci-hooks/xbps-remove"),
        ):
            self.copy(self.directory / name, destination)
        self.exec_root(
            "chown 0:0 /usr/bin/gitrun "
            "&& chmod 0755 /usr/bin/gitrun /usr/libexec/gitrun/gitrun-service "
            "&& chmod 0755 /usr/bin/gitrun-service-manager-install "
            "&& ln -s /usr/bin/gitrun /usr/local/bin/gitrun "
            "&& printf 'GITRUN_REPOSITORIES=Vider06/GitRun\\n' "
            ">/etc/gitrun/gitrun.env "
            "&& chmod 0600 /etc/gitrun/gitrun.env "
            "&& chmod 0750 /var/log/gitrun"
        )
        self.phase = "initial_native_service_install"
        install = self.exec_root(
            "GITRUN_SETUP_DIAGNOSTICS=1 /usr/bin/gitrun-service-manager-install",
            check=False,
            capture=True,
            timeout=120,
        )
        print(
            f"[DIAG][{self.manager}][{self.phase}] installer_exit={install.returncode}",
            flush=True,
        )
        for line in (
            (install.stdout or "") + "\n" + (install.stderr or "")
        ).splitlines():
            if line.startswith("[DIAG][setup]") or line.startswith(
                "native service-manager operation failed:"
            ):
                print(line, flush=True)
        if install.returncode:
            details = self.diagnostic_snapshot("initial_native_install_failed")
            raise RuntimeError(
                f"{self.manager}: native service install exited "
                f"{install.returncode}\n{details}"
            )
        self.exec_root(
            "(id gitrun-ci >/dev/null 2>&1 || "
            "useradd -M -s /bin/sh -G gitrun-control gitrun-ci) "
            "&& (id gitrun-outsider >/dev/null 2>&1 || "
            "useradd -M -s /bin/sh gitrun-outsider)"
        )
        self.assert_service_definitions_installed()
        if self.manager == "systemd":
            # A fresh systemd container can have units activated while the
            # installer reloads the manager, even though they remain disabled.
            # Normalize all GitRun units to a stopped baseline before testing
            # the explicit Control Manager start and later lifecycle actions.
            self.exec_root(
                "systemctl stop gitrun-control.service gitrun.service "
                "gitrun-gsr.service",
                check=False,
            )
        self.assert_disabled()

    def assert_service_definitions_installed(self) -> None:
        if self.manager == "systemd":
            paths = (
                "/etc/systemd/system/gitrun.service",
                "/etc/systemd/system/gitrun-gsr.service",
                "/etc/systemd/system/gitrun-control.service",
            )
        elif self.manager == "openrc":
            paths = (
                "/etc/init.d/gitrun",
                "/etc/init.d/gitrun-gsr",
                "/etc/init.d/gitrun-control",
            )
        else:
            paths = (
                "/etc/sv/gitrun",
                "/etc/sv/gitrun-gsr",
                "/etc/sv/gitrun-control",
            )
        for path in paths:
            if self.exec_root(f"test -e {path}", check=False).returncode:
                raise RuntimeError(
                    f"{self.manager}: native installer did not create {path}"
                )

    def assert_systemd_stack_inactive(self, context: str) -> None:
        if self.manager != "systemd":
            return
        for unit in (
            "gitrun-control.service",
            "gitrun-gsr.service",
            "gitrun.service",
        ):
            result = self.exec_root(
                f"systemctl show --property=ActiveState --value {unit}",
                check=False,
                capture=True,
            )
            state = result.stdout.strip()
            if result.returncode or state != "inactive":
                raise RuntimeError(
                    f"systemd unit {unit} is not inactive during {context}: "
                    f"state={state or 'unavailable'}"
                )

    def assert_disabled(self) -> None:
        if self.manager == "systemd":
            result = self.exec_root(
                "systemctl is-enabled gitrun-control.service",
                check=False,
                capture=True,
            )
            if result.returncode == 0:
                raise RuntimeError(
                    "native installer unexpectedly enabled systemd service"
                )
        elif self.manager == "openrc":
            result = self.exec_root(
                "rc-update show default | grep -F gitrun-control",
                check=False,
            )
            if result.returncode == 0:
                raise RuntimeError(
                    "native installer unexpectedly enabled OpenRC service"
                )
        elif (
            self.exec_root(
                "test -L /var/service/gitrun-control", check=False
            ).returncode
            == 0
        ):
            raise RuntimeError("native installer unexpectedly enabled runit service")

    def start_service(self) -> None:
        # Exercise GitRun's production single-service start path. In particular,
        # runit links the service and waits for runsv's supervise/ok handshake.
        self.exec_root(
            "/usr/bin/gitrun-service-manager-install --start-control-manager"
        )

    def stop_service(self) -> None:
        if self.manager == "systemd":
            self.exec_root("systemctl stop gitrun-control.service", check=False)
        elif self.manager == "openrc":
            self.exec_root("rc-service gitrun-control stop", check=False)
        else:
            self.exec_root("sv down /var/service/gitrun-control", check=False)

    def service_is_active(self) -> bool:
        if self.manager == "systemd":
            command = "systemctl is-active --quiet gitrun-control.service"
            return self.exec_root(command, check=False).returncode == 0
        if self.manager == "openrc":
            command = "rc-service gitrun-control status"
            return self.exec_root(command, check=False).returncode == 0

        # runit sv status can return success while reporting a service as
        # down (and its logger as running). Inspect the status for the target
        # service itself rather than treating the exit code as its state.
        result = self.exec_root(
            "sv status /var/service/gitrun-control",
            check=False,
            capture=True,
        )
        first_line = (result.stdout or "").strip().splitlines()
        return bool(
            first_line and first_line[0].startswith("run: /var/service/gitrun-control:")
        )

    def diagnostic_snapshot(self, reason: str) -> str:
        # Keep failure diagnostics metadata-only: never dump environments,
        # command arguments, configuration contents, or unrestricted journals.
        common = (
            "printf '%s\\n' '[DIAG] managed path metadata'; "
            "for path in /run/gitrun-control "
            "/run/gitrun-control/manager.sock "
            "/etc/systemd/system/gitrun-control.service "
            "/etc/systemd/system/gitrun.service "
            "/etc/systemd/system/docker.service "
            "/etc/init.d/gitrun-control "
            "/etc/sv/gitrun-control "
            "/etc/sv/gitrun-control/run "
            "/etc/sv/gitrun-control/log/run "
            "/var/service/gitrun-control "
            "/var/service/gitrun-control/supervise "
            "/var/service/gitrun-control/supervise/ok; do "
            'if [ -L "$path" ]; then '
            "stat -c 'symlink mode=%a owner=%u:%g path=%n' \"$path\" 2>&1; "
            'readlink "$path" 2>&1; '
            'elif [ -e "$path" ]; then '
            "stat -c 'type=%F mode=%a owner=%u:%g path=%n' \"$path\" 2>&1; "
            "else printf 'missing path=%s\\n' \"$path\"; fi; done; "
            "printf '%s\\n' '[DIAG] relevant process identities'; "
            "ps -eo pid,ppid,stat,comm | "
            "grep -E '(^ *PID|runsv|gitrun)' || true"
        )
        if self.manager == "systemd":
            manager = (
                "printf '%s\\n' '[DIAG] systemd state'; "
                "for unit in gitrun-control.service gitrun.service docker.service; do "
                "printf '[DIAG] unit=%s\\n' $unit; "
                "systemctl show $unit "
                "-p LoadState -p ActiveState -p SubState -p MainPID -p Result "
                "-p ExecMainCode -p ExecMainStatus -p FragmentPath "
                "-p UnitFileState 2>&1; "
                "done; "
                "systemctl is-active gitrun-control.service 2>&1; "
                "printf 'systemctl_is_active_exit=%s\\n' $?"
            )
        elif self.manager == "openrc":
            manager = (
                "printf '%s\\n' '[DIAG] OpenRC state'; "
                "rc-service gitrun-control status 2>&1; "
                "printf 'rc_service_status_exit=%s\\n' \"$?\"; "
                "rc-update show default 2>&1 | "
                "grep -F gitrun-control || true"
            )
        else:
            manager = (
                "printf '%s\\n' '[DIAG] runit state'; "
                "sv status /var/service/gitrun-control 2>&1; "
                "printf 'sv_status_exit=%s\\n' \"$?\"; "
                "if [ -e /var/service/gitrun-control/supervise/ok ]; then "
                "printf '%s\\n' 'supervise_ok=present'; "
                "else printf '%s\\n' 'supervise_ok=missing'; fi"
            )
        result = self.exec_root(
            f"printf '%s\\n' '[DIAG] manager={self.manager} "
            f"phase={self.phase} reason={reason}'; {common}; {manager}",
            check=False,
            capture=True,
            timeout=20,
        )
        return result.stdout or "(diagnostic command produced no output)"

    def assert_active(self, expected: bool) -> None:
        actual = self.service_is_active()
        if actual != expected:
            state = "active" if expected else "inactive"
            details = self.diagnostic_snapshot(
                f"expected={state} actual={'active' if actual else 'inactive'}"
            )
            raise RuntimeError(
                f"{self.manager}: native service manager did not report {state}"
                f"\n{details}"
            )

    def wait_for_socket(
        self, present: bool = True, context: str = "service lifecycle"
    ) -> None:
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            condition_met = (
                self.exec_root(
                    f"test {'-S' if present else '! -e'} {SOCKET}",
                    check=False,
                ).returncode
                == 0
            )
            if condition_met:
                return
            time.sleep(1)
        state = "ready" if present else "absent"
        details = self.diagnostic_snapshot(f"socket_{state}_timeout context={context}")
        raise RuntimeError(
            f"{self.manager}: Control Manager socket did not become {state} "
            f"during {context}{details}"
        )

    def wait_for_ipc(self, context: str) -> None:
        """Wait for a responsive Control Manager, not merely a possibly stale socket inode."""
        deadline = time.monotonic() + 60
        command = "runuser -u gitrun-ci -- python3 -c " + shell_quote(IPC_PROBE)
        while time.monotonic() < deadline:
            result = self.exec_root(
                command,
                check=False,
                capture=True,
                timeout=15,
            )
            if result.returncode == 0 and "IPC_OK" in (result.stdout or ""):
                return
            time.sleep(1)
        details = self.diagnostic_snapshot(f"ipc_readiness_timeout context={context}")
        raise RuntimeError(
            f"{self.manager}: Control Manager IPC did not become responsive "
            f"during {context}\\n{details}"
        )

    def probe(self) -> None:
        allowed = self.exec_root(
            "runuser -u gitrun-ci -- python3 -c " + shell_quote(IPC_PROBE),
            capture=True,
            timeout=20,
        )
        if "IPC_OK" not in allowed.stdout:
            raise RuntimeError("authorized group member could not use IPC")
        if self.manager == "runit":
            updater = self.exec_root(
                "runuser -u gitrun-ci -- /usr/bin/gitrun update --info",
                check=False,
                capture=True,
                timeout=30,
            )
            if updater.returncode or "GitRun Updater Information" not in (
                updater.stdout or ""
            ):
                raise RuntimeError(
                    "runit: authorized gitrun-control group member could not use "
                    "the updater's real Control Manager IPC path"
                )
        denied = self.exec_root(
            "runuser -u gitrun-outsider -- python3 -c " + shell_quote(IPC_DENY),
            capture=True,
            timeout=20,
        )
        if "DENIED" not in denied.stdout:
            raise RuntimeError("socket permissions allowed an unauthorized user")

        for label, script, marker in (
            ("malformed", IPC_MALFORMED, "MALFORMED_REJECTED"),
            ("unsupported", IPC_UNSUPPORTED, "UNSUPPORTED_REJECTED"),
            ("oversized", IPC_OVERSIZED, "OVERSIZED_REJECTED"),
        ):
            result = self.exec_root(
                "runuser -u gitrun-ci -- python3 -c " + shell_quote(script),
                capture=True,
                timeout=25,
            )
            if marker not in result.stdout:
                raise RuntimeError(f"Control Manager did not reject {label} IPC")
        print(f"{self.manager}: IPC authorization and protocol checks PASS")

    def reboot(self) -> None:
        self.docker("restart", "--timeout", "30", self.container, timeout=180)
        deadline = time.monotonic() + 180
        while time.monotonic() < deadline:
            result = self.exec_root("ps -p 1 -o comm=", check=False, capture=True)
            if result.returncode == 0 and self.init_name in result.stdout.lower():
                break
            time.sleep(2)
        else:
            raise RuntimeError(f"{self.manager}: init did not return after reboot")
        self.wait_for_socket()
        self.assert_active(True)
        self.probe()
        print(f"{self.manager}: reboot persistence PASS")

    def restart(self) -> None:
        self.stop_service()
        self.wait_for_socket(False, "explicit stop before restart")
        self.assert_active(False)
        self.start_service()
        self.wait_for_socket()
        self.assert_active(True)
        self.probe()
        print(f"{self.manager}: stop/start/restart PASS")

    def crash_recovery(self) -> None:
        self.exec_root("pkill -KILL -x gitrun", check=False)
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            if self.exec_root(f"test -S {SOCKET}", check=False).returncode == 0:
                try:
                    self.assert_active(True)
                    self.probe()
                    print(f"{self.manager}: supervised process crash recovery PASS")
                    return
                except (RuntimeError, subprocess.CalledProcessError):
                    pass
            time.sleep(2)
        raise RuntimeError(
            f"{self.manager}: service manager did not recover the Control Manager"
        )

    def replace_binary_for_upgrade(self) -> None:
        self.copy(self.directory / "binary", "/usr/bin/.gitrun-next")
        self.exec_root(
            "chown 0:0 /usr/bin/.gitrun-next "
            "&& chmod 0755 /usr/bin/.gitrun-next "
            "&& mv -f /usr/bin/.gitrun-next /usr/bin/gitrun"
        )

    def assert_running_gitrun_uses_installed_inode(self) -> None:
        command = (
            "expected=$(stat -Lc '%d:%i' /usr/bin/gitrun) || exit 1; "
            "found=0; "
            "for executable in /proc/[0-9]*/exe; do "
            "actual=$(stat -Lc '%d:%i' \"$executable\" 2>/dev/null || true); "
            'if [ "$actual" = "$expected" ]; then found=1; break; fi; '
            "done; "
            'if [ "$found" -ne 1 ]; then '
            "echo 'no running GitRun process uses the installed executable inode' >&2; "
            "exit 1; fi"
        )
        self.exec_root(command)

    def verify_openrc_maintenance_lock_release_after_service_restart(self) -> None:
        if self.manager != "openrc":
            return
        script = r"""
import fcntl, os, subprocess, time
path = "/run/gitrun-control-maintenance.lock"
fd = os.open(path, os.O_CREAT | os.O_RDWR, 0o600)
fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
env = os.environ.copy()
env["GITRUN_MAINTENANCE_LOCK_FD"] = str(fd)
result = subprocess.run(
    ["/usr/bin/gitrun", "--no-cat", "repair-service"],
    env=env,
    pass_fds=(fd,),
    capture_output=True,
    text=True,
    timeout=120,
)
os.close(fd)
if result.returncode:
    raise SystemExit("repair-service failed: " + result.stderr[-1000:])
time.sleep(0.5)
probe = os.open(path, os.O_RDWR)
try:
    fcntl.flock(probe, fcntl.LOCK_EX | fcntl.LOCK_NB)
except BlockingIOError:
    raise SystemExit("restarted OpenRC supervisor retained the maintenance lock")
finally:
    os.close(probe)
print("MAINTENANCE_LOCK_RELEASED")
"""
        result = self.exec_root(
            "python3 -c " + shell_quote(script), capture=True, timeout=150
        )
        if "MAINTENANCE_LOCK_RELEASED" not in result.stdout:
            raise RuntimeError(
                "OpenRC maintenance lock remained held after service restart"
            )
        self.wait_for_socket()
        self.wait_for_ipc("OpenRC maintenance lock handoff")

    def run_upgrade_hook(self) -> None:
        self.phase = "active_upgrade:package_hook"
        if self.manager == "systemd":
            command = "sh /usr/share/gitrun/ci-hooks/deb-postinst configure"
        elif self.manager == "openrc":
            command = "sh /usr/share/gitrun/ci-hooks/apk-post-upgrade"
        else:
            command = "sh /usr/share/gitrun/ci-hooks/xbps-install post '' '' yes"
        result = self.exec_root(command, check=False, capture=True, timeout=120)
        print(
            f"[DIAG][{self.manager}][{self.phase}] hook_exit={result.returncode}",
            flush=True,
        )
        # Package hooks may emit fixed lifecycle warnings. Do not forward
        # arbitrary output that could contain paths or operational data.
        for line in (result.stdout or "").splitlines():
            if line.startswith("gitrun XBPS: warning:"):
                print(f"[DIAG][{self.manager}][{self.phase}] {line}", flush=True)
        if result.returncode:
            details = self.diagnostic_snapshot("package_hook_failed")
            raise RuntimeError(
                f"{self.manager}: package upgrade hook exited "
                f"{result.returncode}\n{details}"
            )

    def active_upgrade(self) -> None:
        self.phase = "active_upgrade:binary_replaced"
        self.replace_binary_for_upgrade()
        self.phase = "active_upgrade:native_repair"
        self.exec_root("/usr/bin/gitrun-service-manager-install")
        self.wait_for_socket()
        self.assert_active(True)
        self.assert_running_gitrun_uses_installed_inode()
        # Replace the executable a second time after native repair has already
        # restarted services. The package hook must restart the process again;
        # a successful no-op hook must not pass merely because IPC still works.
        self.replace_binary_for_upgrade()
        self.run_upgrade_hook()
        self.phase = "active_upgrade:post_package_hook"
        self.wait_for_socket()
        self.assert_active(True)
        if self.manager == "runit":
            # sv restart is asynchronous. A stale socket inode can survive
            # briefly while the old process exits, so require a successful
            # authenticated IPC round-trip before probing the remaining cases.
            self.wait_for_ipc("active package upgrade")
        self.assert_running_gitrun_uses_installed_inode()
        self.verify_openrc_maintenance_lock_release_after_service_restart()
        self.probe()
        print(f"{self.manager}: active-state native repair and package upgrade PASS")

    def disable_service(self) -> None:
        self.stop_service()
        if self.manager == "systemd":
            # The Debian postinst hook restarts every active GitRun unit. Stop
            # the complete service stack so a dependent scheduler/GSR unit
            # cannot pull the Control Manager back up during a disabled upgrade.
            # Disable and stop the complete stack. The Debian postinst hook
            # restarts every active GitRun unit, and stopping only the control
            # unit allows an enabled scheduler/watchdog to pull it back up.
            self.exec_root(
                "systemctl disable --now gitrun-control.service "
                "gitrun-gsr.service gitrun.service",
                check=False,
            )
            self.exec_root(
                "systemctl stop gitrun-control.service gitrun-gsr.service "
                "gitrun.service",
                check=False,
            )
            result = self.exec_root(
                "systemctl is-enabled gitrun-control.service",
                check=False,
                capture=True,
            )
            if result.returncode == 0 or result.stdout.strip() != "disabled":
                raise RuntimeError("systemd service was not disabled")
            self.assert_systemd_stack_inactive("disabled upgrade setup")
        elif self.manager == "openrc":
            self.exec_root("rc-update del gitrun-control default", check=False)
            result = self.exec_root(
                "rc-update show default | grep -F gitrun-control",
                check=False,
            )
            if result.returncode == 0:
                raise RuntimeError("OpenRC service remained in the default runlevel")
        else:
            self.exec_root("rm -f /var/service/gitrun-control")
            if (
                self.exec_root(
                    "test -L /var/service/gitrun-control", check=False
                ).returncode
                == 0
            ):
                raise RuntimeError("runit supervision link remained enabled")

    def disabled_upgrade(self) -> None:
        self.disable_service()
        self.replace_binary_for_upgrade()
        self.exec_root("/usr/bin/gitrun-service-manager-install")
        self.assert_disabled()
        self.assert_systemd_stack_inactive("after native repair")
        self.run_upgrade_hook()
        self.wait_for_socket(False, "disabled package upgrade")
        self.assert_active(False)
        self.assert_disabled()
        self.assert_systemd_stack_inactive("after disabled package upgrade")
        print(
            f"{self.manager}: disabled-state native repair and package upgrade preservation PASS"
        )

    def run_remove_hook(self) -> None:
        if self.manager == "systemd":
            self.exec_root("sh /usr/share/gitrun/ci-hooks/deb-prerm remove")
        elif self.manager == "openrc":
            self.exec_root("sh /usr/share/gitrun/ci-hooks/apk-pre-remove")
        else:
            self.exec_root("sh /usr/share/gitrun/ci-hooks/xbps-remove pre '' '' no")

    def uninstall(self) -> None:
        self.run_remove_hook()
        self.wait_for_socket(False, "package pre-remove hook")
        self.assert_active(False)

        if self.manager == "systemd":
            service_definition = "/etc/systemd/system/gitrun-control.service"
        elif self.manager == "openrc":
            service_definition = "/etc/init.d/gitrun-control"
        else:
            service_definition = "/etc/sv/gitrun-control/run"

        # Native package hooks stop/unregister services but must preserve
        # package-owned files and the operator's configuration for package tools.
        self.exec_root(
            "test -x /usr/bin/gitrun "
            "&& test -f /etc/gitrun/gitrun.env "
            f"&& test -f {service_definition}"
        )

        # Exercise the actual destructive GitRun uninstaller, not a Python
        # imitation of its cleanup behavior.
        result = self.exec_root(
            "/usr/bin/gitrun --no-cat --uninstall-root",
            capture=True,
            timeout=180,
        )
        if "GitRun uninstall: PASS" not in result.stdout:
            raise RuntimeError("native GitRun uninstaller did not confirm completion")

        self.wait_for_socket(False, "native uninstaller")
        self.exec_root(
            "userdel gitrun-ci 2>/dev/null || true; "
            "userdel gitrun-outsider 2>/dev/null || true; "
            "rm -f /usr/share/gitrun/ci-hooks/deb-postinst "
            "/usr/share/gitrun/ci-hooks/deb-prerm "
            "/usr/share/gitrun/ci-hooks/apk-post-upgrade "
            "/usr/share/gitrun/ci-hooks/apk-pre-remove "
            "/usr/share/gitrun/ci-hooks/xbps-install "
            "/usr/share/gitrun/ci-hooks/xbps-remove "
            "/usr/bin/gitrun-service-manager-install; "
            "groupdel gitrun-control 2>/dev/null || true"
        )

        remaining = (
            "/usr/bin/gitrun",
            "/usr/local/bin/gitrun",
            "/usr/libexec/gitrun",
            "/etc/gitrun",
            "/var/lib/gitrun",
            "/var/log/gitrun",
            "/var/cache/gitrun",
            "/opt/gitrun",
            "/usr/share/gitrun",
            "/etc/systemd/system/gitrun.service",
            "/etc/systemd/system/gitrun-gsr.service",
            "/etc/systemd/system/gitrun-control.service",
            "/etc/systemd/system/multi-user.target.wants/gitrun-control.service",
            "/etc/init.d/gitrun",
            "/etc/init.d/gitrun-gsr",
            "/etc/init.d/gitrun-control",
            "/etc/runlevels/default/gitrun",
            "/etc/runlevels/default/gitrun-gsr",
            "/etc/runlevels/default/gitrun-control",
            "/etc/sv/gitrun",
            "/etc/sv/gitrun-gsr",
            "/etc/sv/gitrun-control",
            "/var/service/gitrun",
            "/var/service/gitrun-gsr",
            "/var/service/gitrun-control",
            "/run/gitrun-control",
        )
        for path in remaining:
            result = self.exec_root(f"test -e {path} || test -L {path}", check=False)
            if result.returncode == 0:
                raise RuntimeError(f"native uninstall left managed resource {path}")

        for account in ("gitrun-ci", "gitrun-outsider", "gitrun-control"):
            if (
                self.exec_root(
                    f"getent passwd {account} || getent group {account}",
                    check=False,
                ).returncode
                == 0
            ):
                raise RuntimeError(f"test cleanup left account or group {account}")
        print(f"{self.manager}: native GitRun uninstall and cleanup PASS")

    def close(self) -> None:
        self.docker("rm", "-f", self.container, check=False)
        self.temporary.cleanup()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--musl-binary", type=Path, required=True)
    parser.add_argument("--installer", type=Path, required=True)
    parser.add_argument("--musl-installer", type=Path, required=True)
    arguments = parser.parse_args()
    gnu_binary = arguments.binary.resolve()
    musl_binary = arguments.musl_binary.resolve()
    installer = arguments.installer.resolve()
    musl_installer = arguments.musl_installer.resolve()
    if sys.platform != "linux":
        raise SystemExit("Linux host required")
    for binary in (gnu_binary, musl_binary, installer, musl_installer):
        if not binary.is_file() or not os.access(binary, os.X_OK):
            raise SystemExit(f"missing executable {binary}")
    docker = shutil.which("docker")
    if (
        docker is None
        or run([docker, "info"], timeout=30, check=False, capture=True).returncode
    ):
        raise SystemExit(
            "Docker daemon required; simulated service managers are forbidden"
        )

    failures = []
    for manager in ("systemd", "openrc", "runit"):
        binary = musl_binary if manager == "openrc" else gnu_binary
        manager_installer = musl_installer if manager == "openrc" else installer
        case = ServiceManagerCase(manager, binary, manager_installer)
        try:
            print(f"=== {manager}: real PID-1 integration ===", flush=True)
            case.start_container()
            case.phase = "initial_install"
            case.install_fixture()
            case.phase = "initial_inactive_assertion"
            case.assert_active(False)
            case.wait_for_socket(False, "fresh install must remain stopped")
            case.phase = "initial_start"
            case.start_service()
            case.wait_for_socket()
            case.assert_active(True)
            case.probe()
            case.phase = "reboot"
            case.reboot()
            case.phase = "restart"
            case.restart()
            case.phase = "crash_recovery"
            case.crash_recovery()
            case.phase = "active_upgrade"
            case.active_upgrade()
            case.phase = "disabled_upgrade"
            case.disabled_upgrade()
            case.phase = "final_start"
            case.start_service()
            case.wait_for_socket()
            case.assert_active(True)
            case.phase = "uninstall"
            case.uninstall()
        except Exception as error:
            failures.append(f"{manager}: {error}")
            print(f"::error::{manager}: {error}", file=sys.stderr)
            logs = case.docker("logs", case.container, check=False, capture=True).stdout
            if logs:
                print(logs[-12000:], file=sys.stderr)
        finally:
            case.close()

    if failures:
        raise SystemExit("\n".join(failures))
    print("Native service-manager runtime E2E: PASS")


if __name__ == "__main__":
    main()
