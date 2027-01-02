#!/usr/bin/env python3
"""Python-owned Linux release packaging and package certification."""

import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

ROOT = Path(os.environ.get("GITHUB_WORKSPACE", Path.cwd())).resolve()
TEMP = Path(os.environ.get("RUNNER_TEMP", tempfile.gettempdir()))


def yaml_scalar(value):
    if value is None:
        return "null"
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (int, float)):
        return str(value)
    return json.dumps(str(value), ensure_ascii=False)


def yaml_emit(value, indent=0):
    pad = " " * indent
    lines = []
    if isinstance(value, dict):
        for key, item in value.items():
            if isinstance(item, dict):
                if item:
                    lines.append(pad + str(key) + ":")
                    lines.extend(yaml_emit(item, indent + 2))
                else:
                    lines.append(pad + str(key) + ": {}")
            elif isinstance(item, list):
                if item:
                    lines.append(pad + str(key) + ":")
                    lines.extend(yaml_emit(item, indent + 2))
                else:
                    lines.append(pad + str(key) + ": []")
            else:
                lines.append(pad + str(key) + ": " + yaml_scalar(item))
    elif isinstance(value, list):
        for item in value:
            if isinstance(item, dict):
                entries = list(item.items())
                if not entries:
                    lines.append(pad + "- {}")
                    continue
                key, first = entries[0]
                if isinstance(first, dict) and first:
                    lines.append(pad + "- " + str(key) + ":")
                    lines.extend(yaml_emit(first, indent + 4))
                elif isinstance(first, list) and first:
                    lines.append(pad + "- " + str(key) + ":")
                    lines.extend(yaml_emit(first, indent + 4))
                else:
                    rendered = (
                        "{}"
                        if isinstance(first, dict)
                        else "[]"
                        if isinstance(first, list)
                        else yaml_scalar(first)
                    )
                    lines.append(pad + "- " + str(key) + ": " + rendered)
                for key, item_value in entries[1:]:
                    if isinstance(item_value, dict):
                        if item_value:
                            lines.append(pad + "  " + str(key) + ":")
                            lines.extend(yaml_emit(item_value, indent + 4))
                        else:
                            lines.append(pad + "  " + str(key) + ": {}")
                    elif isinstance(item_value, list):
                        if item_value:
                            lines.append(pad + "  " + str(key) + ":")
                            lines.extend(yaml_emit(item_value, indent + 4))
                        else:
                            lines.append(pad + "  " + str(key) + ": []")
                    else:
                        lines.append(
                            pad + "  " + str(key) + ": " + yaml_scalar(item_value)
                        )
            else:
                lines.append(pad + "- " + yaml_scalar(item))
    return lines


def write_yaml(path, data):
    Path(path).write_text("\n".join(yaml_emit(data)) + "\n", encoding="utf-8")


def run(args, cwd=ROOT, env=None, capture=False):
    print("+", " ".join(map(str, args)), flush=True)
    p = subprocess.run(
        list(map(str, args)),
        cwd=cwd,
        env=env,
        text=True,
        capture_output=capture,
        check=False,
    )
    if capture:
        return p
    if p.returncode:
        raise subprocess.CalledProcessError(p.returncode, args)
    return p


def ci_module():
    import importlib.util

    path = ROOT / "scripts/ci/ci-workflow.py"
    spec = importlib.util.spec_from_file_location("gitrun_ci_workflow", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def install(src, dst, mode):
    dst = Path(dst)
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src, dst)
    dst.chmod(mode)


def packaging_script(name):
    """Return an absolute, validated path for an nFPM maintainer script."""
    path = (ROOT / "packaging" / name).resolve()
    if not path.is_file():
        raise RuntimeError("Required packaging script is missing: " + str(path))
    return str(path)


def archive_has_entry(listing, name):
    """Match archive entries whether tar prints a root name with './' or not."""
    return any(
        entry.rstrip("/") in (name, "./" + name)
        or entry.rstrip("/").endswith("/" + name)
        for entry in listing
    )


def target_info():
    target = os.environ["TARGET"]
    values = {
        "x86_64-unknown-linux-gnu": (
            "amd64",
            "deb rpm archlinux",
            "x86_64",
            "glibc",
            "libc6",
            "x86_64",
        ),
        "aarch64-unknown-linux-gnu": (
            "arm64",
            "deb rpm archlinux",
            "aarch64",
            "glibc",
            "libc6",
            "aarch64",
        ),
        "x86_64-unknown-linux-musl": (
            "amd64",
            "apk",
            "x86_64-musl",
            "musl",
            "musl",
            "x86_64-musl",
        ),
        "aarch64-unknown-linux-musl": (
            "arm64",
            "apk",
            "aarch64-musl",
            "musl",
            "musl",
            "aarch64-musl",
        ),
    }
    if target not in values:
        raise RuntimeError("Unsupported package target: " + target)
    return values[target]


def server_build():
    ci_module().apt_install(["rpm", "zstd"])
    version = os.environ["VERSION"]
    number = os.environ["VERSION_NUMBER"]
    target = os.environ["TARGET"]
    arch, formats, xbps_arch, xbps_dep, base_dep, cpu = target_info()
    out = TEMP / "server-packages"
    stage = TEMP / "server-stage"
    pkgstage = TEMP / "package-stage"
    for p in (out, stage, pkgstage):
        shutil.rmtree(p, ignore_errors=True)
    out.mkdir(parents=True)
    (stage / "usr/bin").mkdir(parents=True)
    (stage / "usr/share/gitrun").mkdir(parents=True)
    (stage / "usr/share/doc/gitrun").mkdir(parents=True)
    binary = ROOT / "canonical" / ("gitrun-" + target)
    if not binary.is_file() or not os.access(binary, os.X_OK):
        raise RuntimeError(
            "Canonical server binary missing or not executable: " + str(binary)
        )
    install(binary, stage / "usr/bin/gitrun", 0o755)
    install(ROOT / "version.txt", stage / "usr/share/gitrun/version.txt", 0o644)
    for item in ("LICENSE", "README.md", "config/config.example.env"):
        install(ROOT / item, stage / "usr/share/doc/gitrun" / Path(item).name, 0o644)
    run(
        [
            "tar",
            "-C",
            str(stage),
            "-czf",
            str(out / f"GitRun-Server-{version}-{target}-server.tar.gz"),
            ".",
        ]
    )
    run(
        [
            "tar",
            "--zstd",
            "-C",
            str(stage),
            "-cf",
            str(out / f"GitRun-Server-{version}-{target}-server.tar.zst"),
            ".",
        ]
    )
    shutil.copytree(stage, pkgstage)
    unit_contents = []
    init_contents = []
    if target.endswith("-gnu"):
        unitdir = pkgstage / "usr/lib/systemd/system"
        unitdir.mkdir(parents=True)
        for unit, command in (
            ("gitrun.service", "scheduler"),
            ("gitrun-gsr.service", "gsr-watchdog"),
            ("gitrun-control.service", "control-manager"),
        ):
            text = (
                (ROOT / "systemd" / unit)
                .read_text()
                .replace("/usr/local/bin/gitrun", "/usr/bin/gitrun")
            )
            if f"ExecStart=/usr/bin/gitrun {command}" not in text:
                raise RuntimeError("systemd unit command mismatch: " + unit)
            dest = unitdir / unit
            dest.write_text(text)
            unit_contents.append(
                {"src": str(dest), "dst": "/usr/lib/systemd/system/" + unit}
            )
    else:
        service = pkgstage / "usr/libexec/gitrun/gitrun-service"
        service.parent.mkdir(parents=True)
        install(ROOT / "packaging/gitrun-service", service, 0o755)
        for name in ("gitrun", "gitrun-gsr", "gitrun-control"):
            dest = pkgstage / "etc/init.d" / name
            install(ROOT / "packaging/openrc" / name, dest, 0o755)
        init_contents = [
            {
                "src": str(service),
                "dst": "/usr/libexec/gitrun/gitrun-service",
                "file_info": {"mode": 0o755},
            }
        ]
        for name in ("gitrun", "gitrun-gsr", "gitrun-control"):
            init_contents.append(
                {
                    "src": str(pkgstage / "etc/init.d" / name),
                    "dst": "/etc/init.d/" + name,
                    "file_info": {"mode": 0o755},
                }
            )
    config = {
        "name": "gitrun-server",
        "arch": arch,
        "platform": "linux",
        "version": number,
        "maintainer": "Vider06",
        "description": "GitRun headless server, scheduler, runner manager and recovery CLI",
        "license": "Apache-2.0",
        "contents": [
            {"src": str(pkgstage / "usr/bin/gitrun"), "dst": "/usr/bin/gitrun"},
            {
                "src": str(pkgstage / "usr/share/gitrun/version.txt"),
                "dst": "/usr/share/gitrun/version.txt",
            },
            {
                "src": str(pkgstage / "usr/share/doc/gitrun/LICENSE"),
                "dst": "/usr/share/doc/gitrun/LICENSE",
            },
            {
                "src": str(pkgstage / "usr/share/doc/gitrun/README.md"),
                "dst": "/usr/share/doc/gitrun/README.md",
            },
            {
                "src": str(pkgstage / "usr/share/doc/gitrun/config.example.env"),
                "dst": "/usr/share/doc/gitrun/config.example.env",
            },
        ]
        + unit_contents
        + init_contents,
        "depends": [base_dep],
        "scripts": {"preremove": packaging_script("apk-pre-remove")},
        "apk": {
            "scripts": {
                "preupgrade": packaging_script("apk-pre-upgrade"),
                "postupgrade": packaging_script("apk-post-upgrade"),
            }
        },
        "overrides": {
            "deb": {
                "depends": ["libc6", "pkexec"],
                "conflicts": ["gitrun"],
                "replaces": ["gitrun"],
                "scripts": {
                    "postinstall": "packaging/gitrun-postinst",
                    "preremove": "packaging/gitrun-prerm",
                },
            },
            "rpm": {"depends": ["glibc", "polkit"]},
            "archlinux": {"depends": ["glibc", "polkit"]},
        },
    }
    config_path = TEMP / "nfpm.yaml"
    write_yaml(config_path, config)
    gobin = TEMP / "bin"
    gobin.mkdir(exist_ok=True)
    env = os.environ.copy()
    env["GOBIN"] = str(gobin)
    run(["go", "install", "github.com/goreleaser/nfpm/v2/cmd/nfpm@v2.48.0"], env=env)
    nfpm = gobin / "nfpm"
    for fmt in formats.split():
        run(
            [
                str(nfpm),
                "package",
                "--config",
                str(config_path),
                "--packager",
                fmt,
                "--target",
                str(out),
            ]
        )
        ext = {"deb": "deb", "rpm": "rpm", "apk": "apk", "archlinux": "pkg.tar.zst"}[
            fmt
        ]
        found = next(out.glob("gitrun*." + ext), None)
        if not found:
            raise RuntimeError("nFPM did not produce " + fmt + " package")
        if fmt == "apk":
            listing = run(["tar", "-tzf", str(found)], capture=True).stdout.splitlines()
            for required in (
                "usr/libexec/gitrun/gitrun-service",
                "etc/init.d/gitrun",
                "etc/init.d/gitrun-gsr",
                "etc/init.d/gitrun-control",
            ):
                if required not in listing:
                    raise RuntimeError(
                        "APK package missing OpenRC resource: " + required
                    )
            if not archive_has_entry(listing, ".pre-deinstall"):
                raise RuntimeError("APK package missing pre-deinstall hook")
            if not archive_has_entry(listing, ".pre-upgrade"):
                raise RuntimeError("APK package missing pre-upgrade hook")
            if not archive_has_entry(listing, ".post-upgrade"):
                raise RuntimeError("APK package missing post-upgrade hook")
            if any(re.search(r"(^|/)(etc|usr/lib)/systemd/", x) for x in listing):
                raise RuntimeError(
                    "APK must contain OpenRC resources, not systemd units"
                )
        suffix = {"deb": "deb", "rpm": "rpm", "apk": "apk", "archlinux": "arch"}[fmt]
        found.rename(out / f"GitRun-Server-{version}-linux-{cpu}-{suffix}.{ext}")
    # Void Linux uses runit; build from the neutral stage, not systemd package stage.
    xbps_stage = TEMP / "xbps-stage"
    shutil.rmtree(xbps_stage, ignore_errors=True)
    shutil.copytree(stage, xbps_stage)
    for d in (
        "usr/libexec/gitrun",
        "etc/sv/gitrun",
        "etc/sv/gitrun/log",
        "etc/sv/gitrun-gsr",
        "etc/sv/gitrun-gsr/log",
        "etc/sv/gitrun-control",
        "etc/sv/gitrun-control/log",
    ):
        (xbps_stage / d).mkdir(parents=True, exist_ok=True)
    for source, dest in (
        ("packaging/gitrun-service", "usr/libexec/gitrun/gitrun-service"),
        ("packaging/xbps/INSTALL", "INSTALL"),
        ("packaging/xbps/REMOVE", "REMOVE"),
        ("packaging/runit/gitrun/run", "etc/sv/gitrun/run"),
        ("packaging/runit/gitrun/log/run", "etc/sv/gitrun/log/run"),
        ("packaging/runit/gitrun-gsr/run", "etc/sv/gitrun-gsr/run"),
        ("packaging/runit/gitrun-gsr/log/run", "etc/sv/gitrun-gsr/log/run"),
        ("packaging/runit/gitrun-control/run", "etc/sv/gitrun-control/run"),
        ("packaging/runit/gitrun-control/log/run", "etc/sv/gitrun-control/log/run"),
    ):
        install(ROOT / source, xbps_stage / dest, 0o755)
    xroot = TEMP / "xbps"
    shutil.rmtree(xroot, ignore_errors=True)
    xroot.mkdir()
    archive = TEMP / f"xbps-static-latest.{os.environ['XBPS_STATIC_ARCH']}-musl.tar.xz"
    url = f"https://repo-default.voidlinux.org/static/xbps-static-latest.{os.environ['XBPS_STATIC_ARCH']}-musl.tar.xz"
    with urllib.request.urlopen(url, timeout=120) as response:
        archive.write_bytes(response.read())
    run(["tar", "-xJf", str(archive), "-C", str(xroot)])
    base = xroot / "usr/bin"
    for name in ("xbps-create", "xbps-rindex", "xbps-query"):
        if not (base / name).is_file():
            raise RuntimeError("Static XBPS archive missing " + name)
    run(
        [
            sys.executable,
            "scripts/ci/build-xbps-server-package.py",
            "--output",
            str(out),
            "--stage",
            str(xbps_stage),
            "--repository",
            str(TEMP / "xbps-repository"),
            "--create",
            str(base / "xbps-create"),
            "--rindex",
            str(base / "xbps-rindex"),
            "--query",
            str(base / "xbps-query"),
            "--architecture",
            xbps_arch,
            "--dependency",
            xbps_dep,
            "--package-id",
            f"gitrun-server-{number}_1",
            "--version",
            version,
            "--cpu",
            cpu,
            "--install-hook",
            "packaging/xbps/INSTALL",
            "--remove-hook",
            "packaging/xbps/REMOVE",
        ]
    )


def server_audit():
    version = os.environ["VERSION"]
    number = os.environ["VERSION_NUMBER"]
    target = os.environ["TARGET"]
    _, _, _, _, _, cpu = target_info()
    out = TEMP / "server-packages"

    def require(path):
        if not path.is_file() or path.stat().st_size == 0:
            raise RuntimeError("Missing or empty package: " + str(path))

    gz = out / f"GitRun-Server-{version}-{target}-server.tar.gz"
    zst = out / f"GitRun-Server-{version}-{target}-server.tar.zst"
    require(gz)
    require(zst)
    listing = run(["tar", "-tzf", str(gz)], capture=True).stdout
    if not any(x.rstrip("/").endswith("usr/bin/gitrun") for x in listing.splitlines()):
        raise RuntimeError("gzip server archive missing usr/bin/gitrun")
    listing = run(["tar", "--zstd", "-tf", str(zst)], capture=True).stdout
    if not any(x.rstrip("/").endswith("usr/bin/gitrun") for x in listing.splitlines()):
        raise RuntimeError("zstd server archive missing usr/bin/gitrun")
    xbps = out / f"GitRun-Server-{version}-linux-{cpu}-xbps.xbps"
    require(xbps)
    if target.endswith("-gnu"):
        deb = out / f"GitRun-Server-{version}-linux-{cpu}-deb.deb"
        rpmfile = out / f"GitRun-Server-{version}-linux-{cpu}-rpm.rpm"
        arch = out / f"GitRun-Server-{version}-linux-{cpu}-arch.pkg.tar.zst"
        require(deb)
        require(rpmfile)
        require(arch)
        for field, expected in (
            ("Package", "gitrun-server"),
            ("Version", number),
            ("Conflicts", "gitrun"),
            ("Replaces", "gitrun"),
        ):
            got = run(["dpkg-deb", "-f", str(deb), field], capture=True).stdout.strip()
            if got != expected:
                raise RuntimeError(f"DEB {field} mismatch: {got}")
        got = run(
            ["rpm", "-qp", "--queryformat", "%{NAME} %{VERSION}", str(rpmfile)],
            capture=True,
        ).stdout.strip()
        if got != f"gitrun-server {number}":
            raise RuntimeError("RPM package name/version mismatch: " + got)
        rpmfiles = run(["rpm", "-qpl", str(rpmfile)], capture=True).stdout.splitlines()
        if "/usr/bin/gitrun" not in rpmfiles:
            raise RuntimeError("RPM package missing /usr/bin/gitrun")
        pkginfo = run(
            ["tar", "--zstd", "-xOf", str(arch), ".PKGINFO"], capture=True
        ).stdout
        if (
            "pkgname = gitrun-server" not in pkginfo
            or f"pkgver = {number}-1" not in pkginfo
        ):
            raise RuntimeError("Arch package metadata mismatch")
        archfiles = run(["tar", "--zstd", "-tf", str(arch)], capture=True).stdout
        if (
            "usr/bin/gitrun" not in archfiles
            or "usr/lib/systemd/system/gitrun.service" not in archfiles
        ):
            raise RuntimeError(
                "Arch package missing required executable or systemd unit"
            )
    else:
        apk = out / f"GitRun-Server-{version}-linux-{cpu}-apk.apk"
        require(apk)
        contents = run(["tar", "-tzf", str(apk)], capture=True).stdout
        if (
            ".PKGINFO" not in contents
            or "etc/init.d/gitrun" not in contents
            or "etc/init.d/gitrun-gsr" not in contents
            or "etc/init.d/gitrun-control" not in contents
        ):
            raise RuntimeError("APK package missing metadata or OpenRC resources")
        info = run(["tar", "-xOzf", str(apk), ".PKGINFO"], capture=True).stdout
        if "pkgname = gitrun-server" not in info or not re.search(
            rf"(?m)^pkgver = {re.escape(number)}([.-]|$)", info
        ):
            raise RuntimeError("APK metadata mismatch")
    listing = run(["tar", "-tf", str(xbps)], capture=True).stdout.splitlines()
    if "./usr/bin/gitrun" not in listing:
        raise RuntimeError("XBPS package missing ./usr/bin/gitrun")
    sums = out / "SHA256SUMS"
    with sums.open("w") as stream:
        for p in sorted(out.iterdir()):
            if p.is_file() and p != sums:
                stream.write(
                    hashlib.sha256(p.read_bytes()).hexdigest() + "  " + p.name + "\n"
                )
    print(f"Audited every generated Server package for {target}.")


def migration_checkout():
    dest = TEMP / "gitrun-v1.8.23-packaging"
    shutil.rmtree(dest, ignore_errors=True)
    run(
        [
            sys.executable,
            str(ROOT / "scripts/ci/checkout-legacy-source.py"),
            str(dest),
        ]
    )


def migration_build():
    ci_module().apt_install(["dpkg-dev", "imagemagick"])
    if os.environ.get("VERSION") != "v1.9.1":
        raise RuntimeError("Legacy migration package is valid only for v1.9.1")
    number = os.environ["VERSION_NUMBER"]
    binary = ROOT / "canonical/gitrun-x86_64-unknown-linux-gnu"
    if not binary.is_file() or not os.access(binary, os.X_OK):
        raise RuntimeError("Canonical GNU x86_64 server executable is missing")
    old = TEMP / "gitrun-v1.8.23-packaging"
    root = TEMP / "legacy-deb-root"
    out = TEMP / "migration-package"
    shutil.rmtree(root, ignore_errors=True)
    shutil.rmtree(out, ignore_errors=True)
    for d in (
        "DEBIAN",
        "usr/bin",
        "usr/libexec/gitrun",
        "usr/share/gitrun",
        "usr/share/doc/gitrun",
        "usr/share/applications",
    ):
        (root / d).mkdir(parents=True, exist_ok=True)
    out.mkdir()
    control = f"""Package: gitrun
Version: {number}
Section: devel
Priority: optional
Architecture: amd64
Maintainer: Vider06
Description: GitRun self-hosted GitHub Actions runner manager
 One-time migration package for existing GitRun 1.8.23 installations.
"""
    (root / "DEBIAN/control").write_text(control)
    install(binary, root / "usr/bin/gitrun", 0o755)
    install(
        old / "scripts/reinstall-latest.sh",
        root / "usr/libexec/gitrun/reinstall-latest.sh",
        0o755,
    )
    install(
        old / "scripts/uninstall.sh", root / "usr/libexec/gitrun/uninstall.sh", 0o755
    )
    install(ROOT / "packaging/gitrun-migration-prerm", root / "DEBIAN/prerm", 0o755)
    install(old / "packaging/gitrun-postinst", root / "DEBIAN/postinst", 0o755)
    run(["sh", "-n", str(root / "DEBIAN/prerm")])
    run(["sh", "-n", str(root / "DEBIAN/postinst")])
    for src, dst in (
        ("version.txt", "usr/share/gitrun/version.txt"),
        ("LICENSE", "usr/share/doc/gitrun/LICENSE"),
        ("README.md", "usr/share/doc/gitrun/README.md"),
        ("config/config.example.env", "usr/share/doc/gitrun/config.example.env"),
        (
            str(old / "packaging/gitrun.desktop"),
            "usr/share/applications/gitrun.desktop",
        ),
    ):
        install(ROOT / src if not Path(src).is_absolute() else src, root / dst, 0o644)
    for size in (32, 64, 128, 256, 512):
        source = old / f"assets/gitrun-icon-{size}.png"
        dest = root / f"usr/share/icons/hicolor/{size}x{size}/apps/gitrun.png"
        if not source.is_file() or source.stat().st_size == 0:
            raise RuntimeError("Missing legacy icon: " + str(source))
        dest.parent.mkdir(parents=True, exist_ok=True)
        run(
            [
                "convert",
                str(source),
                "-alpha",
                "on",
                "-define",
                "png:color-type=6",
                "PNG32:" + str(dest),
            ]
        )
    artifact = out / f"GitRun-{os.environ['VERSION']}-linux-x86_64-deb.deb"
    run(["dpkg-deb", "--build", "--root-owner-group", str(root), str(artifact)])
    for field, expected in (("Package", "gitrun"), ("Version", number)):
        if (
            run(["dpkg-deb", "-f", str(artifact), field], capture=True).stdout.strip()
            != expected
        ):
            raise RuntimeError("Migration DEB " + field + " mismatch")
    inspect = TEMP / "migration-control-inspect"
    shutil.rmtree(inspect, ignore_errors=True)
    run(["dpkg-deb", "-e", str(artifact), str(inspect)])
    run(["sh", "-n", str(inspect / "prerm")])
    prerm = (inspect / "prerm").read_text()
    if "in-favour" not in prerm or "gitrun-server" not in prerm:
        raise RuntimeError("Migration prerm does not protect upgrades to gitrun-server")
    mock = TEMP / "migration-prerm-mock"
    shutil.rmtree(mock, ignore_errors=True)
    mock.mkdir()
    log = TEMP / "migration-prerm-systemctl.log"
    log.write_text("")
    systemctl = mock / "systemctl"
    systemctl.write_text(
        '#!/bin/sh\nprintf \'%s\\n\' "$*" >> "$GITRUN_MIGRATION_SYSTEMCTL_LOG"\n'
    )
    systemctl.chmod(0o755)
    env = os.environ.copy()
    env["PATH"] = str(mock) + os.pathsep + env.get("PATH", "")
    env["GITRUN_MIGRATION_SYSTEMCTL_LOG"] = str(log)
    run(
        [str(inspect / "prerm"), "remove", "in-favour", "gitrun-server", number],
        env=env,
    )
    if log.stat().st_size:
        raise RuntimeError(
            "Migration prerm must not stop services when replacing gitrun-server"
        )
    run([str(inspect / "prerm"), "remove"], env=env)
    if "disable --now gitrun-gsr.service gitrun.service" not in log.read_text():
        raise RuntimeError("Migration prerm did not disable legacy services")
    extracted = TEMP / "legacy-package-inspect"
    shutil.rmtree(extracted, ignore_errors=True)
    run(["dpkg-deb", "-x", str(artifact), str(extracted)])
    for rel in ("usr/bin/gitrun", "usr/libexec/gitrun/reinstall-latest.sh"):
        if not os.access(extracted / rel, os.X_OK):
            raise RuntimeError("Migration package missing executable " + rel)
    (out / "SHA256SUMS").write_text(
        hashlib.sha256(artifact.read_bytes()).hexdigest() + "  " + artifact.name + "\n"
    )


def dashboard_stage():
    version = os.environ["VERSION"]
    arch = os.environ["DESKTOP_ARCH"]
    candidates = sorted((ROOT / "dashboard-input").rglob("*.AppImage"))
    if not candidates:
        raise RuntimeError("No Dashboard AppImage was downloaded")
    app = candidates[0]
    if not app.is_file() or app.stat().st_size == 0:
        raise RuntimeError("Dashboard AppImage is empty")
    run(["file", str(app)])
    stage = TEMP / "dashboard-stage"
    out = TEMP / "dashboard-package"
    shutil.rmtree(stage, ignore_errors=True)
    shutil.rmtree(out, ignore_errors=True)
    (stage / "opt/gitrun-desktop").mkdir(parents=True)
    (stage / "usr/share/applications").mkdir(parents=True)
    out.mkdir()
    install(app, stage / "opt/gitrun-desktop/GitRun.AppImage", 0o755)
    install(app, out / f"GitRun-Desktop-{version}-linux-{arch}.AppImage", 0o755)
    desktop = """[Desktop Entry]
Type=Application
Name=GitRun Desktop
Comment=GitRun desktop management interface
Exec=/opt/gitrun-desktop/GitRun.AppImage
Terminal=false
Categories=Development;System;
"""
    (stage / "usr/share/applications/gitrun-desktop.desktop").write_text(desktop)


def dashboard_gnu_packages():
    stage = TEMP / "dashboard-stage"
    out = TEMP / "dashboard-package"
    out.mkdir(exist_ok=True)
    if not (stage / "opt/gitrun-desktop/GitRun.AppImage").is_file():
        raise RuntimeError("Staged Dashboard AppImage missing")
    gobin = TEMP / "bin"
    gobin.mkdir(exist_ok=True)
    env = os.environ.copy()
    env["GOBIN"] = str(gobin)
    run(["go", "install", "github.com/goreleaser/nfpm/v2/cmd/nfpm@v2.48.0"], env=env)
    nfpm = gobin / "nfpm"
    config = {
        "name": "gitrun-desktop",
        "arch": os.environ["PACKAGE_ARCH"],
        "platform": "linux",
        "version": os.environ["VERSION_NUMBER"],
        "maintainer": "Vider06",
        "description": "GitRun Tauri Dashboard, independently installable from the server",
        "license": "Apache-2.0",
        "depends": ["libwebkit2gtk-4.1-0", "pkexec"],
        "overrides": {
            "rpm": {"depends": ["(webkit2gtk4.1 or libwebkit2gtk-4_1-0)", "polkit"]},
            "archlinux": {"depends": ["webkit2gtk-4.1", "polkit"]},
        },
        "contents": [
            {
                "src": str(stage / "opt/gitrun-desktop/GitRun.AppImage"),
                "dst": "/opt/gitrun-desktop/GitRun.AppImage",
                "file_info": {"mode": 0o755},
            },
            {
                "src": str(stage / "usr/share/applications/gitrun-desktop.desktop"),
                "dst": "/usr/share/applications/gitrun-desktop.desktop",
            },
        ],
    }
    cfg = TEMP / "dashboard-nfpm.yaml"
    write_yaml(cfg, config)
    version = os.environ["VERSION"]
    arch = os.environ["DESKTOP_ARCH"]
    number = os.environ["VERSION_NUMBER"]
    for fmt, pattern, suffix, extension in (
        ("deb", "gitrun-desktop_*.deb", "deb", "deb"),
        ("rpm", "gitrun-desktop-*.rpm", "rpm", "rpm"),
        ("archlinux", "gitrun-desktop-*.pkg.tar.zst", "archlinux", "pkg.tar.zst"),
    ):
        run(
            [
                str(nfpm),
                "package",
                "--config",
                str(cfg),
                "--packager",
                fmt,
                "--target",
                str(out),
            ]
        )
        matches = sorted(out.glob(pattern))
        if not matches:
            raise RuntimeError("nFPM did not create Dashboard " + fmt + " package")
        dest = out / f"GitRun-Desktop-{version}-linux-{arch}-{suffix}.{extension}"
        matches[0].replace(dest)
    deb = out / f"GitRun-Desktop-{version}-linux-{arch}-deb.deb"
    for field, expected in (("Package", "gitrun-desktop"), ("Version", number)):
        if (
            run(["dpkg-deb", "-f", str(deb), field], capture=True).stdout.strip()
            != expected
        ):
            raise RuntimeError("Dashboard DEB " + field + " mismatch")
    rpm = out / f"GitRun-Desktop-{version}-linux-{arch}-rpm.rpm"
    if (
        run(
            ["rpm", "-qp", "--queryformat", "%{NAME}", str(rpm)], capture=True
        ).stdout.strip()
        != "gitrun-desktop"
    ):
        raise RuntimeError("Dashboard RPM package name mismatch")
    requires = run(["rpm", "-qp", "--requires", str(rpm)], capture=True).stdout
    if "webkit2gtk4.1" not in requires or "libwebkit2gtk-4_1-0" not in requires:
        raise RuntimeError("Dashboard RPM WebKitGTK dependencies are incomplete")
    archpkg = out / f"GitRun-Desktop-{version}-linux-{arch}-archlinux.pkg.tar.zst"
    info = run(["tar", "--zstd", "-xOf", str(archpkg), ".PKGINFO"], capture=True).stdout
    if "pkgname = gitrun-desktop" not in info or "depend = webkit2gtk-4.1" not in info:
        raise RuntimeError("Dashboard Arch package metadata mismatch")
    sums = out / "SHA256SUMS"
    with sums.open("w") as stream:
        for p in sorted(out.iterdir()):
            if p.is_file() and p != sums:
                stream.write(
                    hashlib.sha256(p.read_bytes()).hexdigest() + "  " + p.name + "\n"
                )


def dashboard_musl_build():
    target = os.environ["TARGET"]
    distro = os.environ["MUSL_DISTRO"]
    image = os.environ["CONTAINER_IMAGE"]
    platform = os.environ["DOCKER_PLATFORM"]
    workspace = str(ROOT)
    cargo = ROOT / ".gitrun-cargo"
    targetdir = ROOT / "target"
    npmcache = ROOT / ".gitrun-npm-cache"
    for p in (cargo, targetdir, npmcache):
        p.mkdir(parents=True, exist_ok=True)
    number = os.environ["VERSION_NUMBER"]
    # Version metadata is prepared on the host checkout before the isolated build starts.
    for rel in (
        "crates/gitrun-dashboard-tauri/package.json",
        "crates/gitrun-dashboard-tauri/src-tauri/tauri.conf.json",
        "crates/gitrun-dashboard-tauri/package-lock.json",
    ):
        path = ROOT / rel
        data = json.loads(path.read_text())
        data["version"] = number
        if rel.endswith("package-lock.json"):
            data.setdefault("packages", {}).setdefault("", {})["version"] = number
        path.write_text(json.dumps(data, indent=2) + "\n")
    name = "gitrun-musl-dashboard-" + re.sub(r"[^a-zA-Z0-9_.-]", "-", target)
    envs = {
        "VERSION_NUMBER": number,
        "TARGET": target,
        "RUST_VERSION": os.environ["RUST_VERSION"],
        "MUSL_DISTRO": distro,
        "RUSTFLAGS": "-C target-feature=-crt-static",
        "CARGO_HOME": "/workspace/.gitrun-cargo",
        "CARGO_TARGET_DIR": "/workspace/target",
        "CARGO_INCREMENTAL": "0",
        "NPM_CONFIG_CACHE": "/workspace/.gitrun-npm-cache",
    }
    args = ["docker", "create", "--name", name, "--pull=always", "--platform", platform]
    for key, value in envs.items():
        args += ["--env", f"{key}={value}"]
    args += [
        "--volume",
        f"{workspace}:/workspace",
        "--workdir",
        "/workspace/crates/gitrun-dashboard-tauri",
        image,
        "sleep",
        "2147483647",
    ]
    container = run(args, capture=True).stdout.strip()
    if not container:
        raise RuntimeError("Docker did not return the musl build container ID")

    def dex(command, extra_env=None, capture=False):
        command_env = dict(envs)
        if extra_env:
            command_env.update(extra_env)
        call = ["docker", "exec"]
        for key, value in command_env.items():
            call += ["--env", f"{key}={value}"]
        call += [
            "--workdir",
            "/workspace/crates/gitrun-dashboard-tauri",
            container,
            *command,
        ]
        return run(call, capture=capture)

    try:
        run(["docker", "start", container])
        if distro == "alpine":
            dex(
                [
                    "apk",
                    "add",
                    "--no-cache",
                    "build-base",
                    "pkgconf",
                    "nodejs",
                    "npm",
                    "curl",
                    "wget",
                    "file",
                    "openssl-dev",
                    "webkit2gtk-4.1-dev",
                    "libayatana-appindicator-dev",
                    "librsvg",
                    "font-dejavu",
                    "imagemagick",
                    "openssl-libs-static",
                    "cairo-static",
                    "harfbuzz-static",
                    "glib-static",
                    "wayland-static",
                    "zlib-static",
                ]
            )
            rustup_home = "/usr/local/rustup"
        elif distro == "void":
            dex(["xbps-install", "-Suy"])
            dex(
                [
                    "xbps-install",
                    "-y",
                    "base-devel",
                    "pkg-config",
                    "nodejs",
                    "curl",
                    "ca-certificates",
                    "file",
                    "ImageMagick",
                    "libwebkit2gtk41-devel",
                    "libayatana-appindicator-devel",
                    "librsvg-devel",
                    "gtk+3-devel",
                    "openssl-devel",
                    "cairo-devel",
                    "harfbuzz-devel",
                    "glib-devel",
                    "wayland-devel",
                    "zlib-devel",
                ]
            )
            rustup_home = "/workspace/.gitrun-cargo/rustup"
            url = f"https://static.rust-lang.org/rustup/dist/{target}/rustup-init"
            fd, path = tempfile.mkstemp(prefix="rustup-init-")
            os.close(fd)
            local = Path(path)
            try:
                with urllib.request.urlopen(url, timeout=120) as response:
                    local.write_bytes(response.read())
                run(["docker", "cp", str(local), container + ":/tmp/rustup-init"])
            finally:
                local.unlink(missing_ok=True)
            dex(["chmod", "0755", "/tmp/rustup-init"], {"RUSTUP_HOME": rustup_home})
            dex(
                [
                    "/tmp/rustup-init",
                    "-y",
                    "--no-modify-path",
                    "--profile",
                    "minimal",
                    "--default-toolchain",
                    os.environ["RUST_VERSION"],
                    "--default-host",
                    target,
                ],
                {"RUSTUP_HOME": rustup_home},
            )
        else:
            raise RuntimeError("Unsupported MUSL_DISTRO: " + distro)
        extra = {
            "RUSTUP_HOME": rustup_home,
            "PATH": "/workspace/.gitrun-cargo/bin:/usr/local/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        }
        host = dex(["rustc", "-vV"], extra, capture=True).stdout
        host_match = re.search(r"(?m)^host: (.+)$", host)
        if not host_match or host_match.group(1) != target:
            raise RuntimeError("Container Rust host triple mismatch: " + host)
        rustver = dex(["rustc", "--version"], extra, capture=True).stdout
        if "rustc " + os.environ["RUST_VERSION"] + " " not in rustver:
            raise RuntimeError("Container Rust version mismatch: " + rustver)
        dex(
            [
                "pkg-config",
                "--exists",
                "gtk+-3.0",
                "webkit2gtk-4.1",
                "ayatana-appindicator3-0.1",
            ],
            extra,
        )
        dex(["node", "--version"], extra)
        dex(["npm", "--version"], extra)
        dex(["npm", "ci"], extra)
        icons = sorted(
            (ROOT / "crates/gitrun-dashboard-tauri/src-tauri/icons").glob("*.png")
        )
        for icon in icons:
            rel = str(icon.relative_to(ROOT / "crates/gitrun-dashboard-tauri"))
            tmpname = "/tmp/" + icon.name
            dex(
                [
                    "convert",
                    rel,
                    "-alpha",
                    "on",
                    "-define",
                    "png:color-type=6",
                    "PNG32:" + tmpname,
                ],
                extra,
            )
            fd, tmp = tempfile.mkstemp(suffix=".png")
            os.close(fd)
            Path(tmp).unlink()
            try:
                run(["docker", "cp", container + ":" + tmpname, tmp])
                Path(tmp).replace(icon)
                icon.chmod(0o644)
            finally:
                Path(tmp).unlink(missing_ok=True)
        dex(["npm", "run", "tauri", "build", "--", "--ci", "--no-bundle"], extra)
        binary = ROOT / "target/release/gitrun-dashboard-tauri"
        if not binary.is_file() or binary.stat().st_size == 0:
            raise RuntimeError("musl Dashboard binary was not produced")
        ldd = dex(
            ["ldd", "/workspace/target/release/gitrun-dashboard-tauri"],
            extra,
            capture=True,
        ).stdout
        if "not found" in ldd:
            raise RuntimeError(
                "musl Dashboard binary has unresolved shared libraries:\n" + ldd
            )
    finally:
        subprocess.run(
            ["docker", "rm", "-f", container],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )
    uid = os.getuid()
    gid = os.getgid()
    run(
        [
            "sudo",
            "chown",
            "-R",
            f"{uid}:{gid}",
            str(cargo),
            str(targetdir),
            str(npmcache),
        ]
    )
    out = TEMP / "dashboard-musl-canonical"
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir()
    install(
        ROOT / "target/release/gitrun-dashboard-tauri",
        out / f"GitRun-Desktop-{os.environ['VERSION']}-{target}.bin",
        0o755,
    )


def dashboard_musl_packages():
    binary = (
        ROOT
        / "canonical"
        / f"GitRun-Desktop-{os.environ['VERSION']}-{os.environ['TARGET']}.bin"
    )
    if not binary.is_file() or binary.stat().st_size == 0:
        raise RuntimeError("Downloaded musl Dashboard executable missing or empty")
    stage = TEMP / "dashboard-musl-stage"
    out = TEMP / "dashboard-package"
    shutil.rmtree(stage, ignore_errors=True)
    shutil.rmtree(out, ignore_errors=True)
    (stage / "usr/bin").mkdir(parents=True)
    (stage / "usr/share/applications").mkdir(parents=True)
    out.mkdir()
    install(binary, stage / "usr/bin/gitrun-desktop", 0o755)
    desktop = """[Desktop Entry]
Type=Application
Name=GitRun Desktop
Comment=GitRun desktop management interface
Exec=/usr/bin/gitrun-desktop
Terminal=false
Categories=Development;System;
"""
    (stage / "usr/share/applications/gitrun-desktop.desktop").write_text(desktop)
    gobin = TEMP / "bin"
    gobin.mkdir(exist_ok=True)
    env = os.environ.copy()
    env.update(GOBIN=str(gobin), GOPROXY="https://proxy.golang.org,direct")
    installed = False
    for attempt in range(1, 5):
        p = subprocess.run(
            ["go", "install", "github.com/goreleaser/nfpm/v2/cmd/nfpm@v2.48.0"],
            env=env,
            check=False,
        )
        if p.returncode == 0:
            installed = True
            break
        if attempt < 4:
            time.sleep(5 * attempt)
    if not installed:
        raise RuntimeError("Could not install pinned nFPM after four attempts")
    nfpm = gobin / "nfpm"
    number = os.environ["VERSION_NUMBER"]
    version = os.environ["VERSION"]
    config = {
        "name": "gitrun-desktop",
        "arch": os.environ["PACKAGE_ARCH"],
        "platform": "linux",
        "version": number,
        "maintainer": "Vider06",
        "description": "GitRun Tauri Dashboard for musl Linux, independently installable from the server",
        "license": "Apache-2.0",
        "depends": ["musl"],
        "overrides": {"apk": {"depends": ["musl", "webkit2gtk-4.1", "polkit"]}},
        "contents": [
            {
                "src": str(stage / "usr/bin/gitrun-desktop"),
                "dst": "/usr/bin/gitrun-desktop",
                "file_info": {"mode": 0o755},
            },
            {
                "src": str(stage / "usr/share/applications/gitrun-desktop.desktop"),
                "dst": "/usr/share/applications/gitrun-desktop.desktop",
            },
        ],
    }
    cfg = TEMP / "dashboard-musl-nfpm.yaml"
    write_yaml(cfg, config)
    if os.environ["DESKTOP_ARCH"] == "x86_64":
        run(
            [
                str(nfpm),
                "package",
                "--config",
                str(cfg),
                "--packager",
                "apk",
                "--target",
                str(out),
            ]
        )
        matches = sorted(out.glob("gitrun-desktop*.apk"))
        if not matches:
            raise RuntimeError("nFPM did not create musl Dashboard APK")
        apk = (
            out
            / f"GitRun-Desktop-{version}-linux-{os.environ['DESKTOP_ARCH']}-musl-apk.apk"
        )
        matches[0].replace(apk)
        if ".PKGINFO" not in run(["tar", "-tzf", str(apk)], capture=True).stdout:
            raise RuntimeError("musl Dashboard APK missing .PKGINFO")
    xstage = TEMP / "dashboard-xbps-stage"
    shutil.rmtree(xstage, ignore_errors=True)
    shutil.copytree(stage, xstage)
    xroot = TEMP / "xbps-static"
    shutil.rmtree(xroot, ignore_errors=True)
    xroot.mkdir()
    archive = TEMP / f"xbps-static-latest.{os.environ['XBPS_STATIC_ARCH']}-musl.tar.xz"
    url = f"https://repo-default.voidlinux.org/static/xbps-static-latest.{os.environ['XBPS_STATIC_ARCH']}-musl.tar.xz"
    with urllib.request.urlopen(url, timeout=120) as response:
        archive.write_bytes(response.read())
    run(["tar", "-xJf", str(archive), "-C", str(xroot)])
    base = xroot / "usr/bin"
    for name in ("xbps-create", "xbps-rindex", "xbps-query"):
        if not (base / name).is_file():
            raise RuntimeError("Static XBPS archive missing " + name)
    package_id = f"gitrun-desktop-{number}_1"
    run(
        [
            str(base / "xbps-create"),
            "-A",
            os.environ["XBPS_ARCH"],
            "-n",
            package_id,
            "-D",
            "musl libwebkit2gtk41 polkit",
            "-H",
            "https://github.com/Vider06/GitRun",
            "-l",
            "Apache-2.0",
            "-m",
            "Vider06",
            "-s",
            "GitRun Desktop for musl Linux",
            str(xstage),
        ],
        cwd=out,
    )
    matches = sorted(out.glob("gitrun-desktop*.xbps"))
    if not matches:
        raise RuntimeError("xbps-create did not produce the musl Dashboard package")
    xbps = (
        out
        / f"GitRun-Desktop-{version}-linux-{os.environ['DESKTOP_ARCH']}-musl-xbps.xbps"
    )
    matches[0].replace(xbps)
    run(
        [str(base / "xbps-rindex"), "-a", *map(str, sorted(out.glob("*.xbps")))],
        cwd=out,
    )
    deps = run(
        [str(base / "xbps-query"), "-R", f"--repository={out}", "-x", package_id],
        capture=True,
    ).stdout
    for required in ("musl", "libwebkit2gtk41", "polkit"):
        if required not in deps:
            raise RuntimeError("XBPS package dependency missing: " + required)
    sums = out / "SHA256SUMS"
    with sums.open("w") as stream:
        for p in sorted(out.iterdir()):
            if p.is_file() and p != sums:
                stream.write(
                    hashlib.sha256(p.read_bytes()).hexdigest() + "  " + p.name + "\n"
                )


if __name__ == "__main__":
    actions = {
        "dashboard-musl-packages": dashboard_musl_packages,
        "dashboard-musl-build": dashboard_musl_build,
        "server-build": server_build,
        "server-audit": server_audit,
        "migration-checkout": migration_checkout,
        "migration-build": migration_build,
        "dashboard-stage": dashboard_stage,
        "dashboard-gnu-packages": dashboard_gnu_packages,
    }
    if len(sys.argv) != 2 or sys.argv[1] not in actions:
        raise SystemExit("usage: ci-packaging.py " + "|".join(actions))
    actions[sys.argv[1]]()
