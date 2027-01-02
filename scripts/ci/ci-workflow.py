#!/usr/bin/env python3
"""Python-owned implementations of core GitRun CI workflow operations."""

import email.utils
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import queue
import signal
import time
import urllib.error
import urllib.request
from datetime import datetime, timezone
from pathlib import Path

print(
    f"[DIAGNOSTIC] Python started | script={Path(__file__).name} "
    f"| monotonic={time.monotonic():.6f}",
    flush=True,
)

ROOT = Path(os.environ.get("GITHUB_WORKSPACE", Path.cwd())).resolve()


def ghfile(var, data):
    p = os.getenv(var)
    if p:
        with open(p, "a", encoding="utf-8") as f:
            f.write(data)


def run(args, env=None, check=True, capture=False, cwd=ROOT):
    print("+", " ".join(args), flush=True)
    child_env = env
    if args and Path(str(args[0])).name.startswith("python"):
        print(
            f"[DIAGNOSTIC] Python subprocess invoked | script={args[1] if len(args) > 1 else '<module>'} "
            f"| monotonic={time.monotonic():.6f}",
            flush=True,
        )
        child_env = os.environ.copy() if env is None else env.copy()
        child_env["PYTHONUNBUFFERED"] = "1"
    p = subprocess.run(
        args, cwd=cwd, env=child_env, text=True, capture_output=capture, check=False
    )
    if check and p.returncode:
        raise subprocess.CalledProcessError(p.returncode, args)
    return p


def bootstrap():
    runner_temp = Path(os.environ["RUNNER_TEMP"])
    minimum_free_bytes = 1024 * 1024 * 1024
    for label, path in (("workspace", ROOT), ("RUNNER_TEMP", runner_temp)):
        try:
            free_bytes = shutil.disk_usage(path).free
        except OSError as error:
            raise RuntimeError(
                f"cannot inspect free disk space for {label} at {path}: {error}"
            ) from error
        if free_bytes < minimum_free_bytes:
            raise RuntimeError(
                f"{label} at {path} has only {free_bytes} free bytes; at least 1 GiB is required before CI bootstrap"
            )
    ci_dir = runner_temp / "gitrun-ci"
    paths = {
        "CI_DIR": ci_dir,
        "CI_LOGS": ci_dir / "logs",
        "CI_STEPS": ci_dir / "steps.tsv",
        "CI_CACHES": ci_dir / "caches.tsv",
        "CI_CHECKS": ci_dir / "checks.tsv",
        "CI_ANNOT": ci_dir / "annotations.txt",
        "CI_TAILS": ci_dir / "tails.txt",
        "CI_DETAILS": ci_dir / "details.md",
    }
    paths["CI_LOGS"].mkdir(parents=True, exist_ok=True)
    shutil.copy2(ROOT / "scripts/ci/ci-lib.sh", runner_temp / "ci-lib.sh")
    for name in (
        "CI_STEPS",
        "CI_CACHES",
        "CI_CHECKS",
        "CI_ANNOT",
        "CI_TAILS",
        "CI_DETAILS",
    ):
        paths[name].touch(exist_ok=True)
    now = int(time.time())
    (ci_dir / "t0").write_text(f"{now}\n", encoding="utf-8")
    (ci_dir / "started_at").write_text(
        datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ") + "\n",
        encoding="utf-8",
    )
    ghfile("GITHUB_ENV", "".join(f"{name}={path}\n" for name, path in paths.items()))
    print("GitRun CI bootstrap")
    print(
        f"Runner: {os.getenv('RUNNER_NAME', 'unknown')} ({os.getenv('RUNNER_OS', 'unknown')}/{os.getenv('RUNNER_ARCH', 'unknown')})"
    )
    print(f"Workspace: {ROOT}")
    print(f"Python: {sys.version.split()[0]}")
    jq = shutil.which("jq")
    if jq is None:
        arch = os.getenv("RUNNER_ARCH", "X64").lower()
        assets = {
            "x64": (
                "https://github.com/jqlang/jq/releases/download/jq-1.8.2/jq-linux-amd64",
                "".join(
                    (
                        "b1c22172",
                        "dd303f3b",
                        "e49e935a",
                        "a56aa48a",
                        "8b7a46e0",
                        "bc838b49",
                        "97d3bb45",
                        "1495870f",
                    )
                ),
            ),
            "arm64": (
                "https://github.com/jqlang/jq/releases/download/jq-1.8.2/jq-linux-arm64",
                "".join(
                    (
                        "8b85c817",
                        "833814dd",
                        "ca00a144",
                        "c3370554",
                        "6355afcc",
                        "f0cf39b1",
                        "88f3cdb4",
                        "8b852309",
                    )
                ),
            ),
        }
        if arch not in assets:
            raise RuntimeError(
                f"jq bootstrap does not support runner architecture {arch}"
            )
        url, digest = assets[arch]
        jq = ensure_pinned_tool("jq", "1.8.2", url, digest)
    ghfile("GITHUB_PATH", str(Path(jq).parent) + "\n")
    print(f"jq: {jq}")
    install_yaml_parser()


def start_clock():
    now = int(time.time())
    ghfile("GITHUB_ENV", f"GITRUN_JOB_STARTED={now}\n")
    ghfile(
        "GITHUB_ENV",
        f"GITRUN_JOB_STARTED_UTC={datetime.now(timezone.utc):%Y-%m-%dT%H:%M:%SZ}\n",
    )


def verify_variables():
    names = (
        "GITRUN_CI_CACHE_SAVE_PR",
        "GITRUN_CI_FRESH_CACHE",
        "GITRUN_CI_VERBOSE",
        "GITRUN_CI_UPLOAD_ARTIFACTS",
        "GITRUN_UPLOAD_LOG_ARTIFACTS",
        "GITRUN_RUNNER_MODE",
        "GITRUN_CI_FULL_RUN",
        "GITRUN_CI_GC_DRY_RUN",
    )
    rows = ["| Variable | Current repository value |", "|---|---|"] + [
        f"| {n} | {os.getenv(n) or '<unset>'} |" for n in names
    ]
    table = "\n".join(rows) + "\n"
    print("### Repository CI variables\n\n" + table)
    temp = Path(os.getenv("RUNNER_TEMP", tempfile.gettempdir()))
    temp.mkdir(parents=True, exist_ok=True)
    (temp / "gitrun-variables-details.md").write_text(table, encoding="utf-8")
    started = int(os.getenv("GITRUN_JOB_STARTED", str(int(time.time()))))
    ghfile("GITHUB_ENV", f"GITRUN_VERIFY_SECS={int(time.time()) - started}\n")


def detect():
    files = run(["git", "ls-files"], capture=True).stdout.splitlines()

    def has(pattern):
        return any(re.search(pattern, path) for path in files)

    vals = {
        "rust": has(r"^Cargo\.toml$"),
        "python": has(r"\.py$"),
        "powershell": has(r"\.ps1$"),
        "node": has(r"(^|/)package\.json$"),
        "shell": has(r"\.sh$"),
        "workflows": has(r"^\.github/workflows/[^/]+\.ya?ml$"),
        "dockerfiles": has(r"(^|/)Dockerfile[^/]*$"),
    }
    docker_cfg = has(r"^docker-compose\.ya?ml$|^docker/([^/]+/)*Dockerfile[^/]*$")
    tauri = has(r"^crates/gitrun-dashboard-tauri/src-tauri/Cargo\.toml$") and has(
        r"^crates/gitrun-dashboard-tauri/package\.json$"
    )
    docker = False
    if docker_cfg:
        docker = (
            shutil.which("docker") is not None
            and Path("/var/run/docker.sock").is_socket()
        )
        if docker:
            docker = run(["docker", "info"], check=False).returncode == 0
        if not docker:
            print(
                f"::warning::Docker files exist but no usable daemon is available on {os.getenv('RUNNER_NAME', 'unknown')}."
            )
    docs = False
    if os.getenv("EVENT") == "pull_request" and os.getenv("FULL_RUN") != "true":
        p = run(
            ["git", "diff", "--name-only", "HEAD^1", "HEAD"], check=False, capture=True
        )
        ex = re.compile(
            r"^(docs/|LICENSE|CODEOWNERS|\.github/(ISSUE_TEMPLATE|PULL_REQUEST_TEMPLATE)/)|\.(md|mdx|txt|rst)$"
        )
        if (
            p.returncode == 0
            and p.stdout.strip()
            and all(ex.search(x) for x in p.stdout.splitlines())
        ):
            docs = True
            for k in ("rust", "python", "node"):
                vals[k] = False
            tauri = docker = False
            print(
                "::notice::docs-only pull request: Rust, Python, Node, Tauri and Docker jobs are skipped (use full_run to force)"
            )
    vals.update(docker=docker, tauri=tauri, docs_only=docs)
    for k, v in vals.items():
        print(f"{k}={'true' if v else 'false'}")
    ghfile(
        "GITHUB_OUTPUT",
        "".join(f"{k}={'true' if v else 'false'}\n" for k, v in vals.items()),
    )
    lines = ["### Detected components", "", "| Component | Active |", "|---|---|"] + [
        f"| {k} | {'yes' if v else 'no'} |" for k, v in vals.items()
    ]
    ghfile("GITHUB_STEP_SUMMARY", "\n".join(lines) + "\n\n")


def configure_rust():
    root = ROOT / ".gitrun-ci"
    (root / "cargo").mkdir(parents=True, exist_ok=True)
    (root / "rustup").mkdir(parents=True, exist_ok=True)
    tmp = Path(os.environ["RUNNER_TEMP"]) / "tmp"
    tmp.mkdir(parents=True, exist_ok=True)
    vals = {
        "CARGO_HOME": root / "cargo",
        "RUSTUP_HOME": root / "rustup",
        "TMPDIR": tmp,
        "RUSTUP_TOOLCHAIN": os.environ["RUST_VERSION"],
    }
    ghfile("GITHUB_ENV", "".join(f"{k}={v}\n" for k, v in vals.items()))
    ghfile("GITHUB_PATH", str(root / "cargo" / "bin") + "\n")


def install_rust():
    bindir = Path(os.environ["CARGO_HOME"]) / "bin"
    bindir.mkdir(parents=True, exist_ok=True)
    cache_note(
        "toolchain",
        os.getenv("TC_KEY", ""),
        os.getenv("TC_MATCH", ""),
        os.environ["RUSTUP_HOME"],
    )
    cache_note(
        "cargo-registry",
        os.getenv("REG_KEY", ""),
        os.getenv("REG_MATCH", ""),
        Path(os.environ["CARGO_HOME"]) / "registry",
    )
    env = os.environ.copy()
    env["PATH"] = str(bindir) + os.pathsep + env.get("PATH", "")
    if shutil.which("rustup", path=env["PATH"]) is None:
        target_map = {
            ("Linux", "X64"): "x86_64-unknown-linux-gnu",
            ("Linux", "ARM64"): "aarch64-unknown-linux-gnu",
        }
        host = target_map.get(
            (os.getenv("RUNNER_OS", "Linux"), os.getenv("RUNNER_ARCH", "X64"))
        )
        if not host:
            raise RuntimeError(
                f"Unsupported rustup bootstrap host: {os.getenv('RUNNER_OS')}/{os.getenv('RUNNER_ARCH')}"
            )
        installer = Path(os.environ["RUNNER_TEMP"]) / "rustup-init"
        url = f"https://static.rust-lang.org/rustup/dist/{host}/rustup-init"
        with urllib.request.urlopen(url, timeout=60) as response:
            installer.write_bytes(response.read())
        installer.chmod(0o755)
        env["RUSTUP_INIT_SKIP_PATH_CHECK"] = "yes"
        run(
            [
                str(installer),
                "-y",
                "--profile",
                "minimal",
                "--default-toolchain",
                "none",
                "--no-modify-path",
            ],
            env,
        )
    args = [
        "rustup",
        "toolchain",
        "install",
        os.environ["RUST_VERSION"],
        "--profile",
        "minimal",
        "--no-self-update",
    ]
    for c in filter(None, os.getenv("RUST_COMPONENTS", "").split(",")):
        args += ["-c", c]
    run(args, env)
    run(["rustup", "default", os.environ["RUST_VERSION"]], env)
    if (ROOT / "rust-toolchain").exists() or (ROOT / "rust-toolchain.toml").exists():
        print("::notice::CI RUSTUP_TOOLCHAIN overrides the repository toolchain file")
    run(["rustc", "-vV"], env)
    run(["cargo", "--version"], env)


def tracked_hash(pathspecs):
    p = run(["git", "ls-files", "-z", "--", *pathspecs], capture=True)
    paths = sorted((x for x in p.stdout.split("\0") if x), key=os.fsencode)
    digest = __import__("hashlib").sha256()
    count = 0
    for name in paths:
        path = ROOT / name
        if not path.is_file():
            continue
        content = __import__("hashlib").sha256(path.read_bytes()).hexdigest()
        digest.update(os.fsencode(name) + b"\0" + content.encode("ascii") + b"\0")
        count += 1
    return digest.hexdigest() if count else ""


def cargo_console_text(output):
    """Return useful Cargo output while excluding verbose compiler/build events."""
    rendered_lines = []
    for line in output.splitlines(keepends=True):
        if re.match(r"^Running .*/rustc(?:\s|$)", line):
            continue
        try:
            item = json.loads(line)
        except ValueError:
            rendered_lines.append(line)
            continue
        if not isinstance(item, dict):
            rendered_lines.append(line)
            continue
        if item.get("reason") == "compiler-message":
            rendered = (item.get("message") or {}).get("rendered") or ""
            if rendered:
                rendered_lines.append(
                    rendered if rendered.endswith("\n") else rendered + "\n"
                )
        elif item.get("reason") not in (
            "compiler-artifact",
            "build-script-executed",
            "build-finished",
        ):
            rendered_lines.append(line)
    return "".join(rendered_lines)


def cargo_console_output(output):
    """Print useful Cargo output without verbose rustc commands or build-event JSON."""
    print(cargo_console_text(output), end="")


def run_cargo_group(commands):
    failed = False
    for label, args in commands:
        started = time.monotonic()
        slug = re.sub(r"[^A-Za-z0-9._-]", "_", label)
        logdir = Path(
            os.getenv(
                "CI_LOGS",
                Path(os.getenv("RUNNER_TEMP", tempfile.gettempdir()))
                / "gitrun-ci"
                / "logs",
            )
        )
        logdir.mkdir(parents=True, exist_ok=True)
        process = subprocess.Popen(
            args,
            cwd=ROOT,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            bufsize=1,
        )
        output = []
        assert process.stdout
        is_cargo = bool(args) and Path(str(args[0])).name == "cargo"
        for line in process.stdout:
            output.append(line)
            # Stream useful output immediately. Cargo's JSON build events are
            # filtered per line, preserving rendered compiler diagnostics
            # without flooding Actions logs with artifact metadata.
            rendered = cargo_console_text(line) if is_cargo else line
            if rendered:
                print(rendered, end="", flush=True)
        return_code = process.wait()
        data = "".join(output)
        (logdir / (slug + ".log")).write_text(data, encoding="utf-8")
        if any("message-format=json" in arg for arg in args):
            cargo_json_annotations(data, render=False)
        elapsed = int(time.monotonic() - started)
        succeeded = return_code == 0
        if not succeeded:
            failed = True
        print(
            f"::{'notice' if succeeded else 'error'} title={label}::"
            f"{'passed' if succeeded else f'exit code {return_code}'}"
        )
        if os.getenv("CI_STEPS"):
            with open(os.environ["CI_STEPS"], "a", encoding="utf-8") as stream:
                stream.write(f"{label}\t{'ok' if succeeded else 'fail'}\t{elapsed}\n")
        if not succeeded and os.getenv("CI_TAILS"):
            with open(os.environ["CI_TAILS"], "a", encoding="utf-8") as stream:
                stream.write(
                    f"### {label} (exit {return_code})\n"
                    + "\n".join(
                        (
                            cargo_console_text(data)
                            if args and Path(str(args[0])).name == "cargo"
                            else data
                        ).splitlines()[-25:]
                    )
                    + "\n"
                )
    return not failed


def rust_lint():
    common = [
        "--workspace",
        "--exclude",
        "gitrun-dashboard-tauri",
        "--exclude",
        "gitrun-recovery",
        "--exclude",
        "gitrun-management",
        "--all-features",
        "--locked",
    ]
    commands = [
        ("cargo fmt --check", ["cargo", "fmt", "--all", "--", "--check"]),
        (
            "cargo clippy (-D warnings)",
            [
                "cargo",
                "clippy",
                *common,
                "--all-targets",
                "--message-format=json-diagnostic-rendered-ansi",
                "--",
                "-D",
                "warnings",
            ],
        ),
        (
            "cargo doc --no-deps",
            [
                "cargo",
                "doc",
                *common,
                "--no-deps",
                "--message-format=json-diagnostic-rendered-ansi",
            ],
        ),
        (
            "cargo clippy shared management backend (headless)",
            [
                "cargo",
                "clippy",
                "--locked",
                "-p",
                "gitrun-management",
                "--no-default-features",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ],
        ),
        (
            "cargo doc shared management backend (headless)",
            [
                "cargo",
                "doc",
                "--locked",
                "-p",
                "gitrun-management",
                "--no-default-features",
                "--no-deps",
            ],
        ),
    ]
    if not run_cargo_group(commands):
        raise SystemExit(1)


def supervised_execute_e2e():
    # The supervisor deliberately starts as root and drops its tracee to the
    # dedicated runner account. Compile as the normal CI user, then execute
    # only the already-built test binary with sudo so Cargo caches stay owned
    # by the CI user.
    run(
        [
            "sudo",
            "-n",
            "sh",
            "-c",
            "getent passwd runner >/dev/null || "
            "useradd --system --no-create-home --shell /usr/sbin/nologin runner",
        ]
    )
    result = run(
        [
            "cargo",
            "test",
            "--locked",
            "-p",
            "gitrun-gsr",
            "--no-run",
            "--message-format=json",
        ],
        capture=True,
    )
    executable = None
    for line in result.stdout.splitlines():
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            continue
        target = message.get("target", {})
        if (
            message.get("reason") == "compiler-artifact"
            and target.get("test") is True
            and target.get("name") == "gitrun_gsr"
            and message.get("executable")
        ):
            executable = message["executable"]
            break
    if not executable:
        raise RuntimeError("Cargo did not report the gitrun-gsr unit-test executable")
    # Run each privileged ptrace integration test independently. This
    # identifies a stalled supervisor scenario precisely and bounds the
    # regression gate instead of leaving the self-hosted runner occupied.
    for test_name in (
        "supervisor_denies_blacklisted_descendant_exec",
        "supervisor_rejects_seccomp_filter_installation_through_both_interfaces",
    ):
        if not run_logged(
            f"GSR privileged supervisor E2E: {test_name}",
            [
                "timeout",
                "--signal=TERM",
                "--kill-after=5s",
                "120s",
                "sudo",
                "-n",
                executable,
                f"exec_supervisor::command_validation_tests::{test_name}",
                "--exact",
                "--ignored",
                "--test-threads=1",
                "--nocapture",
            ],
            timeout=135,
        ):
            raise SystemExit(1)


def docker_supervised_execute_e2e():
    if not Path("/var/run/docker.sock").is_socket():
        raise RuntimeError("Docker socket is unavailable for supervised Execute E2E")
    run(["docker", "info"])
    run(["cargo", "build", "--locked", "-p", "gitrun-gsr", "--bin", "gitrun-gsr-agent"])

    with tempfile.TemporaryDirectory(prefix="gitrun-docker-exec-e2e-") as temporary:
        context = Path(temporary)
        shutil.copy2(
            ROOT / "target/debug/gitrun-gsr-agent", context / "gitrun-gsr-agent"
        )
        (context / "gsr-policy.env").write_text(
            "\n".join(
                [
                    "GITRUN_GSR_COMMAND_POLICY_ENABLED=true",
                    "GITRUN_GSR_ALLOW_UNSAFE_RUNNER=false",
                    "GITRUN_GSR_COMMAND_BASELINE_BLACKLIST_ENABLED=false",
                    "GITRUN_GSR_COMMAND_BLACKLIST_ENABLED=true",
                    "GITRUN_GSR_COMMAND_BLACKLIST=/tmp/gitrun-blocked-child",
                    "GITRUN_GSR_COMMAND_WHITELIST_ENABLED=false",
                    "GITRUN_GSR_COMMAND_WHITELIST=",
                    "GITRUN_GSR_VIOLATION_ACTION=kill",
                    "",
                ]
            ),
            encoding="utf-8",
        )
        (context / "blocked-child").write_text(
            "#!/bin/sh\ntouch /tmp/gitrun-blocked-child-ran\n",
            encoding="utf-8",
        )
        (context / "Dockerfile").write_text(
            "\n".join(
                [
                    "FROM node:26.15.0-trixie@sha256:86c78f34c538c01f3b2ee47fdb39fddf7992152d7abf9a4623884ff886731689",
                    'LABEL org.gitrun.gsr-supervisor-protocol="1"',
                    "COPY gitrun-gsr-agent /usr/local/bin/gitrun-gsr-agent",
                    "COPY gsr-policy.env /tmp/gsr-policy.env",
                    "COPY blocked-child /tmp/gitrun-blocked-child",
                    "RUN apt-get update && apt-get install -y --no-install-recommends python3 && rm -rf /var/lib/apt/lists/*"
                    " && mkdir -p /home/runner /run/gitrun"
                    " && printf 'runner:x:1001:1001:runner:/home/runner:/usr/sbin/nologin\\n' >> /etc/passwd"
                    " && printf 'runner:x:1001:\\n' >> /etc/group"
                    " && chown -R runner:runner /home/runner"
                    " && install -o root -g root -m 0444 /tmp/gsr-policy.env /run/gitrun/gsr-policy.env"
                    " && chown root:root /run/gitrun"
                    " && chmod 0755 /run/gitrun"
                    " && chmod 0755 /usr/local/bin/gitrun-gsr-agent /tmp/gitrun-blocked-child",
                    'CMD ["sleep", "infinity"]',
                    "",
                ]
            ),
            encoding="utf-8",
        )

        invocation_id = os.urandom(8).hex()
        image = f"gitrun-gsr-docker-e2e:ci-{invocation_id}"
        container = f"gitrun-gsr-docker-e2e-{invocation_id}"
        image_built = False
        container_created = False
        try:
            run(["docker", "build", "--pull", "-t", image, str(context)])
            image_built = True
            # docker run can create the container and still return a failure;
            # always attempt removal of this unique name in the finally block.
            container_created = True
            run(
                [
                    "docker",
                    "run",
                    "-d",
                    "--name",
                    container,
                    "--cap-add",
                    "SYS_PTRACE",
                    "--security-opt",
                    "seccomp=unconfined",
                    image,
                ]
            )
            result = run(
                [
                    "cargo",
                    "test",
                    "--locked",
                    "-p",
                    "gitrun-scheduler",
                    "--no-run",
                    "--message-format=json",
                ],
                capture=True,
            )
            executable = None
            for line in result.stdout.splitlines():
                try:
                    message = json.loads(line)
                except json.JSONDecodeError:
                    continue
                target = message.get("target", {})
                if (
                    message.get("reason") == "compiler-artifact"
                    and target.get("test") is True
                    and target.get("name") == "gitrun_scheduler"
                    and message.get("executable")
                ):
                    executable = message["executable"]
                    break
            if not executable:
                raise RuntimeError(
                    "Cargo did not report the gitrun-scheduler test executable"
                )
            test_env = os.environ.copy()
            test_env["GITRUN_DOCKER_EXEC_E2E_CONTAINER"] = container
            run(
                [
                    executable,
                    "--exact",
                    "docker::tests::supervised_docker_execute_wrappers_enforce_descendant_policy",
                    "--ignored",
                    "--nocapture",
                ],
                env=test_env,
            )
        finally:
            if container_created:
                run(["docker", "rm", "-f", container], check=False)
            if image_built:
                run(["docker", "image", "rm", image], check=False)


def security_regression():
    tests = [
        (
            "GSR supervised Execute argument validation regression tests",
            ["cargo", "test", "--locked", "-p", "gitrun-gsr", "supervised_command_"],
        ),
        (
            "GSR execution supervisor regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-gsr",
                "exec_supervisor::",
            ],
        ),
        (
            "GitDockRun Docker execution backend regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "docker::tests",
            ],
        ),
        (
            "Command-policy case-sensitive whitelist and case-insensitive blacklist regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-core",
                "whitelist_argument_matching_preserves_case_sensitive_operations",
            ],
        ),
        (
            "Structured executable and argv whitelist regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-core",
                "structured_whitelist_never_uses_argv0_as_an_operational_argument",
            ],
        ),
        (
            "Structured direct-command argument prefix regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-core",
                "whitelist_multiword_pattern_matches_executable_and_initial_arguments",
            ],
        ),
        (
            "Command-policy case-insensitive blacklist regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-core",
                "blacklist_matching_remains_case_insensitive",
            ],
        ),
        (
            "CLI automatic log-export symlink and private-directory regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-cli",
                "automatic_export",
            ],
        ),
        (
            "Quota-backed runner-home storage regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "runner_home_storage::tests",
            ],
        ),
        (
            "GitDockRun bounded target extraction and validation regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "dock_routing_metadata",
            ],
        ),
        (
            "GTUU signed runner-image digest pinning regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "gtuu_startup::runner_image_pinning_tests",
            ],
        ),
        (
            "GTUU startup persisted release-policy regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "gtuu_startup::startup_update_policy_tests",
            ],
        ),
        (
            "Scheduler DockRegistry regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "dock_registry::tests",
            ],
        ),
        (
            "Legacy trusted-file atomic migration regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-setup",
                "legacy_trusted_file_migration",
            ],
        ),
        (
            "Scheduler VM regression tests",
            ["cargo", "test", "--locked", "-p", "gitrun-scheduler", "vm::tests"],
        ),
        (
            "Scheduler VM resolution regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "vm_resolution::tests",
            ],
        ),
        (
            "Scheduler multi-backend runner inventory and immutable identity regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "backend_runner_inventory_tests",
            ],
        ),
        (
            "Scheduler remote backend capacity regression test",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "inventoried_remote_backend_runner_counts_toward_global_maximum",
            ],
        ),
        (
            "Docker runner automatic restart policy regression test",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "docker::tests::runner_restart_policy_is_always_disabled_for_persistent_and_ephemeral_runners",
            ],
        ),
        (
            "Scheduler clean runner recreation cooldown regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "reconcile::tests::unresponsive_runner_waits_for_cooldown_before_clean_recreation",
            ],
        ),
        (
            "Scheduler transitional runner clean recreation regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "reconcile::tests::transitional_container_with_online_registration_waits_for_cooldown",
            ],
        ),
        (
            "Scheduler workflow-validation console log escaping regression test",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "console_log_field_escapes_control_characters_without_losing_printable_text",
            ],
        ),
        (
            "Runner privileged bootstrap PATH regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-setup",
                "runner_entrypoint_uses_trusted_path",
            ],
        ),
        (
            "Workbench toolchain ownership regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-setup",
                "every_catalogued_runner_image_protects_executable_toolchain_roots",
            ],
        ),
        (
            "Updater atomic restore private-file regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-updater",
                "atomic_replace_restores_file",
            ],
        ),
        (
            "Updater private temporary-file regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-updater",
                "private_new_file",
            ],
        ),
        (
            "Updater durable-copy permission regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-updater",
                "durable_copy_is_private",
            ],
        ),
        (
            "Premade Dockerfile immutable URL path validation regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-updater",
                "premade_dockerfile",
            ],
        ),
        ("GSR security tests", ["cargo", "test", "--locked", "-p", "gitrun-gsr"]),
        ("Vault security tests", ["cargo", "test", "--locked", "-p", "gitrun-vault"]),
    ]
    tests.append(
        (
            "Privileged setup request parser injection regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-cli",
                "privileged_setup_request_parser_tests",
            ],
        )
    )
    tests.append(
        (
            "GitHub App private-key canonical path security regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-setup",
                "github_app_key_path_security_tests",
            ],
        )
    )
    tests.append(
        (
            "Vault stale-handle transaction regression test",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-vault",
                "stale_vault_handles_merge_concurrent_scoped_mutations",
            ],
        )
    )
    tests.append(
        (
            "Privileged JSON backup ancestry rejection regression test",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-updater",
                "privileged_json_backup_scan_rejects_untrusted_directory_ancestry",
            ],
        )
    )
    tests.append(
        (
            "Bootstrap vault directory symlink rejection regression test",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-setup",
                "ensure_directory_rejects_symlink_without_changing_target_permissions",
            ],
        )
    )
    tests.append(
        (
            "Legacy config ownership promotion ordering regression test",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-setup",
                "legacy_config_is_not_promoted_before_state_path_validation_and_migration",
            ],
        )
    )
    tests.append(
        (
            "Vault log Aho-Corasick and bounded-pattern/output regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "vault_log_redaction_tests",
            ],
        )
    )
    tests.append(
        (
            "GitRegisterRun permanent registration ownership regression test",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "permanent_register_upsert_preserves_other_repository_ownership",
            ],
        )
    )
    tests.append(
        (
            "GitDockRun host mounts require single-use runner regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "mount_rejects_reusable_runner_before_host_attach",
            ],
        )
    )
    tests.append(
        (
            "GitInstallRun operation-to-package-manager dispatch regression tests",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-scheduler",
                "package_operation_dispatch_tests",
            ],
        )
    )
    if not run_cargo_group(tests):
        raise SystemExit(1)
    supervised_execute_e2e()
    docker_supervised_execute_e2e()


def watchdog_regression():
    tests = [
        (
            "GSR watchdog and security event tests",
            ["cargo", "test", "--locked", "-p", "gitrun-gsr"],
        ),
        (
            "Build the packaged CLI entrypoint",
            ["cargo", "build", "--locked", "-p", "gitrun-cli", "--bin", "gitrun"],
        ),
        (
            "Inject a real child-process exit into the GSR watchdog",
            [
                sys.executable,
                "scripts/test-runtime-contracts.py",
                "target/debug/gitrun",
            ],
        ),
    ]
    if not run_cargo_group(tests):
        raise SystemExit(1)


def runtime_contracts():
    tests = [
        (
            "Example environment parses with the runtime loader",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-core",
                "example_env_file_parses_and_validates_with_runtime_loader",
            ],
        ),
        (
            "Example environment variables have runtime owners",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-core",
                "example_env_keys_have_runtime_consumers_or_explicit_external_owners",
            ],
        ),
        (
            "Setup-generated environment and service contracts",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-setup",
                "generated_bootstrap_env_parses_and_validates_with_runtime_loader",
            ],
        ),
        (
            "Setup installs the shared CLI, watchdog and Control Manager",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-setup",
                "installed_services_share_the_single_gitrun_binary_and_start_separate_watchdog",
            ],
        ),
        (
            "Partial dashboard repository settings use safe defaults",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-core",
                "dashboard_partial_repository_settings_deserialize_with_safe_defaults",
            ],
        ),
        (
            "Management backend build version follows version.txt",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-management",
                "--no-default-features",
                "management_build_version_matches_workspace_version_txt",
            ],
        ),
        (
            "Control Manager IPC validates requests and enforces confirmations",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-management",
                "--no-default-features",
                "backend::control_manager::tests",
                "--",
                "--nocapture",
            ],
        ),
        (
            "Manage routes reads and writes through Control Manager IPC",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-cli",
                "control_manager_routing_tests",
                "--",
                "--nocapture",
            ],
        ),
        (
            "CLI doctor reads protected configuration through Control Manager IPC",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-cli",
                "control_manager_cli_routing_tests",
                "--",
                "--nocapture",
            ],
        ),
        (
            "Validate systemd unit syntax and service command alignment",
            [sys.executable, "scripts/ci/check-systemd-units.py"],
        ),
    ]
    if not run_cargo_group(tests):
        raise SystemExit(1)


def cache_key_family(key):
    key = re.sub(r"-run[0-9]+-attempt[0-9]+$", "", key)
    if "-target-img" in key:
        return re.sub(r"-man[^-]+-[^-]+-prof", "-prof", key)
    return re.sub(r"-[^-]+$", "", key)


def selftest():
    keys = [
        "gitrun-e1-Linux-X64-target-imgdeadbeef-rustc1.99.0-cfg12345678-man11111111-lock11111111-profaaaaaaaa-rust-lint",
        "gitrun-e1-Linux-X64-target-imgdeadbeef-rustc1.99.0-cfg12345678-man22222222-lock22222222-profaaaaaaaa-rust-lint",
        "gitrun-e1-Linux-X64-target-imgdeadbeef-rustc1.99.0-cfg12345678-man22222222-lock22222222-profaaaaaaaa-rust-test",
        "gitrun-e1-Linux-X64-target-imgfeedbeef-rustc1.99.0-cfg12345678-man22222222-lock22222222-profaaaaaaaa-rust-lint",
    ]
    if (
        cache_key_family(keys[0]) != cache_key_family(keys[1])
        or cache_key_family(keys[0]) == cache_key_family(keys[2])
        or cache_key_family(keys[0]) == cache_key_family(keys[3])
    ):
        raise RuntimeError("target cache GC family normalization is unsafe")
    print("PASS target cache GC family normalization")
    cargo_fixture = (
        "\n".join(
            (
                "Compiling fixture v0.1.0",
                "Running `/opt/rust/bin/rustc --crate-name fixture`",
                '{"reason":"compiler-artifact","target":{"name":"fixture"}}',
                '{"reason":"compiler-message","message":{"rendered":"warning: keep this diagnostic\\n"}}',
                '{"reason":"build-finished","success":true}',
                '{"reason":"future-incompat-report","message":"keep structured reports"}',
                "Finished `release` profile [optimized] target(s) in 1.23s",
            )
        )
        + "\n"
    )
    cargo_rendered = cargo_console_text(cargo_fixture)
    if (
        "Running `/opt/rust/bin/rustc" in cargo_rendered
        or '"compiler-artifact"' in cargo_rendered
        or '"build-finished"' in cargo_rendered
        or "warning: keep this diagnostic\n" not in cargo_rendered
        or '"future-incompat-report"' not in cargo_rendered
        or "Finished `release`" not in cargo_rendered
    ):
        raise RuntimeError(
            "Cargo console filtering removed diagnostics or retained build noise"
        )
    print("PASS Cargo console output filtering preserves diagnostics and reports")
    with tempfile.TemporaryDirectory(prefix="gitrun-ci-selftest-") as tmp:
        source = Path(tmp) / "source.bin"
        source.write_bytes(b"fixture")
        try:
            ensure_pinned_tool(
                "selftest", "invalid-checksum-test", source.as_uri(), "0" * 64, "bin"
            )
        except RuntimeError as exc:
            if "checksum mismatch" not in str(exc):
                raise
        else:
            raise RuntimeError("tool installer accepted an invalid SHA-256")
        print("PASS pinned tool checksum mismatch is rejected")
        if cache_size(source) != 7:
            raise RuntimeError("cache size helper returned an incorrect result")
    print("all Python CI helper self-tests passed")


def rust_source_inventory():
    inventory = Path(os.environ["RUNNER_TEMP"]) / "gitrun-rust-source-inventory.tsv"
    if not (ROOT / "Cargo.toml").is_file():
        raise RuntimeError("Cargo.toml is missing")
    metadata = json.loads(
        run(
            ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
            capture=True,
        ).stdout
    )
    packages = {
        str(Path(p["manifest_path"]).resolve()): p["name"]
        for p in metadata.get("packages", [])
    }
    rust_files = sorted(
        x
        for x in run(
            ["git", "ls-files", "-z", "--", "*.rs"], capture=True
        ).stdout.split("\0")
        if x
    )
    if not rust_files:
        raise RuntimeError(
            "No tracked Rust source files were discovered; refusing an empty pass"
        )
    rows = []
    failures = 0
    for file in rust_files:
        path = ROOT / file
        directory = path.parent
        manifest = None
        while directory != ROOT and directory != directory.parent:
            candidate = directory / "Cargo.toml"
            if candidate.is_file():
                manifest = candidate
                break
            directory = directory.parent
        standalone = (
            manifest is None
            and file.startswith("verification/")
            and file.endswith(".rs")
        )
        if manifest and re.search(
            r"(?m)^\[package\]\s*$", manifest.read_text(encoding="utf-8")
        ):
            package = packages.get(str(manifest.resolve()))
            if package is None:
                manifest = None
        else:
            manifest = None
        if manifest is None and not standalone:
            rows.append(f"UNOWNED\t{file}\n")
            failures += 1
            print(f"UNOWNED {file}")
            continue
        edition = "2021"
        if manifest:
            match = re.search(
                r'(?m)^edition\s*=\s*"([^"]+)"', manifest.read_text(encoding="utf-8")
            )
            if match:
                edition = match.group(1)
        if standalone:
            if not shutil.which("rustfmt"):
                raise RuntimeError(
                    "rustfmt is required to validate standalone Kani entrypoint"
                )
            p = subprocess.run(
                ["rustfmt", "--check", "--edition", edition, file],
                cwd=ROOT,
                text=True,
                capture_output=True,
                check=False,
            )
            if p.returncode:
                rows.append(
                    f"FORMAT_FAILED\t{file}\tCargo.toml (verification entrypoint)\n"
                )
                failures += 1
                print(p.stdout + p.stderr)
                continue
            manifest_label = "Cargo.toml (verification entrypoint)"
        else:
            manifest_label = str(manifest.relative_to(ROOT))
        parts = Path(file).parts
        if "tests" in parts:
            role = "test"
        elif "benches" in parts:
            role = "benchmark"
        elif "examples" in parts:
            role = "example"
        elif path.name == "build.rs":
            role = "build-script"
        elif ("bin" in parts and "src" in parts) or path.name in ("main.rs", "lib.rs"):
            role = "target-root"
        elif file.startswith("verification/"):
            role = "verification-harness"
        else:
            role = "module"
        rows.append(f"INVENTORIED\t{file}\t{manifest_label}\t{role}\n")
    inventory.write_text("".join(rows), encoding="utf-8")
    inventoried = sum(row.startswith("INVENTORIED") for row in rows)
    summary = os.getenv("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write(
                "### Per-file Rust source assurance\n\n| Metric | Result |\n|---|---:|\n"
            )
            f.write(
                f"| Tracked Rust files discovered | {len(rust_files)} |\n| Files mapped to Cargo package / standalone verification entrypoint | {inventoried} |\n| Unowned or formatting failures | {failures} |\n\n"
            )
            f.write(
                "Every tracked Rust source file is mapped to a real Cargo workspace package or the explicit Kani verification entrypoint. Workspace formatting is checked by rust-lint; the standalone Kani entrypoint is checked individually. Cargo type-checking, Clippy and tests run at package/target level.\n\n"
            )
    print(
        f"Discovered {len(rust_files)} tracked Rust source files; {inventoried} inventoried; {failures} failures"
    )
    if failures:
        raise SystemExit(1)


def restore_zip_executable_permissions(infos, destination):
    """Restore Unix executable bits recorded in ZIP metadata after extraction."""
    destination = Path(destination).resolve()
    restored = []
    for info in infos:
        if info.is_dir():
            continue
        mode = (info.external_attr >> 16) & 0o777
        executable_bits = mode & 0o111
        if not executable_bits:
            continue
        target = (destination / info.filename).resolve()
        if target != destination and destination not in target.parents:
            raise RuntimeError(f"Unsafe path in Verus archive: {info.filename}")
        if not target.is_file():
            continue
        target.chmod(target.stat().st_mode | executable_bits)
        restored.append(target)
    return restored


def install_verus():
    version = "0.2026.11.22.1ce6a59"
    archive_name = f"verus-{version}-x86-linux.zip"
    url = f"https://github.com/verus-lang/verus/releases/download/release/{version}/{archive_name}"
    run(
        [
            "rustup",
            "toolchain",
            "install",
            "1.100.0",
            "--profile",
            "minimal",
            "--component",
            "rustc-dev",
            "--component",
            "llvm-tools",
        ]
    )
    base = Path(os.environ["RUNNER_TEMP"])
    root = base / "verus"
    download = base / archive_name
    shutil.rmtree(root, ignore_errors=True)
    download.unlink(missing_ok=True)
    with urllib.request.urlopen(url, timeout=180) as response:
        with download.open("wb") as stream:
            shutil.copyfileobj(response, stream)
    got = __import__("hashlib").sha256(download.read_bytes()).hexdigest()
    if got != pinned_checksum("verus_x86_64"):
        raise RuntimeError(f"Verus release checksum mismatch: {got}")
    root.mkdir(parents=True)
    import zipfile

    with zipfile.ZipFile(download) as z:
        z.extractall(root)
        restore_zip_executable_permissions(z.infolist(), root)
    extracted = root / "verus-x86-linux"
    if not extracted.is_dir():
        raise RuntimeError("Unexpected Verus archive layout")
    installed = root / "installed"
    extracted.rename(installed)
    verus = installed / "verus"
    cargo_verus = installed / "cargo-verus"
    rust_verify = installed / "rust_verify"
    required_binaries = (verus, cargo_verus, rust_verify)
    missing = [path.name for path in required_binaries if not path.is_file()]
    if missing:
        raise RuntimeError(
            "Verus archive is missing required executable(s): " + ", ".join(missing)
        )
    # ZIP extraction may discard Unix mode bits; restore executable access
    # explicitly for all entrypoints, including rust_verify invoked by verus.
    for binary in required_binaries:
        binary.chmod(binary.stat().st_mode | 0o111)
        if not os.access(binary, os.X_OK):
            raise RuntimeError(
                f"Verus executable permission was not restored: {binary}"
            )
    if not run_logged("Validate cargo-verus integration", [str(cargo_verus), "--help"]):
        raise SystemExit(1)
    ghfile("GITHUB_PATH", str(installed) + "\n")
    ghfile("GITHUB_ENV", f"VERUS_PATH={verus}\n")
    run([str(verus), "--version"])


def cache_size(path):
    p = Path(path)
    total = 0
    if p.is_file():
        return p.stat().st_size
    if p.is_dir():
        for item in p.rglob("*"):
            if item.is_file():
                try:
                    total += item.stat().st_size
                except OSError:
                    pass
    return total


def shell_quality():
    arch = os.getenv("RUNNER_ARCH", "X64").lower()
    assets = {
        "x64": (
            "https://github.com/koalaman/shellcheck/releases/download/v0.11.0/shellcheck-v0.11.0.linux.x86_64.tar.xz",
            pinned_checksum("shellcheck_x64"),
        ),
        "arm64": (
            "https://github.com/koalaman/shellcheck/releases/download/v0.11.0/shellcheck-v0.11.0.linux.aarch64.tar.xz",
            pinned_checksum("shellcheck_arm64"),
        ),
    }
    if arch not in assets:
        raise RuntimeError("unsupported ShellCheck architecture: " + arch)
    shellcheck = ensure_pinned_tool("shellcheck", "v0.11.0", *assets[arch], "archive")
    files = run(["git", "ls-files", "-z", "*.sh"], capture=True).stdout.split("\0")
    files = [x for x in files if x]
    if not files:
        print("No tracked shell scripts.")
        return
    bad = False
    for f in files:
        p = subprocess.run(
            ["bash", "-n", f], text=True, capture_output=True, check=False
        )
        if p.returncode:
            bad = True
            print(p.stderr)
            print(
                f"::error file={f},title=bash syntax::{p.stderr.strip().splitlines()[-1] if p.stderr.strip() else 'syntax error'}"
            )
    run([str(shellcheck), "--version"])
    p = subprocess.run(
        [str(shellcheck), "--severity=warning", "-f", "gcc", *files],
        text=True,
        capture_output=True,
        check=False,
    )
    print(p.stdout, end="")
    print(p.stderr, end="")
    for line in (p.stdout + p.stderr).splitlines():
        m = re.match(
            r"^(.+?):(\d+):(\d+): (error|warning|note): (.*?)(?: \[(SC\d+)\])?$", line
        )
        if m:
            f, ln, col, level, msg, code = m.groups()
            ann = "notice" if level == "note" else level
            print(
                f"::{ann} file={f},line={ln},col={col},title={code or 'shellcheck'}::{msg}"
            )
            if ann == "error" and os.getenv("CI_ANNOT"):
                with open(os.environ["CI_ANNOT"], "a", encoding="utf-8") as out:
                    out.write(f"• {f}:{ln} [{code or 'shellcheck'}] {msg}\n")
    if p.returncode:
        bad = True
    if os.getenv("CI_STEPS"):
        with open(os.environ["CI_STEPS"], "a", encoding="utf-8") as f:
            f.write(
                f"bash -n ({len(files)} files)\t{'fail' if bad else 'ok'}\t0\nShellCheck ({len(files)} files)\t{'fail' if p.returncode else 'ok'}\t0\n"
            )
    if bad:
        raise SystemExit(1)


def powershell_quality():
    tracked = run(["git", "ls-files", "-z"], capture=True).stdout.split("\0")
    suffixes = {".ps1", ".psm1", ".psd1"}
    files = [path for path in tracked if Path(path).suffix.lower() in suffixes]
    if not files:
        print("No tracked PowerShell files.")
        return
    pwsh = shutil.which("pwsh")
    if not pwsh:
        raise RuntimeError(
            "PowerShell runtime is required to parse tracked PowerShell files"
        )
    script = r"""$ErrorActionPreference = 'Stop'
$files = @(ConvertFrom-Json -InputObject $env:GITRUN_POWERSHELL_FILES)
$bad = 0
foreach ($file in $files) {
    $tokens = $null
    $errors = $null
    [System.Management.Automation.Language.Parser]::ParseFile(
        (Resolve-Path -LiteralPath $file).Path,
        [ref]$tokens,
        [ref]$errors
    ) | Out-Null
    foreach ($errorRecord in $errors) {
        $bad++
        $message = $errorRecord.Message.Replace([string][char]13, ' ').Replace([string][char]10, ' ').Replace('%', '%25')
        Write-Output ("::error file={0},line={1},col={2},title=PowerShell parse error::{3}" -f $file, $errorRecord.Extent.StartLineNumber, $errorRecord.Extent.StartColumnNumber, $message)
        Write-Output ("• {0}:{1} [PowerShell parse error] {2}" -f $file, $errorRecord.Extent.StartLineNumber, $errorRecord.Message)
    }
}
Write-Output ("{0} PowerShell files checked, {1} parse errors" -f $files.Count, $bad)
if ($bad -gt 0) { exit 1 }
"""
    env = os.environ.copy()
    env["GITRUN_POWERSHELL_FILES"] = json.dumps(files)
    script_path = (
        Path(os.environ.get("RUNNER_TEMP", tempfile.gettempdir()))
        / "gitrun-powershell-parse.ps1"
    )
    script_path.write_text(script, encoding="utf-8")
    try:
        p = subprocess.run(
            [
                pwsh,
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-File",
                str(script_path),
            ],
            cwd=ROOT,
            env=env,
            text=True,
            capture_output=True,
            check=False,
        )
    finally:
        script_path.unlink(missing_ok=True)
    print(p.stdout, end="")
    print(p.stderr, end="")
    if p.returncode:
        raise SystemExit(p.returncode)
    protocol_test = ROOT / "scripts/tests/test_gitrun_manage_protocol.ps1"
    test = subprocess.run(
        [
            pwsh,
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-File",
            str(protocol_test),
            "-SourcePath",
            str(ROOT / "scripts/gitrun-manage.ps1"),
        ],
        cwd=ROOT,
        text=True,
        capture_output=True,
        check=False,
    )
    print(test.stdout, end="")
    print(test.stderr, end="")
    if test.returncode:
        raise SystemExit(test.returncode)


def zizmor_audit():
    version = "1.30.1"
    arch = os.getenv("RUNNER_ARCH", "X64").lower()
    toolroot = (
        Path(os.environ["RUNNER_TOOL_CACHE"])
        / "gitrun-tools"
        / "zizmor"
        / (version + "-" + arch)
    )
    executable = toolroot / "bin" / "zizmor"
    if not executable.is_file():
        shutil.rmtree(toolroot, ignore_errors=True)
        toolroot.mkdir(parents=True, exist_ok=True)
        installed = False
        for attempt in range(1, 4):
            if run_logged(
                "Install pinned zizmor " + version,
                [
                    sys.executable,
                    "-m",
                    "pip",
                    "install",
                    "--quiet",
                    "--disable-pip-version-check",
                    "--no-cache-dir",
                    "--target",
                    str(toolroot),
                    "zizmor==" + version,
                ],
            ):
                installed = True
                break
            if attempt < 3:
                time.sleep(3 * attempt)
        if not installed:
            raise SystemExit(1)
    if not executable.is_file():
        raise RuntimeError("Pinned zizmor executable was not installed")
    ghfile("GITHUB_PATH", str(executable.parent) + "\n")
    if not run_logged("zizmor version", [str(executable), "--version"]):
        raise SystemExit(1)
    if not run_logged(
        "zizmor audit",
        [
            str(executable),
            "--min-severity=high",
            "--strict-collection",
            "--collect=workflows",
            ".github/workflows",
        ],
    ):
        raise SystemExit(1)


def tauri_frontend_install(ci=False):
    cwd = ROOT / "crates/gitrun-dashboard-tauri"
    args = (
        ["npm", "ci"]
        if ci
        else ["npm", "install", "--ignore-scripts", "--no-audit", "--no-fund"]
    )
    Path(os.environ["NPM_CONFIG_CACHE"]).mkdir(parents=True, exist_ok=True)
    cache_note(
        "npm",
        os.getenv("PRIMARY", ""),
        os.getenv("MATCHED", ""),
        os.environ["NPM_CONFIG_CACHE"],
    )
    if not run_logged("Install Tauri frontend dependencies", args, cwd):
        raise SystemExit(1)


def tauri_frontend_ci():
    tauri_frontend_install(ci=True)


def tauri_security_tests():
    tests = [
        (
            "Trusted system CLI and symlink rejection",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-management",
                "--no-default-features",
                "trusted_privileged_binary_accepts_system_cli_and_rejects_symlinks",
            ],
        ),
        (
            "Dashboard command registry delegates to shared backend",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-dashboard-tauri",
                "--lib",
                "dashboard_uses_the_shared_management_command_registry",
            ],
        ),
    ]
    if not run_cargo_group(tests):
        raise SystemExit(1)


def tauri_build():
    tmp = Path(os.environ["RUNNER_TEMP"]) / "tauri-tmp"
    cache = Path(os.environ["RUNNER_TEMP"]) / "tauri-cache"
    tmp.mkdir(parents=True, exist_ok=True)
    cache.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env.update(TMPDIR=str(tmp), XDG_CACHE_HOME=str(cache))
    if not run_logged(
        "tauri build --no-bundle",
        ["npm", "run", "tauri", "build", "--", "--ci", "--no-bundle"],
        ROOT / "crates/gitrun-dashboard-tauri",
        env=env,
    ):
        raise SystemExit(1)


def tauri_bundle():
    tmp = Path(os.environ["RUNNER_TEMP"]) / "tauri-tmp"
    cache = Path(os.environ["RUNNER_TEMP"]) / "tauri-cache"
    tmp.mkdir(parents=True, exist_ok=True)
    cache.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env.update(TMPDIR=str(tmp), XDG_CACHE_HOME=str(cache))
    if not run_logged(
        "tauri bundle (deb, appimage)",
        [
            "npm",
            "run",
            "tauri",
            "bundle",
            "--",
            "--verbose",
            "--bundles",
            "deb,appimage",
            "--no-binary-patching",
        ],
        ROOT / "crates/gitrun-dashboard-tauri",
        env=env,
    ):
        raise SystemExit(1)


def recovery_gui_test():
    if not run_logged(
        "GitRun Recovery GUI smoke check",
        [
            "cargo",
            "check",
            "-p",
            "gitrun-recovery",
            "--features",
            "desktop",
            "--locked",
        ],
    ):
        raise SystemExit(1)


def recovery_build():
    tmp = Path(os.environ["RUNNER_TEMP"]) / "tauri-recovery-tmp"
    cache = Path(os.environ["RUNNER_TEMP"]) / "tauri-recovery-cache"
    tmp.mkdir(parents=True, exist_ok=True)
    cache.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env.update(TMPDIR=str(tmp), XDG_CACHE_HOME=str(cache))
    args = [
        "npm",
        "exec",
        "--yes",
        "--package",
        "@tauri-apps/cli@2.12.1",
        "--",
        "tauri",
        "build",
        "--ci",
        "--no-bundle",
        "--features",
        "desktop",
    ]
    if not run_logged(
        "tauri recovery build --no-bundle",
        args,
        ROOT / "crates/gitrun-recovery",
        env=env,
    ):
        raise SystemExit(1)


def normalize_tauri_icons():
    icons = sorted(
        (ROOT / "crates/gitrun-dashboard-tauri/src-tauri/icons").glob("*.png")
    )
    if not icons:
        raise RuntimeError("No ARM64 Tauri PNG icons found")
    convert = shutil.which("convert")
    if not convert:
        raise RuntimeError(
            "ImageMagick convert is required to normalize Tauri PNG icons"
        )
    for icon in icons:
        fd, tmp = tempfile.mkstemp(suffix=".png", dir=os.getenv("RUNNER_TEMP"))
        os.close(fd)
        Path(tmp).unlink()
        try:
            if not run_logged(
                "Normalize " + str(icon.relative_to(ROOT)),
                [
                    convert,
                    str(icon),
                    "-alpha",
                    "on",
                    "-define",
                    "png:color-type=6",
                    "PNG32:" + tmp,
                ],
            ):
                raise SystemExit(1)
            os.chmod(tmp, 0o644)
            Path(tmp).replace(icon)
        finally:
            Path(tmp).unlink(missing_ok=True)
    print(f"{len(icons)} Tauri PNG icons normalized with ImageMagick")


def tauri_arm64_build():
    tmp = Path(os.environ["RUNNER_TEMP"]) / "tauri-tmp"
    cache = Path(os.environ["RUNNER_TEMP"]) / "tauri-cache"
    tmp.mkdir(parents=True, exist_ok=True)
    cache.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env.update(TMPDIR=str(tmp), XDG_CACHE_HOME=str(cache))
    cwd = ROOT / "crates/gitrun-dashboard-tauri"
    commands = [
        (
            "Build native ARM64 Dashboard",
            [
                "npm",
                "--prefix",
                str(cwd),
                "run",
                "tauri",
                "build",
                "--",
                "--ci",
                "--no-bundle",
            ],
        ),
        (
            "Bundle native ARM64 Dashboard",
            [
                "npm",
                "--prefix",
                str(cwd),
                "run",
                "tauri",
                "bundle",
                "--",
                "--verbose",
                "--bundles",
                "appimage",
                "--no-binary-patching",
            ],
        ),
    ]
    for label, args in commands:
        if not run_logged(label, args, env=env):
            raise SystemExit(1)
    matches = sorted((ROOT / "target/release/bundle").rglob("*.AppImage"))
    if not matches:
        raise RuntimeError("Native ARM64 Dashboard AppImage was not produced")
    if not run_logged("Inspect native ARM64 AppImage", ["file", str(matches[0])]):
        raise SystemExit(1)
    dest = Path(os.environ["RUNNER_TEMP"]) / "GitRun-Desktop-linux-aarch64.AppImage"
    shutil.copy2(matches[0], dest)
    dest.chmod(0o755)


def pinned_checksum(name):
    """Load a pinned tool digest from the non-code checksum manifest."""
    manifest = ROOT / "scripts/ci/tool-checksums.sha256"
    entries = {}
    try:
        lines = manifest.read_text(encoding="ascii").splitlines()
    except OSError as exc:
        raise RuntimeError(f"Cannot read pinned tool checksum manifest: {exc}") from exc
    for line_number, line in enumerate(lines, 1):
        if not line or line.startswith("#"):
            continue
        parts = line.split()
        if (
            len(parts) != 2
            or not re.fullmatch(r"[0-9a-f]{64}", parts[0])
            or not re.fullmatch(r"[a-z0-9_]+", parts[1])
            or parts[1] in entries
        ):
            raise RuntimeError(
                f"Invalid or duplicate checksum manifest entry at line {line_number}"
            )
        entries[parts[1]] = parts[0]
    try:
        return entries[name]
    except KeyError as exc:
        raise RuntimeError(f"Missing pinned checksum for {name}") from exc


def find_archive_file(root, member, tool_name):
    matches = [item for item in Path(root).rglob(member) if item.is_file()]
    if len(matches) != 1:
        raise RuntimeError(
            f"expected exactly one {member} executable in {tool_name} archive; "
            f"found {len(matches)}"
        )
    return matches[0]


def ensure_pinned_tool(name, version, url, sha, mode="bin", member=None):
    member = member or name
    arch = os.getenv("RUNNER_ARCH", "X64").lower()
    root = (
        Path(os.environ["RUNNER_TOOL_CACHE"])
        / "gitrun-tools"
        / name
        / (version + "-" + arch)
    )
    executable = root / member
    if executable.is_file() and os.access(executable, os.X_OK):
        return executable
    shutil.rmtree(root, ignore_errors=True)
    root.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(prefix="gitrun-tool-")
    os.close(fd)
    archive = Path(tmp)
    try:
        with urllib.request.urlopen(url, timeout=120) as response:
            with archive.open("wb") as out:
                shutil.copyfileobj(response, out)
        digest = __import__("hashlib").sha256(archive.read_bytes()).hexdigest()
        if sha and digest != sha:
            raise RuntimeError(
                f"{name} checksum mismatch: expected {sha}, got {digest}"
            )
        if mode == "bin":
            shutil.copy2(archive, executable)
        elif mode == "dir":
            with tarfile.open(archive, "r:*") as tar:
                tar.extractall(root, filter="data")
        elif mode == "archive":
            tempdir = root / ".extract"
            tempdir.mkdir()
            with tarfile.open(archive, "r:*") as tar:
                tar.extractall(tempdir, filter="data")
            source = find_archive_file(tempdir, member, name)
            shutil.copy2(source, executable)
            shutil.rmtree(tempdir)
        else:
            raise RuntimeError("unknown tool installation mode: " + mode)
        executable.chmod(0o755)
        (root / ".ok").write_text(sha or "unverified")
    finally:
        archive.unlink(missing_ok=True)
    ghfile("GITHUB_PATH", str(root) + "\n")
    return executable


def actionlint():
    arch = os.getenv("RUNNER_ARCH", "X64").lower()
    assets = {
        "x64": (
            "https://github.com/rhysd/actionlint/releases/download/v1.7.12/actionlint_1.7.12_linux_amd64.tar.gz",
            pinned_checksum("actionlint_x64"),
        ),
        "arm64": (
            "https://github.com/rhysd/actionlint/releases/download/v1.7.12/actionlint_1.7.12_linux_arm64.tar.gz",
            pinned_checksum("actionlint_arm64"),
        ),
    }
    if arch not in assets:
        raise RuntimeError("unsupported actionlint architecture: " + arch)
    action = ensure_pinned_tool("actionlint", "1.7.12", *assets[arch], "archive")
    shell_assets = {
        "x64": (
            "https://github.com/koalaman/shellcheck/releases/download/v0.11.0/shellcheck-v0.11.0.linux.x86_64.tar.xz",
            pinned_checksum("shellcheck_x64"),
        ),
        "arm64": (
            "https://github.com/koalaman/shellcheck/releases/download/v0.11.0/shellcheck-v0.11.0.linux.aarch64.tar.xz",
            pinned_checksum("shellcheck_arm64"),
        ),
    }
    if arch not in shell_assets:
        raise RuntimeError("unsupported ShellCheck architecture: " + arch)
    shell = ensure_pinned_tool("shellcheck", "v0.11.0", *shell_assets[arch], "archive")
    run([str(action), "--version"])
    run([str(shell), "--version"])
    env = os.environ.copy()
    env["SHELLCHECK_OPTS"] = "-e SC2317 -e SC2329 -e SC2016"
    env["PATH"] = (
        str(shell.parent)
        + os.pathsep
        + str(action.parent)
        + os.pathsep
        + env.get("PATH", "")
    )
    if not run_logged("actionlint", [str(action)], env=env):
        raise SystemExit(1)


def ensure_powershell():
    arch = os.getenv("RUNNER_ARCH", "X64").lower()
    assets = {
        "x64": (
            "https://github.com/PowerShell/PowerShell/releases/download/v7.6.6/powershell-7.6.6-linux-x64.tar.gz",
            pinned_checksum("powershell_x64"),
        ),
        "arm64": (
            "https://github.com/PowerShell/PowerShell/releases/download/v7.6.6/powershell-7.6.6-linux-arm64.tar.gz",
            pinned_checksum("powershell_arm64"),
        ),
    }
    if arch not in assets:
        raise RuntimeError("unsupported PowerShell architecture: " + arch)
    root = (
        Path(os.environ["RUNNER_TOOL_CACHE"])
        / "gitrun-tools"
        / "pwsh"
        / ("7.6.6-" + arch)
    )
    pwsh = shutil.which("pwsh")
    if not pwsh:
        ensure_pinned_tool("pwsh", "7.6.6", *assets[arch], "dir")
        pwsh = str(root / "pwsh")
    if not Path(pwsh).is_file():
        raise RuntimeError("PowerShell executable was not installed")
    home = Path(os.environ["RUNNER_TEMP"]) / "powershell-home"
    for p in (home / ".cache", home / ".config", home / ".local/share"):
        p.mkdir(parents=True, exist_ok=True)
    ghfile(
        "GITHUB_ENV",
        f"HOME={home}\nXDG_CACHE_HOME={home / '.cache'}\nXDG_CONFIG_HOME={home / '.config'}\nXDG_DATA_HOME={home / '.local/share'}\nPOWERSHELL_TELEMETRY_OPTOUT=1\n",
    )
    ghfile("GITHUB_PATH", str(Path(pwsh).parent) + "\n")
    cache_note("pwsh", os.getenv("PRIMARY", ""), os.getenv("MATCHED", ""), root)
    run([pwsh, "--version"])


def garr_apt_canary():
    apt_install([])
    codename = "noble"
    osrel = Path("/etc/os-release")
    if osrel.exists():
        match = re.search(
            r"(?m)^VERSION_CODENAME=(.*)$", osrel.read_text(errors="replace")
        )
        if match:
            codename = match.group(1).strip().strip('"')
    url = f"https://ubuntu.mirror.garr.it/ubuntu-archive/dists/{codename}/InRelease"
    started = time.monotonic()
    req = urllib.request.Request(url, method="GET")
    with urllib.request.urlopen(req, timeout=60) as response:
        response.read(1024)
        print(f"GARR InRelease: HTTP {response.status}")
    print(f"Probing GARR InRelease for Ubuntu {codename}")
    ci = Path(os.getenv("CI_DIR", Path(os.environ["RUNNER_TEMP"]) / "gitrun-ci"))
    ci.mkdir(parents=True, exist_ok=True)
    (ci / "apt-mirror-forced").touch()
    (ci / "apt-updated").touch()
    elapsed = int(time.monotonic() - started)
    summary = os.getenv("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write(
                "### GARR APT mirror canary\n\n| Measurement | Result |\n|---|---|\n"
            )
            f.write("| Mirror | https://ubuntu.mirror.garr.it/ubuntu-archive/ |\n")
            f.write(
                f"| Ubuntu suite | {codename} |\n| APT index refresh | success |\n| APT index refresh duration | {elapsed}s |\n| InRelease probe | success |\n\n"
            )


def repository_validation_tools():
    apt_install(["desktop-file-utils", "libxml2-utils", "pngcheck"])
    for tool in ("desktop-file-validate", "xmllint", "pngcheck", "sha256sum"):
        executable = shutil.which(tool)
        if executable is None:
            raise RuntimeError(
                f"repository asset validator is unavailable after installation: {tool}"
            )
        print(f"{tool}: {executable}")


def docker_tools():
    arch = os.getenv("RUNNER_ARCH", "X64").lower()
    if arch == "x64":
        dk = "x86_64"
        compose_url = "https://github.com/docker/compose/releases/download/v5.5.1/docker-compose-linux-x86_64"
        compose_sha = pinned_checksum("docker_compose_x64")
        buildx_url = "https://github.com/docker/buildx/releases/download/v0.37.1/buildx-v0.37.1.linux-amd64"
        buildx_sha = pinned_checksum("docker_buildx_x64")
        hadolint_url = "https://github.com/hadolint/hadolint/releases/download/v2.15.1/hadolint-linux-x86_64"
        hadolint_sha = pinned_checksum("hadolint_x64")
    elif arch == "arm64":
        dk = "aarch64"
        compose_url = "https://github.com/docker/compose/releases/download/v5.5.1/docker-compose-linux-aarch64"
        compose_sha = pinned_checksum("docker_compose_arm64")
        buildx_url = "https://github.com/docker/buildx/releases/download/v0.37.1/buildx-v0.37.1.linux-arm64"
        buildx_sha = pinned_checksum("docker_buildx_arm64")
        hadolint_url = "https://github.com/hadolint/hadolint/releases/download/v2.15.1/hadolint-linux-arm64"
        hadolint_sha = pinned_checksum("hadolint_arm64")
    else:
        raise RuntimeError("unsupported Docker tools architecture: " + arch)
    cache_note(
        "docker-tools",
        os.getenv("PRIMARY", ""),
        os.getenv("MATCHED", ""),
        Path(os.environ["RUNNER_TOOL_CACHE"]) / "gitrun-tools",
    )
    cli_url = f"https://download.docker.com/linux/static/stable/{dk}/docker-29.8.1.tgz"
    cli = ensure_pinned_tool("docker-cli", "29.8.1", cli_url, "", "archive", "docker")
    compose = ensure_pinned_tool("docker-compose", "5.5.1", compose_url, compose_sha)
    buildx = ensure_pinned_tool("docker-buildx", "0.37.1", buildx_url, buildx_sha)
    hadolint = ensure_pinned_tool("hadolint", "2.15.1", hadolint_url, hadolint_sha)
    docker_config = Path(os.environ["DOCKER_CONFIG"])
    (docker_config / "cli-plugins").mkdir(parents=True, exist_ok=True)
    plugin = docker_config / "cli-plugins" / "docker-buildx"
    plugin.unlink(missing_ok=True)
    plugin.symlink_to(buildx)
    for args in (
        [str(cli), "--version"],
        [str(compose), "version"],
        [str(buildx), "version"],
        [str(hadolint), "--version"],
    ):
        if not run_logged(" ".join(args[:2]), args):
            raise SystemExit(1)


def rust_audit_cache_report():
    def state(outcome, matched, primary):
        if outcome == "success":
            return "saved"
        if outcome == "failure":
            return "save failed (continue-on-error)"
        if os.getenv("CACHE_WRITE_ALLOWED") != "true":
            return "not saved (fork pull-request cache-write policy)"
        if matched and matched == primary:
            return "not saved (exact cache already restored)"
        return "skipped (job did not reach cache save)"

    rows = [
        (
            "Toolchain",
            state(
                os.getenv("TC_OUTCOME", "skipped"),
                os.getenv("TC_MATCH", ""),
                os.getenv("TC_PRIMARY", ""),
            ),
        ),
        (
            "Cargo registry",
            state(
                os.getenv("REG_OUTCOME", "skipped"),
                os.getenv("REG_MATCH", ""),
                os.getenv("REG_PRIMARY", ""),
            ),
        ),
    ]
    summary = os.getenv("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write("### Cache save activity\n\n| Cache | Save result |\n|---|---|\n")
            for name, result in rows:
                f.write(f"| {name} | {result} |\n")
            f.write("\n")


def apt_install(packages):
    packages = list(dict.fromkeys(packages))
    if shutil.which("apt-get") is None:
        raise RuntimeError(
            "apt-get is unavailable; required packages: " + ", ".join(packages)
        )
    sudo = [] if os.geteuid() == 0 else ["sudo", "-n"]
    if (
        sudo
        and subprocess.run(
            sudo + ["true"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
        ).returncode
    ):
        raise RuntimeError(
            "APT prerequisites are missing and passwordless sudo is unavailable"
        )

    def privileged(args, logname):
        logdir = Path(
            os.getenv(
                "CI_LOGS",
                Path(os.getenv("RUNNER_TEMP", tempfile.gettempdir()))
                / "gitrun-ci"
                / "logs",
            )
        )
        logdir.mkdir(parents=True, exist_ok=True)
        with (logdir / logname).open("w", encoding="utf-8") as log:
            p = subprocess.Popen(
                sudo + args,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                bufsize=1,
            )
            assert p.stdout
            for line in p.stdout:
                print(line, end="")
                log.write(line)
            return p.wait()

    ci = Path(
        os.getenv(
            "CI_DIR",
            Path(os.getenv("RUNNER_TEMP", tempfile.gettempdir())) / "gitrun-ci",
        )
    )
    ci.mkdir(parents=True, exist_ok=True)
    if not (ci / "apt-mirror-forced").exists():
        mirror = os.getenv("GITRUN_APT_MIRROR", "https://archive.ubuntu.com/ubuntu/")
        if mirror.rstrip("/") not in (
            "https://archive.ubuntu.com/ubuntu",
            "https://ubuntu.mirror.garr.it/ubuntu-archive",
        ):
            raise RuntimeError("Unsupported GITRUN_APT_MIRROR: " + mirror)
        mirror = mirror.rstrip("/") + "/"
        source_paths = [
            Path("/etc/apt/apt-mirrors.txt"),
            Path("/etc/apt/sources.list"),
            *Path("/etc/apt/sources.list.d").glob("*.list"),
            *Path("/etc/apt/sources.list.d").glob("*.sources"),
        ]
        pattern = re.compile(
            r"https?://(?:[A-Za-z0-9-]+[.]?)*archive[.]ubuntu[.]com/ubuntu/?"
        )
        forbidden = re.compile(
            r"https?://(?:azure|[A-Za-z0-9-]+[.]ec2)[.]archive[.]ubuntu[.]com/ubuntu"
            if "garr.it" not in mirror
            else r"https?://(?:[A-Za-z0-9-]+[.]?)*archive[.]ubuntu[.]com/ubuntu"
        )
        for source in source_paths:
            if not source.is_file():
                continue
            original = source.read_text(errors="replace")
            updated = pattern.sub(mirror, original)
            if forbidden.search(updated):
                raise RuntimeError(
                    "Ubuntu archive endpoint bypasses selected mirror in " + str(source)
                )
            if updated != original:
                fd, tmp = tempfile.mkstemp(prefix="gitrun-apt-source-")
                os.close(fd)
                Path(tmp).write_text(updated)
                try:
                    if subprocess.run(
                        sudo + ["install", "-m", "0644", tmp, str(source)]
                    ).returncode:
                        raise RuntimeError(
                            "Could not update APT mirror source " + str(source)
                        )
                finally:
                    Path(tmp).unlink(missing_ok=True)
        (ci / "apt-mirror-forced").touch()
    parts = ci / "apt-sourceparts"
    sourcelist = ci / "apt-sources.list"
    if not (ci / "apt-sources-prepared").exists():
        parts.mkdir(parents=True, exist_ok=True)
        base = Path("/etc/apt/sources.list")
        lines = (
            [
                line
                for line in base.read_text(errors="replace").splitlines()
                if "packages.microsoft.com" not in line
            ]
            if base.exists()
            else []
        )
        sourcelist.write_text("\n".join(lines) + "\n")
        for source in [
            *Path("/etc/apt/sources.list.d").glob("*.list"),
            *Path("/etc/apt/sources.list.d").glob("*.sources"),
        ]:
            data = source.read_text(errors="replace")
            if "packages.microsoft.com" in data:
                print(f"Excluding optional Microsoft APT source: {source}")
            else:
                shutil.copy2(source, parts / source.name)
        (ci / "apt-sources-prepared").touch()
    if not (ci / "apt-updated").exists():
        args = [
            "apt-get",
            "-o",
            f"Dir::Etc::sourcelist={sourcelist}",
            "-o",
            f"Dir::Etc::sourceparts={parts}/",
            "-o",
            "Acquire::http::Timeout=30",
            "-o",
            "Acquire::https::Timeout=30",
            "-o",
            "Acquire::Retries=2",
            "update",
        ]
        if privileged(args, "apt-update.log"):
            raise RuntimeError("apt-get update failed")
        (ci / "apt-updated").touch()
    if not packages:
        return
    args = [
        "env",
        "DEBIAN_FRONTEND=noninteractive",
        "apt-get",
        "-o",
        "Acquire::http::Timeout=30",
        "-o",
        "Acquire::https::Timeout=30",
        "-o",
        "Acquire::Retries=2",
        "install",
        "-y",
        "--no-install-recommends",
        *packages,
    ]
    if privileged(args, "apt.log"):
        raise RuntimeError("apt-get install failed for: " + ", ".join(packages))


def ensure_apt_packages(packages, commands=()):
    missing = []
    for package in packages:
        p = subprocess.run(
            ["dpkg-query", "-W", "-f=$" + "{Status}", package],
            text=True,
            capture_output=True,
            check=False,
        )
        if p.returncode or "install ok installed" not in p.stdout:
            missing.append(package)
    if missing:
        apt_install(missing)
    missing_commands = [x for x in commands if shutil.which(x) is None]
    if missing_commands:
        raise RuntimeError(
            "required commands still missing after package setup: "
            + ", ".join(missing_commands)
        )


def rust_keys():
    lock_hash = tracked_hash(["Cargo.lock"])
    cfg_hash = tracked_hash(
        ["rust-toolchain", "rust-toolchain.toml", ".cargo/config", ".cargo/config.toml"]
    )
    manifest_hash = tracked_hash(["Cargo.lock", "Cargo.toml", "**/Cargo.toml"])
    if os.getenv("GITHUB_JOB") != "audit-rust":
        ensure_apt_packages(
            [
                "build-essential",
                "libglib2.0-dev",
                "libwebkit2gtk-4.1-dev",
                "libayatana-appindicator3-dev",
                "librsvg2-dev",
                "patchelf",
                "xdg-utils",
                "imagemagick",
            ],
            ["cc", "convert"],
        )
        icons = sorted(
            (ROOT / "crates/gitrun-dashboard-tauri/src-tauri/icons").glob("*.png")
        )
        if not icons:
            raise RuntimeError("No Tauri PNG icons found")
        for icon in icons:
            fd, tmp = tempfile.mkstemp(suffix=".png")
            os.close(fd)
            Path(tmp).unlink()
            try:
                if not run_logged(
                    "Normalize Tauri icon " + icon.name,
                    [
                        shutil.which("convert"),
                        str(icon),
                        "-alpha",
                        "on",
                        "-define",
                        "png:color-type=6",
                        "PNG32:" + tmp,
                    ],
                ):
                    raise SystemExit(1)
                os.chmod(tmp, 0o644)
                Path(tmp).replace(icon)
            finally:
                Path(tmp).unlink(missing_ok=True)
        print(f"{len(icons)} Tauri PNG icons normalized")
    root = ROOT / ".gitrun-ci"
    cargo = root / "cargo"
    rustup = root / "rustup"
    tmp = Path(os.environ["RUNNER_TEMP"]) / "tmp"
    target = ROOT / "target"
    for p in (cargo, rustup, tmp, target):
        p.mkdir(parents=True, exist_ok=True)
    ghfile(
        "GITHUB_ENV",
        f"CARGO_HOME={cargo}\nRUSTUP_HOME={rustup}\nCARGO_TARGET_DIR={target}\nTMPDIR={tmp}\nRUSTUP_TOOLCHAIN={os.environ['RUST_VERSION']}\n",
    )
    ghfile("GITHUB_PATH", str(cargo / "bin") + "\n")
    os_data = {}
    if Path("/etc/os-release").is_file():
        for line in Path("/etc/os-release").read_text(errors="replace").splitlines():
            if "=" in line:
                key, value = line.split("=", 1)
                os_data[key] = value.strip().strip('"')
    fp_data = [f"{os_data.get('ID', '?')}-{os_data.get('VERSION_ID', '?')}"]
    for args in (["getconf", "GNU_LIBC_VERSION"], ["cc", "--version"], ["uname", "-m"]):
        p = subprocess.run(args, text=True, capture_output=True, check=False)
        fp_data.append(p.stdout.splitlines()[0] if p.stdout else "?")
    fp = __import__("hashlib").sha256("\n".join(fp_data).encode()).hexdigest()[:8]
    if os.getenv("GITHUB_JOB") != "audit-rust" and not shutil.which("pkg-config"):
        print(
            "::warning::pkg-config not found: crates linking system libraries (openssl-sys, glib, ...) will fail to build"
        )
    ns = f"gitrun-{os.getenv('CACHE_EPOCH', '')}-{os.getenv('RUNNER_OS', 'Linux')}-{os.getenv('RUNNER_ARCH', 'X64')}"
    comps = os.getenv("RUST_COMPONENTS", "none").replace(",", "+")
    lock = lock_hash or "nolock"
    profile = (
        __import__("hashlib")
        .sha256(
            f"dev={os.getenv('CARGO_PROFILE_DEV_DEBUG', 'default')};test={os.getenv('CARGO_PROFILE_TEST_DEBUG', 'default')}".encode()
        )
        .hexdigest()[:8]
    )
    prefix = f"{ns}-target-img{fp}-rustc{os.environ['RUST_VERSION']}-cfg{cfg_hash[:8]}-man{manifest_hash[:8]}-{lock}-prof{profile}-{os.environ['GITHUB_JOB']}-"
    values = {
        "toolchain": f"{ns}-rustup-{os.environ['RUST_VERSION']}-{comps}",
        "toolchain_prefix": f"{ns}-rustup-{os.environ['RUST_VERSION']}-",
        "registry": f"{ns}-cargo-registry-{lock}",
        "registry_prefix": f"{ns}-cargo-registry-",
        "target": prefix + "shared",
        "target_prefix": prefix,
    }
    ghfile("GITHUB_OUTPUT", "".join(f"{k}={v}\n" for k, v in values.items()))
    print(
        f"image fingerprint {fp}: target caches are isolated by job and restored only for identical inputs"
    )


def tauri_system_deps():
    ensure_apt_packages(
        [
            "libwebkit2gtk-4.1-dev",
            "libayatana-appindicator3-dev",
            "librsvg2-dev",
            "patchelf",
            "xdg-utils",
            "imagemagick",
        ],
        ["convert"],
    )


def tauri_linux_deps():
    ensure_apt_packages(
        [
            "build-essential",
            "curl",
            "wget",
            "file",
            "libxdo-dev",
            "libssl-dev",
            "libayatana-appindicator3-dev",
            "librsvg2-dev",
            "patchelf",
            "xdg-utils",
            "libwebkit2gtk-4.1-dev",
            "imagemagick",
        ],
        ["convert"],
    )


def metadata_tools():
    ensure_apt_packages(["jq", "zip"])


def package_inspection_tools():
    ensure_apt_packages(["rpm", "zstd"])


def release_inspection_tools():
    ensure_apt_packages(["jq", "zstd", "unzip", "rpm", "file"])


def assemble_release_assets():
    root = ROOT / "release-assets"
    shutil.rmtree(root, ignore_errors=True)
    root.mkdir(parents=True)
    groups = (
        "server",
        "desktop-gnu",
        "desktop-musl-build",
        "desktop-musl-packages",
        "migration",
    )
    for group in groups:
        source = ROOT / "all-assets" / group
        if source.is_dir():
            for item in source.iterdir():
                if item.is_file() and item.name.startswith("GitRun-"):
                    shutil.copy2(item, root / item.name)
    common = ROOT / "all-assets/common"
    for name in (
        "library.zip",
        "cargo-metadata.json",
        "sbom.spdx.json",
        "provenance.json",
    ):
        shutil.copy2(common / name, root / name)
    for p in root.iterdir():
        if p.is_file() and (
            p.name.startswith("GitRun-Desktop-")
            and (p.suffix == ".AppImage" or "-unknown-linux-musl.bin" in p.name)
        ):
            p.chmod(0o755)
    version = "v" + "".join((ROOT / "version.txt").read_text().split())
    targets = (
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        "x86_64-unknown-linux-musl",
        "aarch64-unknown-linux-musl",
    )
    expected = []
    for target in targets:
        expected += [
            f"GitRun-Server-{version}-{target}-server.tar.gz",
            f"GitRun-Server-{version}-{target}-server.tar.zst",
        ]
    for arch in ("x86_64", "aarch64"):
        expected += [
            f"GitRun-Server-{version}-linux-{arch}-deb.deb",
            f"GitRun-Server-{version}-linux-{arch}-rpm.rpm",
            f"GitRun-Server-{version}-linux-{arch}-arch.pkg.tar.zst",
            f"GitRun-Server-{version}-linux-{arch}-xbps.xbps",
            f"GitRun-Server-{version}-linux-{arch}-musl-apk.apk",
            f"GitRun-Server-{version}-linux-{arch}-musl-xbps.xbps",
            f"GitRun-Desktop-{version}-linux-{arch}-deb.deb",
            f"GitRun-Desktop-{version}-linux-{arch}-rpm.rpm",
            f"GitRun-Desktop-{version}-linux-{arch}-archlinux.pkg.tar.zst",
            f"GitRun-Desktop-{version}-linux-{arch}.AppImage",
            f"GitRun-Desktop-{version}-linux-{arch}-musl-xbps.xbps",
            f"GitRun-Desktop-{version}-{arch}-unknown-linux-musl.bin",
        ]
    expected += [
        f"GitRun-Desktop-{version}-linux-x86_64-musl-apk.apk",
        "library.zip",
        "cargo-metadata.json",
        "sbom.spdx.json",
        "provenance.json",
    ]
    if os.getenv("MIGRATION_RELEASE") == "true":
        expected.append(f"GitRun-{version}-linux-x86_64-deb.deb")
    for name in expected:
        if not (root / name).is_file() or (root / name).stat().st_size == 0:
            raise RuntimeError("Missing required Release asset: " + name)
    actual = sorted(p.name for p in root.iterdir() if p.is_file())
    if sorted(expected) != actual:
        raise RuntimeError(
            "Release asset inventory mismatch; missing="
            + str(sorted(set(expected) - set(actual)))
            + " unexpected="
            + str(sorted(set(actual) - set(expected)))
        )
    for name in ("cargo-metadata.json", "sbom.spdx.json", "provenance.json"):
        json.loads((root / name).read_text())
    import zipfile

    with zipfile.ZipFile(root / "library.zip") as archive:
        members = archive.namelist()
        if len(members) != 11:
            raise RuntimeError(
                "Release library archive must contain exactly 11 members"
            )
        for member in members:
            if (
                not member.endswith(".json.Back")
                or member.startswith("/")
                or ".." in member
                or "\\" in member
            ):
                raise RuntimeError("Unsafe Release library member: " + member)
            data = json.loads(archive.read(member))
            if not isinstance(data, (dict, list)):
                raise RuntimeError(
                    "Release library member is not a JSON object or array: " + member
                )
    for package in sorted(root.glob("GitRun-*")):
        name = package.name
        if not package.is_file() or package.stat().st_size == 0:
            raise RuntimeError("Empty Release asset: " + name)
        if name.endswith(".deb"):
            args = ["dpkg-deb", "--info", str(package)]
        elif name.endswith(".rpm"):
            args = ["rpm", "-qp", str(package)]
        elif name.endswith(".pkg.tar.zst"):
            args = ["tar", "--zstd", "-tf", str(package)]
        elif name.endswith(".apk"):
            args = ["tar", "-tzf", str(package)]
        elif name.endswith(".xbps"):
            args = ["tar", "-tf", str(package)]
        elif name.endswith("-server.tar.gz"):
            args = ["tar", "-tzf", str(package)]
        elif name.endswith("-server.tar.zst"):
            args = ["tar", "--zstd", "-tf", str(package)]
        elif name.endswith(".AppImage") or name.endswith(".bin"):
            if not os.access(package, os.X_OK):
                raise RuntimeError("Release executable is not executable: " + name)
            args = ["file", str(package)]
        else:
            raise RuntimeError("Unknown Release asset type: " + name)
        if not run_logged("Inspect Release asset " + name, args):
            raise SystemExit(1)
    checksum = root / "SHA256SUMS"
    with checksum.open("w", encoding="utf-8") as f:
        for p in sorted(root.iterdir()):
            if p.is_file() and p.name != "SHA256SUMS":
                import hashlib

                f.write(
                    hashlib.sha256(p.read_bytes()).hexdigest() + "  " + p.name + "\n"
                )
    for line in checksum.read_text().splitlines():
        digest, name = line.split("  ", 1)
        import hashlib

        if hashlib.sha256((root / name).read_bytes()).hexdigest() != digest:
            raise RuntimeError("Checksum validation failed: " + name)
    print(f"Validated {len(expected)} canonical Release assets for {version}")


def detect_migration_release():
    version = "".join((ROOT / "version.txt").read_text(encoding="utf-8").split())
    if not version:
        raise RuntimeError("version.txt is empty")
    tag = "v" + version
    enabled = tag == "v1.9.1" and os.getenv("MIGRATION_RELEASE_ENABLED") == "true"
    ghfile("GITHUB_ENV", f"VERSION_NUMBER={version}\nVERSION={tag}\n")
    ghfile("GITHUB_OUTPUT", f"enabled={'true' if enabled else 'false'}\n")
    if not enabled:
        print(f"Migration package not applicable to {tag}.")


def release_version_metadata():
    version = "".join((ROOT / "version.txt").read_text(encoding="utf-8").split())
    if not version:
        raise RuntimeError("version.txt is empty")
    checks = [
        (
            "Synchronize Markdown source-version markers",
            [sys.executable, "scripts/sync-markdown-version.py", "--version", version],
        ),
        (
            "Check Markdown source-version markers",
            [
                sys.executable,
                "scripts/sync-markdown-version.py",
                "--check",
                "--version",
                version,
            ],
        ),
        (
            "Check version consistency",
            [sys.executable, "scripts/check-version-consistency.py"],
        ),
    ]
    if not run_cargo_group(checks):
        raise SystemExit(1)


def release_common_inputs():
    root = Path(os.environ["RUNNER_TEMP"]) / "common"
    library = Path(os.environ["RUNNER_TEMP"]) / "library"
    shutil.rmtree(root, ignore_errors=True)
    shutil.rmtree(library, ignore_errors=True)
    root.mkdir(parents=True)
    library.mkdir(parents=True)
    sources = [
        "Core/Dockers/runners/linux-x86_64/profiles.json",
        "crates/gitrun-cli/src/cat/cat_states.json",
        "crates/gitrun-cli/src/cat/gitrun.json",
        "crates/gitrun-dashboard-tauri/package.json",
        "crates/gitrun-dashboard-tauri/package-lock.json",
        "crates/gitrun-dashboard-tauri/src-tauri/capabilities/default.json",
        "crates/gitrun-dashboard-tauri/src-tauri/tauri.conf.json",
        "crates/gitrun-recovery/capabilities/default.json",
        "crates/gitrun-recovery/tauri.conf.json",
        "release/release-manifest.example.json",
        "release/release-manifest.schema.json",
    ]
    import zipfile

    with zipfile.ZipFile(
        root / "library.zip", "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9
    ) as archive:
        for source in sources:
            src = ROOT / source
            if not src.is_file():
                raise FileNotFoundError(source)
            data = json.loads(src.read_text(encoding="utf-8"))
            if not isinstance(data, (dict, list)):
                raise RuntimeError(f"JSON source must be object or array: {source}")
            dest = library / (source + ".Back")
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dest)
            archive.write(dest, arcname=source + ".Back")
    metadata = json.loads(
        run(
            ["cargo", "metadata", "--locked", "--format-version", "1"], capture=True
        ).stdout
    )
    (root / "cargo-metadata.json").write_text(
        json.dumps(metadata, indent=2) + "\n", encoding="utf-8"
    )
    created = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    commit = os.environ["GITHUB_SHA"]
    packages = []
    for index, pkg in enumerate(metadata.get("packages", [])):
        packages.append(
            {
                "SPDXID": f"SPDXRef-Package-{index}",
                "name": pkg["name"],
                "versionInfo": pkg["version"],
                "downloadLocation": pkg.get("source") or "NOASSERTION",
            }
        )
    sbom = {
        "spdxVersion": "SPDX-2.3",
        "dataLicense": "CC0-1.0",
        "SPDXID": "SPDXRef-DOCUMENT",
        "name": "GitRun",
        "documentNamespace": "https://github.com/Vider06/GitRun/spdx/" + commit,
        "creationInfo": {"created": created, "creators": ["Tool: GitRun CI"]},
        "packages": packages,
    }
    (root / "sbom.spdx.json").write_text(
        json.dumps(sbom, indent=2) + "\n", encoding="utf-8"
    )
    provenance = {
        "schema": "gitrun.provenance.v2",
        "git_commit": commit,
        "run_id": os.getenv("GITHUB_RUN_ID", ""),
        "server_targets": [
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
            "x86_64-unknown-linux-musl",
            "aarch64-unknown-linux-musl",
        ],
        "updater_archive": "tar.gz",
        "package_formats": ["deb", "rpm", "apk", "archlinux", "xbps", "tar.zst"],
        "desktop": "GitRun-Desktop",
        "desktop_targets": [
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
            "x86_64-unknown-linux-musl",
            "aarch64-unknown-linux-musl",
        ],
        "desktop_package_formats": [
            "deb",
            "rpm",
            "archlinux",
            "appimage",
            "apk",
            "xbps",
        ],
        "desktop_package_arches": {"apk": ["x86_64"], "xbps": ["x86_64", "aarch64"]},
    }
    (root / "provenance.json").write_text(
        json.dumps(provenance, indent=2) + "\n", encoding="utf-8"
    )
    for name in ("cargo-metadata.json", "sbom.spdx.json", "provenance.json"):
        json.loads((root / name).read_text())
    with zipfile.ZipFile(root / "library.zip") as archive:
        if len(archive.namelist()) != 11:
            raise RuntimeError(
                "shared release library archive must contain exactly 11 entries"
            )


def docker_builder():
    if not run_logged(
        "Create BuildKit docker-container builder",
        [
            "docker",
            "buildx",
            "create",
            "--name",
            "gitrun-ci",
            "--driver",
            "docker-container",
            "--use",
            "--bootstrap",
        ],
    ):
        raise SystemExit(1)
    if not run_logged(
        "Inspect BuildKit builder", ["docker", "buildx", "inspect", "--bootstrap"]
    ):
        raise SystemExit(1)


def docker_hashes():
    common = [
        "Cargo.lock",
        "Cargo.toml",
        "**/Cargo.toml",
        "rust-toolchain",
        "rust-toolchain.toml",
        ".cargo/config",
        ".cargo/config.toml",
    ]
    values = {
        "mounts": tracked_hash(
            common + ["docker/manager-rs/Dockerfile", "docker/runner/Dockerfile"]
        ),
        "manager": tracked_hash(
            ["docker/manager-rs/Dockerfile", "docker/manager-rs/entrypoint.sh"] + common
        ),
        "runner": tracked_hash(
            [
                "docker/runner/Dockerfile",
                "docker/runner/entrypoint.sh",
                "crates/gitrun-updater/src/lib.rs",
                "crates/gitrun-setup/src/resources.rs",
                "crates/gitrun-setup/src/runner-bootstrap.lock",
            ]
            + common
        ),
    }
    ghfile("GITHUB_OUTPUT", "".join(f"{k}={v}\n" for k, v in values.items()))


def docker_compose_lint():
    work = Path(os.environ["RUNNER_TEMP"]) / "gitrun-docker"
    (work / "state").mkdir(parents=True, exist_ok=True)
    (work / "logs").mkdir(parents=True, exist_ok=True)
    config = (ROOT / "config/config.example.env").read_text()
    config = re.sub(r"(?m)^GITHUB_TOKEN=.*$", "GITHUB_TOKEN=ci-placeholder", config)
    config = re.sub(
        r"(?m)^GITRUN_REPOSITORIES=.*$", "GITRUN_REPOSITORIES=Vider06/GitRun", config
    )
    env = os.environ.copy()
    env.update(
        GITRUN_CONFIG_FILE=str(work / "gitrun.env"),
        GITRUN_DOCKER_SOCKET="/var/run/docker.sock",
        GITRUN_STATE_DIR=str(work / "state"),
        GITRUN_LOG_DIR=str(work / "logs"),
    )
    (work / "gitrun.env").write_text(config)
    if not run_logged(
        "docker-compose config", ["docker-compose", "config", "-q"], env=env
    ):
        raise SystemExit(1)
    files = run(["git", "ls-files", "-z"], capture=True).stdout.split("\0")
    dockerfiles = sorted(
        x for x in files if x and re.search(r"(^|/)Dockerfile[^/]*$", x)
    )
    if dockerfiles:
        hadolint = shutil.which("hadolint")
        if not hadolint:
            raise RuntimeError("hadolint is missing from Docker validation runner")
        run_logged(
            f"hadolint ({len(dockerfiles)} Dockerfiles, advisory)",
            [hadolint, "--no-color", *dockerfiles],
            advisory=True,
        )


def docker_build_images():
    if not Path("/var/run/docker.sock").is_socket():
        raise RuntimeError("Docker socket is unavailable")
    for args, label in [
        (["docker", "info"], "Docker daemon"),
        (["docker", "buildx", "inspect", "gitrun-ci"], "BuildKit builder"),
    ]:
        if not run_logged(label, args):
            raise SystemExit(1)
    allowed = os.getenv("CI_CACHE_WRITE_ALLOWED") == "true"
    specs = [
        (
            "manager",
            "MANAGER_CACHE_SCOPE",
            "docker/manager-rs/Dockerfile",
            "gitrun-manager-rs:ci",
            ".",
        ),
        (
            "runner",
            "RUNNER_CACHE_SCOPE",
            str(
                Path(os.environ["RUNNER_TEMP"])
                / "premade-runner-context"
                / "Dockerfile"
            ),
            "gitrun-runner:ci",
            str(Path(os.environ["RUNNER_TEMP"]) / "premade-runner-context"),
        ),
    ]
    results = {}
    for label, scope_env, dockerfile, tag, context in specs:
        if label == "runner" and not Path(dockerfile).is_file():
            raise RuntimeError("Premade runner context Dockerfile is missing")
        scope = os.environ[scope_env]
        args = [
            "docker",
            "buildx",
            "build",
            "--progress=plain",
            "--network=host",
            "--cache-from",
            f"type=gha,scope={scope},version=2,timeout=20m",
        ]
        if allowed:
            args += [
                "--cache-to",
                f"type=gha,scope={scope},mode=min,version=2,timeout=20m,ignore-error=true",
            ]
        args += ["-f", dockerfile, "-t", tag, context]
        results[label] = run_logged("build " + tag, args)
    summary = os.getenv("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write("### Image build validation\n\n")
            for name, ok in results.items():
                f.write(
                    f"- {name.title()} image: {'build succeeded' if ok else 'build failed'}\n"
                )
            f.write(
                "\nThis job validates Dockerfile/Compose configuration and image builds. It does not start containers or test runtime health.\n\n"
            )
    if not all(results.values()):
        raise SystemExit(1)


def docker_cleanup():
    for args in (
        ["docker", "image", "rm", "-f", "gitrun-manager-rs:ci", "gitrun-runner:ci"],
        ["docker", "builder", "prune", "-f", "--filter", "until=72h"],
    ):
        p = subprocess.run(args, text=True, capture_output=True, check=False)
        if p.stdout:
            print(p.stdout, end="")
        if p.stderr:
            print(p.stderr, end="")
    print("removed CI images and build cache older than 72h")


def privileged_mount_test():
    if (
        not shutil.which("docker")
        or not Path("/var/run/docker.sock").is_socket()
        or subprocess.run(
            ["docker", "info"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
        ).returncode
    ):
        raise RuntimeError(
            "GitDockRun privileged mount integration test requires a usable local Docker daemon; refusing to skip"
        )
    if subprocess.run(
        ["sudo", "-n", "true"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
    ).returncode:
        raise RuntimeError(
            "GitDockRun privileged mount integration test requires passwordless sudo on the configured self-hosted runner"
        )
    if not run_logged(
        "Build scheduler mount integration test",
        ["cargo", "test", "--locked", "-p", "gitrun-scheduler", "--lib", "--no-run"],
    ):
        raise SystemExit(1)
    target = Path(os.getenv("CARGO_TARGET_DIR", "target")) / "debug" / "deps"
    candidates = sorted(
        p
        for p in target.glob("gitrun_scheduler-*")
        if p.is_file() and os.access(p, os.X_OK)
    )
    if not candidates:
        raise RuntimeError("Could not locate gitrun-scheduler unit test binary")
    args = [
        "sudo",
        "env",
        "GITRUN_ENABLE_PRIVILEGED_MOUNT_TESTS=1",
        str(candidates[0]),
        "--exact",
        "api_service::mount_runtime_tests::privileged_mount_namespace_bind_unmount_smoke_test",
        "--nocapture",
    ]
    if not run_logged(
        "Bind, read-only enforcement, and unmount in a live container namespace", args
    ):
        raise SystemExit(1)


def target_cache_save_report():
    target = os.getenv("TARGET", "unknown")
    outcome = os.getenv("CACHE_SAVE_OUTCOME", "skipped")
    summary = os.getenv("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write(
                f"### Target cache save\n\n- Target: {target}\n- Save action result: {outcome}\n\n"
            )


def platform_contracts():
    commands = [
        (
            "Linux ABI, distro, package manager and init-system detection",
            ["cargo", "test", "--locked", "-p", "gitrun-platform"],
        ),
        (
            "Android guard coverage at every executable entry point",
            [sys.executable, "scripts/ci/check-android-entrypoint-guards.py"],
        ),
        (
            "Minimal runner bootstrap carries the platform crate",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-setup",
                "bootstrap_lock_matches_the_minimal_workspace",
            ],
        ),
        (
            "Minimal runner Dockerfile includes all bootstrap crates",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-setup",
                "bootstrap_dockerfile_uses_minimal_gsr_build_context_and_original_bash",
            ],
        ),
        (
            "Headless management backend compiles without desktop features",
            ["cargo", "test", "--locked", "-p", "gitrun-management"],
        ),
        (
            "CLI and Control Manager are dashboard-independent",
            [sys.executable, "scripts/ci/check-cli-boundaries.py"],
        ),
        (
            "Updater release-manifest target selection and signature contracts",
            ["cargo", "test", "--locked", "-p", "gitrun-updater"],
        ),
    ]
    if not run_cargo_group(commands):
        raise SystemExit(1)
    tree = run(
        ["cargo", "tree", "--locked", "-p", "gitrun-cli", "-e", "normal"], capture=True
    ).stdout
    if re.search(r"(^| )(?:tauri v|webkit2gtk)", tree, re.I):
        raise RuntimeError(
            "CLI dependency graph unexpectedly includes Tauri or WebKitGTK"
        )


def multidistro_contracts():
    commands = [
        (
            "Test platform detection contracts",
            ["cargo", "test", "--locked", "-p", "gitrun-platform"],
        ),
        (
            "Test native recovery service-manager routing",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-recovery",
                "main_library_restore_routes_by_the_active_service_manager",
            ],
        ),
        (
            "Probe Tauri dependencies on Debian, Fedora, Arch and Alpine",
            [sys.executable, "scripts/ci/check-dashboard-distro-dependencies.py"],
        ),
        (
            "Audit repository-wide multi-distro boundaries",
            [sys.executable, "scripts/ci/check-multidistro-contracts.py"],
        ),
    ]
    if not run_cargo_group(commands):
        raise SystemExit(1)


def rust_audit():
    arch = os.getenv("RUNNER_ARCH", "X64").lower()
    if arch == "x64":
        audit = ensure_pinned_tool(
            "cargo-audit",
            "0.22.2",
            "https://github.com/rustsec/rustsec/releases/download/cargo-audit%2Fv0.22.2/cargo-audit-x86_64-unknown-linux-musl-v0.22.2.tgz",
            pinned_checksum("cargo_audit_x64"),
            "archive",
            "cargo-audit",
        )
    else:
        root = (
            Path(os.environ["RUNNER_TOOL_CACHE"])
            / "gitrun-tools"
            / "cargo-audit"
            / ("0.22.2-source-" + arch)
        )
        audit = root / "bin/cargo-audit"
        if not audit.is_file():
            shutil.rmtree(root, ignore_errors=True)
            (root / "bin").mkdir(parents=True, exist_ok=True)
            if not run_logged(
                "Build pinned cargo-audit 0.22.2",
                [
                    "cargo",
                    "install",
                    "--locked",
                    "--version",
                    "0.22.2",
                    "--root",
                    str(root),
                    "cargo-audit",
                ],
            ):
                raise SystemExit(1)
    deny_url = "https://github.com/EmbarkStudios/cargo-deny/releases/download/0.20.2/"
    if arch == "x64":
        deny = ensure_pinned_tool(
            "cargo-deny",
            "0.20.2",
            deny_url + "cargo-deny-0.20.2-x86_64-unknown-linux-musl.tar.gz",
            pinned_checksum("cargo_deny_x64"),
            "archive",
            "cargo-deny",
        )
    elif arch == "arm64":
        deny = ensure_pinned_tool(
            "cargo-deny",
            "0.20.2",
            deny_url + "cargo-deny-0.20.2-aarch64-unknown-linux-musl.tar.gz",
            pinned_checksum("cargo_deny_arm64"),
            "archive",
            "cargo-deny",
        )
    else:
        raise RuntimeError("unsupported cargo audit architecture: " + arch)
    for executable in (audit, deny):
        ghfile("GITHUB_PATH", str(executable.parent) + "\n")
    if not run_logged("cargo audit version", [str(audit), "--version"]):
        raise SystemExit(1)
    if not run_logged("cargo deny version", [str(deny), "--version"]):
        raise SystemExit(1)
    (Path(os.environ["CARGO_HOME"]) / "advisory-dbs").mkdir(parents=True, exist_ok=True)
    failed = False
    failed |= not run_logged("cargo audit", [str(audit), "audit"])
    failed |= not run_logged(
        "cargo deny check advisories bans", [str(deny), "check", "advisories", "bans"]
    )
    if (ROOT / "deny.toml").is_file():
        run_logged(
            "cargo deny check licenses sources (advisory)",
            [str(deny), "check", "licenses", "sources"],
            advisory=True,
        )
    tree = subprocess.run(
        ["cargo", "tree", "--workspace", "--duplicates", "--locked"],
        text=True,
        capture_output=True,
        check=False,
    )
    duplicates = (
        "\n".join(tree.stdout.splitlines()[:120]) if tree.returncode == 0 else ""
    )
    if duplicates and os.getenv("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write(
                "### Duplicate dependency versions (informational)\n\n"
                + duplicates
                + "\n\n"
            )
    print(duplicates or "no duplicate versions")
    if failed:
        raise SystemExit(1)


def target_cache_note():
    cache_note(
        "target-" + os.getenv("TARGET", "unknown"),
        os.getenv("TARGET_CACHE_PRIMARY", ""),
        os.getenv("TARGET_CACHE_MATCHED", ""),
        os.getenv("CARGO_TARGET_DIR", "target"),
    )


def cross_runtime():
    checks = [
        ("Docker CLI", ["docker", "--version"]),
        ("Docker daemon", ["docker", "info"]),
        ("file utility", ["file", "--version"]),
        ("ELF reader", ["readelf", "--version"]),
    ]
    for label, args in checks:
        if not run_logged("Verify " + label, args):
            raise SystemExit(1)


def install_cross():
    if not run_logged(
        "Install cross 0.2.5",
        ["cargo", "install", "cross", "--locked", "--version", "0.2.5"],
    ):
        raise SystemExit(1)
    cargo_home = Path(os.getenv("CARGO_HOME", Path.home() / ".cargo"))
    ghfile("GITHUB_PATH", str(cargo_home / "bin") + "\n")


def cross_build():
    target = os.environ["TARGET"]
    binary = ROOT / "target" / target / "release" / "gitrun"
    commands = [
        (
            "cross build " + target,
            [
                "cross",
                "build",
                "--locked",
                "--release",
                "-p",
                "gitrun-cli",
                "--bin",
                "gitrun",
                "--target",
                target,
            ],
        ),
        (
            "cross test updater " + target,
            [
                "cross",
                "test",
                "--locked",
                "-p",
                "gitrun-updater",
                "--no-run",
                "--target",
                target,
            ],
        ),
        (
            "cross check management " + target,
            [
                "cross",
                "check",
                "--locked",
                "-p",
                "gitrun-management",
                "--target",
                target,
            ],
        ),
    ]
    if not run_cargo_group(commands):
        raise SystemExit(1)
    if not binary.is_file() or not os.access(binary, os.X_OK):
        raise RuntimeError(f"cross-built executable missing: {binary}")
    if not run_logged("Inspect cross-built executable", ["file", str(binary)]):
        raise SystemExit(1)
    if target == "x86_64-unknown-linux-gnu":
        version = run(
            [str(binary), "--version", "--gitrun"], capture=True
        ).stdout.strip()
        expected = "GitRun " + "".join((ROOT / "version.txt").read_text().split())
        if version != expected:
            raise RuntimeError(
                f"binary version mismatch: expected {expected}, got {version}"
            )
    elif target == "aarch64-unknown-linux-gnu":
        header = run(["readelf", "-h", str(binary)], capture=True).stdout
        program = run(["readelf", "-l", str(binary)], capture=True).stdout
        if "AArch64" not in header or "ld-linux-aarch64.so.1" not in program:
            raise RuntimeError("GNU ARM64 ELF architecture or interpreter mismatch")
    elif target in ("x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl"):
        header = run(["readelf", "-h", str(binary)], capture=True).stdout
        expected = (
            "Advanced Micro Devices X86-64"
            if target.startswith("x86_64")
            else "AArch64"
        )
        if expected not in header:
            raise RuntimeError("musl ELF machine mismatch")
        program = run(["readelf", "-lW", str(binary)], capture=True).stdout
        if " INTERP " in program:
            raise RuntimeError(
                "musl binary unexpectedly requests a dynamic ELF interpreter"
            )
    else:
        raise RuntimeError("unsupported target: " + target)


def rust_cache_note():
    cache_note(
        "target",
        os.getenv("TGT_KEY", ""),
        os.getenv("TGT_MATCH", ""),
        os.getenv("CARGO_TARGET_DIR", "target"),
    )


def rust_cache_prune():
    target = Path(os.getenv("CARGO_TARGET_DIR", "target"))
    if not target.is_dir():
        ghfile("GITHUB_OUTPUT", "save=false\n")
        return
    before = cache_size(target) // 1048576
    for p in list(target.rglob("incremental")):
        try:
            if len(p.relative_to(target).parts) <= 3:
                shutil.rmtree(p, ignore_errors=True)
        except ValueError:
            pass
    for p in (target / "doc", target / "tmp"):
        shutil.rmtree(p, ignore_errors=True)
    for p in target.glob("*/bundle"):
        shutil.rmtree(p, ignore_errors=True)
    after = cache_size(target) // 1048576
    limit = int(os.getenv("TARGET_CACHE_MAX_MB", "6000"))
    print(f"target cache pruned: {before} MB -> {after} MB (limit {limit} MB)")
    dirs = []
    for p in target.iterdir():
        if p.is_dir():
            dirs.append((cache_size(p), p))
    print("largest target cache directories after pruning:")
    for _, p in sorted(dirs, reverse=True)[:5]:
        children = sorted(((cache_size(c), c) for c in p.iterdir()), reverse=True)[:5]
        print("  " + p.name)
        for size, child in children:
            print(f"    {size // 1048576} MB  {child.name}")
    summary = os.getenv("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write(f"- Target cache pruned: **{before} MB -> {after} MB**\n\n")
    if after > limit:
        print(
            f"::warning::target cache is {after} MB, above the {limit} MB limit: it is NOT saved"
        )
        ghfile("GITHUB_OUTPUT", "save=false\n")
    else:
        ghfile("GITHUB_OUTPUT", "save=true\n")


def rust_cache_save_report():
    allowed = os.getenv("CACHE_WRITE_ALLOWED") == "true"

    def state(outcome, matched, primary, reason=""):
        if outcome == "success":
            return "saved"
        if outcome == "failure":
            return "save failed (continue-on-error)"
        if not allowed:
            return "not saved (fork pull-request cache-write policy)"
        if matched and matched == primary:
            return "not saved (exact cache already restored)"
        if reason == "over-budget":
            return "not saved (target cache exceeded size limit)"
        if reason == "prune-unavailable":
            return "not determined (target cache pruning did not complete)"
        return "skipped (job did not reach cache save)"

    prune = os.getenv("PRUNE_SAVE", "unknown")
    reason = (
        "over-budget"
        if prune == "false"
        else ("" if prune == "true" else "prune-unavailable")
    )
    rows = [
        (
            "Toolchain",
            state(
                os.getenv("TC_OUTCOME", "skipped"),
                os.getenv("TC_MATCH", ""),
                os.getenv("TC_PRIMARY", ""),
            ),
        ),
        (
            "Cargo registry",
            state(
                os.getenv("REG_OUTCOME", "skipped"),
                os.getenv("REG_MATCH", ""),
                os.getenv("REG_PRIMARY", ""),
            ),
        ),
        (
            "Target artifacts",
            state(
                os.getenv("TGT_OUTCOME", "skipped"),
                os.getenv("TGT_MATCH", ""),
                os.getenv("TGT_PRIMARY", ""),
                reason,
            ),
        ),
    ]
    summary = os.getenv("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write("### Cache save activity\n\n| Cache | Save result |\n|---|---|\n")
            for name, result in rows:
                f.write(f"| {name} | {result} |\n")
            f.write("\n")


def cargo_json_annotations(output, render=True):
    seen = set()
    count = 0
    limit = int(os.getenv("CI_MAX_ANNOT", "40"))
    target = os.getenv("CI_ANNOT")
    for line in output.splitlines():
        try:
            item = json.loads(line)
        except ValueError:
            continue
        if not isinstance(item, dict):
            continue
        if item.get("reason") != "compiler-message":
            continue
        msg = item.get("message") or {}
        rendered = (msg.get("rendered") or "").rstrip()
        if rendered and render:
            print(rendered)
        prim = next((x for x in msg.get("spans", []) if x.get("is_primary")), None)
        if not prim or msg.get("level") not in ("error", "warning"):
            continue
        file = prim.get("file_name", "")
        file = file.removeprefix(str(ROOT) + os.sep)
        level = msg["level"]
        code = (msg.get("code") or {}).get("code") or level
        message = (msg.get("message") or "").replace("%", "%25").replace("\n", "%0A")
        key = (
            level,
            file,
            prim.get("line_start"),
            prim.get("column_start"),
            code,
            message,
        )
        if key in seen:
            continue
        seen.add(key)
        if count >= limit:
            continue
        count += 1
        print(
            f"::{level} file={file},line={prim.get('line_start')},col={prim.get('column_start')},endLine={prim.get('line_end')},title={code}::{message}"
        )
        if target and level == "error":
            with open(target, "a", encoding="utf-8") as f:
                f.write(f"• {file}:{prim.get('line_start')} {msg.get('message', '')}\n")


def rust_test():
    commands = [
        (
            "cargo test",
            [
                "cargo",
                "test",
                "--workspace",
                "--exclude",
                "gitrun-dashboard-tauri",
                "--exclude",
                "gitrun-recovery",
                "--exclude",
                "gitrun-management",
                "--all-features",
                "--locked",
                "--no-fail-fast",
            ],
        ),
        (
            "Shared management backend tests (headless)",
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "gitrun-management",
                "--no-default-features",
                "--all-targets",
            ],
        ),
        (
            "CLI and Control Manager are dashboard-independent",
            [sys.executable, "scripts/ci/check-cli-boundaries.py"],
        ),
    ]
    failed = False
    totals = {"passed": 0, "failed": 0, "ignored": 0}
    for label, args in commands:
        started = time.monotonic()
        slug = re.sub(r"[^A-Za-z0-9._-]", "_", label)
        logdir = Path(
            os.getenv(
                "CI_LOGS",
                Path(os.getenv("RUNNER_TEMP", tempfile.gettempdir()))
                / "gitrun-ci"
                / "logs",
            )
        )
        logdir.mkdir(parents=True, exist_ok=True)
        p = subprocess.Popen(
            args,
            cwd=ROOT,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            bufsize=1,
        )
        output = []
        assert p.stdout is not None
        for line in p.stdout:
            output.append(line)
            if args and Path(str(args[0])).name == "cargo":
                print(cargo_console_text(line), end="")
            else:
                print(line, end="")
            if label == "cargo test" and line.startswith("test result: "):
                m = re.search(r"(\d+) passed; (\d+) failed; (\d+) ignored", line)
                if m:
                    for k, v in zip(totals, m.groups()):
                        totals[k] += int(v)
        rc = p.wait()
        data = "".join(output)
        (logdir / (slug + ".log")).write_text(data, encoding="utf-8")
        if label == "cargo test":
            cargo_json_annotations(data, render=False)
        elapsed = int(time.monotonic() - started)
        ok = rc == 0
        failed |= not ok
        print(
            f"::{'notice' if ok else 'error'} title={label}::{'passed' if ok else f'exit code {rc}'}"
        )
        if os.getenv("CI_STEPS"):
            with open(os.environ["CI_STEPS"], "a", encoding="utf-8") as f:
                f.write(f"{label}\t{'ok' if ok else 'fail'}\t{elapsed}\n")
        if not ok and os.getenv("CI_TAILS"):
            with open(os.environ["CI_TAILS"], "a", encoding="utf-8") as f:
                f.write(
                    f"### {label} (exit {rc})\n"
                    + "\n".join(cargo_console_text(data).splitlines()[-25:])
                    + "\n"
                )
    if os.getenv("CI_DIR"):
        Path(os.environ["CI_DIR"], "test-totals.txt").write_text(
            " ".join(f"{v} {k}" for k, v in totals.items()) + "\n", encoding="utf-8"
        )
    if os.getenv("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write(
                "### Tests\n\n"
                + ", ".join(f"{v} {k}" for k, v in totals.items())
                + "\n\n"
            )
    if failed:
        raise SystemExit(1)


def rust_build():
    args = [
        "cargo",
        "build",
        "--workspace",
        "--exclude",
        "gitrun-dashboard-tauri",
        "--exclude",
        "gitrun-recovery",
        "--exclude",
        "gitrun-management",
        "--all-features",
        "--release",
        "--locked",
        "--timings",
        "--message-format=json-diagnostic-rendered-ansi",
    ]
    started = time.monotonic()
    logdir = Path(
        os.getenv(
            "CI_LOGS",
            Path(os.getenv("RUNNER_TEMP", tempfile.gettempdir()))
            / "gitrun-ci"
            / "logs",
        )
    )
    logdir.mkdir(parents=True, exist_ok=True)
    p = subprocess.Popen(
        args,
        cwd=ROOT,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        bufsize=1,
    )
    out = []
    assert p.stdout
    for line in p.stdout:
        out.append(line)
        print(cargo_console_text(line), end="")
    rc = p.wait()
    data = "".join(out)
    (logdir / "cargo_build_release.log").write_text(data, encoding="utf-8")
    cargo_json_annotations(data, render=False)
    elapsed = int(time.monotonic() - started)
    if os.getenv("CI_STEPS"):
        with open(os.environ["CI_STEPS"], "a", encoding="utf-8") as f:
            f.write(
                f"cargo build --release\t{'ok' if rc == 0 else 'fail'}\t{elapsed}\n"
            )
    if rc:
        raise SystemExit(rc)
    target = Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target")) / "release"
    rows = []
    if target.is_dir():
        for pth in sorted(target.iterdir()):
            if (
                pth.is_file()
                and os.access(pth, os.X_OK)
                and pth.suffix not in (".so", ".d")
            ):
                rows.append((pth.name, pth.stat().st_size))
    if os.getenv("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write("### Release binaries\n\n| Binary | Size |\n|---|---:|\n")
            for name, size in rows:
                f.write(f"| {name} | {size / 1048576:.1f} MB |\n")
            f.write("\n")


def rust_headless():
    failed = False
    failed |= not run_logged(
        "Compile every workspace crate and target without the Dashboard GUI",
        [
            "cargo",
            "check",
            "--locked",
            "--workspace",
            "--exclude",
            "gitrun-dashboard-tauri",
            "--all-targets",
        ],
    )
    failed |= not run_logged(
        "Headless workspace dependency graph excludes Tauri and WebKitGTK",
        [sys.executable, "scripts/ci/check-headless-dependencies.py"],
    )
    if failed:
        raise SystemExit(1)


def run_logged(label, args, cwd=ROOT, advisory=False, env=None, timeout=None):
    started = time.monotonic()
    slug = re.sub(r"[^A-Za-z0-9._-]", "_", label)
    logdir = Path(
        os.getenv(
            "CI_LOGS",
            Path(os.getenv("RUNNER_TEMP", tempfile.gettempdir()))
            / "gitrun-ci"
            / "logs",
        )
    )
    logdir.mkdir(parents=True, exist_ok=True)
    print(f"::group::▶ {label}")
    print("+", " ".join(map(str, args)), flush=True)
    is_cargo = bool(args) and Path(str(args[0])).name == "cargo"
    is_python = bool(args) and Path(str(args[0])).name.startswith("python")
    child_env = env
    if is_python:
        print(
            f"[DIAGNOSTIC] Python subprocess invoked | script={args[1] if len(args) > 1 else '<module>'} "
            f"| monotonic={time.monotonic():.6f}",
            flush=True,
        )
        child_env = os.environ.copy() if env is None else env.copy()
        child_env["PYTHONUNBUFFERED"] = "1"

    timed_out = False
    process = subprocess.Popen(
        list(map(str, args)),
        cwd=cwd,
        env=child_env,
        text=True,
        encoding="utf-8",
        errors="replace",
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        bufsize=1,
        start_new_session=True,
    )
    assert process.stdout is not None
    lines = queue.Queue()

    def collect_output():
        try:
            for item in process.stdout:
                lines.put(item)
        except Exception as error:
            lines.put(error)
        finally:
            lines.put(None)

    reader = threading.Thread(
        target=collect_output, name="ci-output-reader", daemon=True
    )
    reader.start()
    output = []

    deadline = None if timeout is None else started + timeout

    def terminate_owned_process_group():
        # The child has its own session/process group. Terminate descendants
        # that inherited stdout as well as the direct subprocess.
        try:
            os.killpg(process.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        reader.join(timeout=0.1)
        # The direct child may have exited while a descendant in the same
        # process group remains alive with stdout closed. Kill the group after
        # the grace period regardless of the reader state.
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        try:
            process.wait(timeout=1.0)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()

    reader_finished = False
    reader_error = None
    try:
        while True:
            if deadline is not None and time.monotonic() >= deadline:
                timed_out = True
                terminate_owned_process_group()
                break
            wait_for = (
                None if deadline is None else max(0.0, deadline - time.monotonic())
            )
            try:
                item = lines.get(timeout=wait_for)
            except queue.Empty:
                timed_out = True
                terminate_owned_process_group()
                break
            if item is None:
                reader_finished = True
                break
            if isinstance(item, BaseException):
                reader_error = item
                terminate_owned_process_group()
                break
            output.append(item)
            rendered = cargo_console_text(item) if is_cargo else item
            if rendered:
                print(rendered, end="", flush=True)

        # EOF on stdout does not imply the child has exited. Conversely, a
        # descendant may keep stdout open after the direct child exits. Both waits
        # are bounded by the same deadline.
        if not timed_out:
            try:
                if deadline is None:
                    process.wait()
                else:
                    process.wait(timeout=max(0.0, deadline - time.monotonic()))
            except subprocess.TimeoutExpired:
                timed_out = True
                terminate_owned_process_group()

        if timed_out:
            # Preserve every queued diagnostic, including a final partial line,
            # without requiring EOF from a descendant outside the owned group.
            drain_deadline = time.monotonic() + 0.5
            while not reader_finished and time.monotonic() < drain_deadline:
                try:
                    item = lines.get(
                        timeout=max(0.0, drain_deadline - time.monotonic())
                    )
                except queue.Empty:
                    break
                if item is None:
                    reader_finished = True
                    break
                if isinstance(item, BaseException):
                    reader_error = item
                    break
                output.append(item)
                rendered = cargo_console_text(item) if is_cargo else item
                if rendered:
                    print(rendered, end="", flush=True)
            reader.join(timeout=0.1)
        reader.join(timeout=0.1)
        if not reader.is_alive():
            process.stdout.close()
        returncode = (
            process.returncode if process.returncode is not None else process.wait()
        )

    except KeyboardInterrupt:
        # Cover interrupts from every point in the streaming loop, not only
        # queue.get()/wait(): stdout rendering and queue processing can also
        # receive SIGINT while the child process group is still alive.
        terminate_owned_process_group()
        reader.join(timeout=1.0)
        if not reader.is_alive():
            process.stdout.close()
        raise
    output_text = "".join(output)
    (logdir / (slug + ".log")).write_text(output_text, encoding="utf-8")
    if timed_out:
        returncode = 124
    elif reader_error is not None:
        returncode = 1
        output_text += f"\n[CI output reader failed: {reader_error}]\n"
        (logdir / (slug + ".log")).write_text(output_text, encoding="utf-8")
    display_output = cargo_console_text(output_text) if is_cargo else output_text
    elapsed = int(time.monotonic() - started)
    print("::endgroup::")
    steps = os.getenv("CI_STEPS")
    if steps:
        with open(steps, "a", encoding="utf-8") as f:
            f.write(
                f"{label}\t{'ok' if returncode == 0 else ('warn' if advisory else 'fail')}\t{elapsed}\n"
            )
    if returncode:
        detail = (
            f"timed out after {timeout}s" if timed_out else f"exit code {returncode}"
        )
        print(f"::{('warning' if advisory else 'error')} title={label}::{detail}")
        target = os.getenv("CI_TAILS")
        if target and not advisory:
            with open(target, "a", encoding="utf-8") as f:
                f.write(
                    f"### {label} ({detail})\n"
                    + "\n".join(display_output.splitlines()[-25:])
                    + "\n"
                )
    return returncode == 0


def python_quality_files():
    files = run(["git", "ls-files", "-z", "*.py"], capture=True).stdout.split("\0")
    files = [x for x in files if x]
    if not files:
        raise RuntimeError("No tracked Python files were found.")
    return files


def python_quality_interpreters():
    venv = Path(os.environ["RUNNER_TEMP"]) / "python-quality-venv"
    return venv, venv / "bin/python", venv / "bin/ruff"


def python_quality_setup():
    python_quality_files()
    venv, py, _ = python_quality_interpreters()
    if not py.is_file() and not run_logged(
        "Create isolated Python quality environment",
        [sys.executable, "-m", "venv", str(venv)],
    ):
        raise SystemExit(1)
    if not run_logged(
        "Install pinned Ruff 0.17.3",
        [
            str(py),
            "-m",
            "pip",
            "install",
            "--disable-pip-version-check",
            "ruff==0.17.3",
            "pyyaml==6.0.2",
        ],
    ):
        raise SystemExit(1)
    if not run_logged("Check Python quality interpreter", [str(py), "--version"]):
        raise SystemExit(1)
    if not run_logged(
        "Check Python package consistency", [str(py), "-m", "pip", "check"]
    ):
        raise SystemExit(1)


def python_compile():
    files = python_quality_files()
    _, py, _ = python_quality_interpreters()
    if not run_logged(
        "Compile all tracked Python files", [str(py), "-m", "compileall", "-q", *files]
    ):
        raise SystemExit(1)


def python_lint():
    files = python_quality_files()
    _, _, ruff = python_quality_interpreters()
    if not run_logged(
        "Lint Python with Python 3.11 compatibility",
        [
            str(ruff),
            "check",
            "--select",
            "E4,E7,E9,F",
            "--target-version",
            "py311",
            "--output-format=github",
            *files,
        ],
    ):
        raise SystemExit(1)


def python_tests():
    _, py, _ = python_quality_interpreters()
    if not run_logged(
        "Run Python unit tests",
        [
            str(py),
            "-m",
            "unittest",
            "discover",
            "-s",
            "scripts/tests",
            "-p",
            "test_*.py",
        ],
    ):
        raise SystemExit(1)


def python_quality():
    python_quality_setup()
    python_compile()
    python_lint()
    python_tests()


def sync_markdown():
    version = "".join((ROOT / "version.txt").read_text(encoding="utf-8").split())
    if not version:
        raise RuntimeError("version.txt is empty")
    script = ROOT / "scripts/sync-markdown-version.py"
    if not run_logged(
        "Synchronize Markdown source-version markers",
        [sys.executable, str(script), "--version", version],
    ):
        raise SystemExit(1)
    if not run_logged(
        "Check Markdown source-version markers",
        [sys.executable, str(script), "--check", "--version", version],
    ):
        raise SystemExit(1)


def cleanup_native_service_runtime_e2e_containers(registry: Path) -> None:
    try:
        names = registry.read_text(encoding="utf-8").splitlines()
    except FileNotFoundError:
        return
    for name in dict.fromkeys(names):
        if not re.fullmatch(r"gitrun-e2e-(?:systemd|openrc|runit)-[0-9a-f]{8}", name):
            print(
                f"WARNING: refusing unexpected native E2E container name in cleanup registry: {name!r}",
                file=sys.stderr,
            )
            continue
        try:
            result = subprocess.run(
                ["docker", "rm", "--force", name],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.PIPE,
                text=True,
                check=False,
                timeout=30,
            )
        except (OSError, subprocess.TimeoutExpired) as error:
            print(
                f"WARNING: could not remove native E2E container {name}: {error}",
                file=sys.stderr,
            )
            continue
        if result.returncode and "no such container" not in result.stderr.lower():
            print(
                f"WARNING: could not remove native E2E container {name}: {result.stderr.strip()}",
                file=sys.stderr,
            )
    registry.unlink(missing_ok=True)


def native_service_runtime_e2e():
    cargo_target_dir = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    if not cargo_target_dir.is_absolute():
        cargo_target_dir = ROOT / cargo_target_dir
    gnu_binary = ROOT / "canonical" / "gnu" / "gitrun"
    musl_binary = ROOT / "canonical" / "musl" / "gitrun"
    if not run_logged(
        "Build native service-manager installer test driver",
        [
            "cargo",
            "build",
            "--locked",
            "-p",
            "gitrun-setup",
            "--example",
            "native-service-manager-e2e",
        ],
        timeout=1800,
    ):
        raise SystemExit(1)
    installer = cargo_target_dir / "debug" / "examples" / "native-service-manager-e2e"
    if not installer.is_file():
        raise SystemExit("native service-manager installer test driver was not built")
    installer.chmod(0o755)

    # Alpine uses musl. Build a matching installer driver instead of trying to
    # execute the runner's GNU/glibc binary inside the OpenRC container.
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    cross_binary = cargo_home / "bin" / "cross"
    if not cross_binary.is_file():
        install_cross()
    if not cross_binary.is_file():
        raise RuntimeError("cross was not installed for the musl E2E installer build")
    musl_target = "x86_64-unknown-linux-musl"
    if not run_logged(
        "Build musl native service-manager installer test driver",
        [
            str(cross_binary),
            "build",
            "--locked",
            "-p",
            "gitrun-setup",
            "--example",
            "native-service-manager-e2e",
            "--target",
            musl_target,
        ],
        timeout=1800,
    ):
        raise SystemExit(1)
    musl_installer = (
        cargo_target_dir
        / musl_target
        / "debug"
        / "examples"
        / "native-service-manager-e2e"
    )
    if not musl_installer.is_file():
        raise SystemExit(
            "musl native service-manager installer test driver was not built"
        )
    musl_installer.chmod(0o755)
    for binary in (gnu_binary, musl_binary):
        if not binary.is_file():
            raise SystemExit(
                f"missing canonical service-manager test artifact: {binary}"
            )
        binary.chmod(0o755)
        if not os.access(binary, os.X_OK):
            raise SystemExit(
                f"service-manager test artifact is not executable: {binary}"
            )
    registry_root = Path(os.environ.get("RUNNER_TEMP", tempfile.gettempdir()))
    registry_root.mkdir(parents=True, exist_ok=True)
    registry = registry_root / f"gitrun-native-service-e2e-{os.getpid()}.containers"
    registry.write_text("", encoding="utf-8")
    child_env = os.environ.copy()
    child_env["GITRUN_NATIVE_SERVICE_E2E_CONTAINER_REGISTRY"] = str(registry)
    try:
        if not run_logged(
            "Real PID-1 service-manager lifecycle tests",
            [
                sys.executable,
                str(ROOT / "scripts/ci/test-native-service-manager-runtime.py"),
                "--binary",
                str(gnu_binary),
                "--musl-binary",
                str(musl_binary),
                "--installer",
                str(installer),
                "--musl-installer",
                str(musl_installer),
            ],
            env=child_env,
            timeout=3500,
        ):
            raise SystemExit(1)
    finally:
        # run_logged owns the child process group, but Docker containers are
        # daemon-owned and survive SIGKILL. Clean them from this parent process
        # after timeout, interruption, or an ordinary test exit.
        cleanup_native_service_runtime_e2e_containers(registry)


def native_service_contracts():
    if not run_logged(
        "Validate all native service-manager and package lifecycle resources",
        [sys.executable, "scripts/ci/check-native-service-managers.py"],
    ):
        raise SystemExit(1)


def release_contracts():
    checks = [
        "scripts/ci/check-updater-release-policy.py",
        "scripts/ci/check-desktop-appimage-contracts.py",
        "scripts/ci/check-release-workflow-contracts.py",
    ]
    failed = False
    for script in checks:
        failed |= not run_logged(Path(script).stem, [sys.executable, script])
    if failed:
        raise SystemExit(1)


def install_kani():
    if not run_logged(
        "Install pinned Kani verifier",
        ["cargo", "install", "--locked", "kani-verifier", "--version", "0.68.0"],
    ):
        raise SystemExit(1)
    if not run_logged("Prepare Kani CBMC toolchain", ["cargo", "kani", "setup"]):
        raise SystemExit(1)


def npm_hash():
    value = tracked_hash(["**/package-lock.json", "!**/node_modules/**"])
    ghfile("GITHUB_OUTPUT", f"hash={value}\n")


def cache_note(name, primary, matched, path):
    if not matched:
        result = "miss"
    elif matched == primary:
        result = "exact"
    else:
        result = "partial"
    size = "-"
    if result != "miss":
        total = 0
        paths = (
            [Path(path)]
            if isinstance(path, (str, os.PathLike))
            else [Path(x) for x in path]
        )
        for base in paths:
            if base.is_file():
                total += base.stat().st_size
            elif base.is_dir():
                for item in base.rglob("*"):
                    if item.is_file():
                        try:
                            total += item.stat().st_size
                        except OSError:
                            pass
        size = f"{total / 1024 / 1024:.1f} MB"
    ci = Path(
        os.getenv(
            "CI_CACHES", Path(os.getenv("CI_DIR", tempfile.gettempdir())) / "caches.tsv"
        )
    )
    with ci.open("a", encoding="utf-8") as f:
        f.write(f"{name}\t{result}\t{size}\t{primary}\t{matched}\n")
    print(f"cache {name}: {result} ({size})")


def npm_validate():
    cache = Path(os.environ["NPM_CONFIG_CACHE"])
    cache.mkdir(parents=True, exist_ok=True)
    cache_note("npm", os.getenv("PRIMARY", ""), os.getenv("MATCHED", ""), str(cache))
    for tool in ("node", "npm"):
        run([tool, "--version"])
    listing = run(["git", "ls-files"], capture=True).stdout.splitlines()
    packages = sorted(x for x in listing if re.search(r"(^|/)package\.json$", x))
    print(f"{len(packages)} package.json files found")
    if not packages:
        raise RuntimeError("No tracked package.json files were found")
    failures = 0

    def logged(label, args, cwd):
        nonlocal failures
        start = time.monotonic()
        slug = re.sub(r"[^A-Za-z0-9._-]", "_", label)
        logdir = Path(
            os.getenv(
                "CI_LOGS",
                Path(os.getenv("RUNNER_TEMP", tempfile.gettempdir()))
                / "gitrun-ci"
                / "logs",
            )
        )
        logdir.mkdir(parents=True, exist_ok=True)
        p = subprocess.run(args, cwd=cwd, text=True, capture_output=True, check=False)
        output = p.stdout + (p.stderr if p.stderr else "")
        print(output, end="" if output.endswith("\n") or not output else "\n")
        (logdir / (slug + ".log")).write_text(output, encoding="utf-8")
        elapsed = int(time.monotonic() - start)
        steps = os.getenv("CI_STEPS")
        if steps:
            with open(steps, "a", encoding="utf-8") as f:
                f.write(
                    f"{label}\t{'ok' if p.returncode == 0 else 'fail'}\t{elapsed}\n"
                )
        if p.returncode:
            failures += 1
            print(f"::error title={label}::exit code {p.returncode}")
            tails = os.getenv("CI_TAILS")
            if tails:
                with open(tails, "a", encoding="utf-8") as f:
                    f.write(
                        f"### {label} (exit {p.returncode})\n"
                        + "\n".join(output.splitlines()[-25:])
                        + "\n"
                    )
        return p.returncode == 0

    for pj in packages:
        directory = ROOT / Path(pj).parent
        rel = Path(pj).parent.as_posix()
        label = f"[{rel}]"
        manifest = json.loads((ROOT / pj).read_text(encoding="utf-8"))
        scripts = manifest.get("scripts") or {}
        lock = directory / "package-lock.json"
        bad = False
        if lock.is_file():
            ok = logged(
                label + " npm ci",
                ["npm", "ci", "--ignore-scripts", "--no-audit", "--no-fund"],
                directory,
            )
        else:
            print(
                f"::warning::{rel}: no package-lock.json; install without a lockfile is not reproducible"
            )
            ok = logged(
                label + " npm install",
                ["npm", "install", "--ignore-scripts", "--no-audit", "--no-fund"],
                directory,
            )
        if not ok:
            continue

        def step(title, args):
            nonlocal_bad = not logged(label + " " + title, args, directory)
            return nonlocal_bad

        if "lint" in scripts:
            bad |= step("npm run lint", ["npm", "run", "lint"])
        if "typecheck" in scripts:
            bad |= step("npm run typecheck", ["npm", "run", "typecheck"])
        elif (directory / "tsconfig.json").is_file() and (
            directory / "node_modules/.bin/tsc"
        ).exists():
            bad |= step(
                "tsc --noEmit",
                ["node_modules/.bin/tsc", "--noEmit", "--pretty", "false"],
            )
        if (
            "lint" not in scripts
            and any(
                (directory / x).exists()
                for x in (
                    "eslint.config.js",
                    "eslint.config.mjs",
                    ".eslintrc",
                    ".eslintrc.json",
                )
            )
            and (directory / "node_modules/.bin/eslint").exists()
        ):
            bad |= step("eslint", ["node_modules/.bin/eslint", ".", "--max-warnings=0"])
        if (
            any(
                (directory / x).exists()
                for x in (
                    "stylelint.config.js",
                    "stylelint.config.mjs",
                    ".stylelintrc",
                    ".stylelintrc.json",
                )
            )
            and (directory / "node_modules/.bin/stylelint").exists()
        ):
            bad |= step("stylelint", ["node_modules/.bin/stylelint", "**/*.css"])
        base = "" if rel == "." else rel + "/"
        bad |= step(
            "node --check (tracked JS)",
            [
                sys.executable,
                str(ROOT / "scripts/ci/check-tracked-javascript.py"),
                base,
                label,
            ],
        )
        if "test" in scripts:
            bad |= step("npm test", ["npm", "test"])
        if "build" in scripts:
            bad |= step("npm run build", ["npm", "run", "build"])
        if bad:
            failures += 1
    if failures:
        raise SystemExit(1)


def npm_prune():
    cache = Path(os.environ["NPM_CONFIG_CACHE"])
    total = 0
    if cache.exists():
        for p in cache.rglob("*"):
            if p.is_file():
                try:
                    total += p.stat().st_size
                except OSError:
                    pass
    mb = total // (1024 * 1024)
    limit = int(os.getenv("NPM_CACHE_MAX_MB", "600"))
    if mb > limit:
        print(f"::warning::npm cache is {mb} MB (limit {limit} MB): not saving it")
        shutil.rmtree(cache, ignore_errors=True)
        ghfile("GITHUB_OUTPUT", "save=false\n")
    else:
        print(f"npm cache {mb} MB (limit {limit} MB)")
        ghfile("GITHUB_OUTPUT", "save=true\n")


def npm_save_report():
    outcome = os.getenv("NPM_OUTCOME", "skipped")
    matched = os.getenv("NPM_MATCH", "")
    primary = os.getenv("NPM_PRIMARY", "")
    if outcome == "success":
        result = "saved"
    elif outcome == "failure":
        result = "save failed (continue-on-error)"
    elif os.getenv("CACHE_WRITE_ALLOWED") != "true":
        result = "not saved (fork pull-request cache-write policy)"
    elif matched and matched == primary:
        result = "not saved (exact cache already restored)"
    elif os.getenv("NPM_PRUNE_SAVE") != "true":
        result = "not saved (npm cache exceeded size limit)"
    else:
        result = "skipped (job did not reach cache save)"
    target = os.getenv("CI_DETAILS") or os.getenv("GITHUB_STEP_SUMMARY")
    if target:
        with open(target, "a", encoding="utf-8") as f:
            f.write(
                f"### Cache save activity\n\n| Cache | Save result |\n|---|---|\n| npm | {result} |\n\n"
            )


def npm_audit():
    cache = Path(os.environ["NPM_CONFIG_CACHE"])
    cache.mkdir(parents=True, exist_ok=True)
    cache_note("npm", os.getenv("PRIMARY", ""), os.getenv("MATCHED", ""), str(cache))
    packages = sorted(
        x
        for x in run(["git", "ls-files"], capture=True).stdout.splitlines()
        if re.search(r"(^|/)package\.json$", x)
    )
    failed = False
    for pj in packages:
        directory = ROOT / Path(pj).parent
        if not (directory / "package-lock.json").is_file():
            print(
                f"::warning::{directory.relative_to(ROOT)}: no package-lock.json; generating one for audit"
            )
            p = subprocess.run(
                [
                    "npm",
                    "install",
                    "--package-lock-only",
                    "--ignore-scripts",
                    "--no-audit",
                    "--no-fund",
                ],
                cwd=directory,
                check=False,
            )
            if p.returncode:
                failed = True
                continue
        p = subprocess.run(
            ["npm", "audit", "--audit-level=high", "--json"],
            cwd=directory,
            text=True,
            capture_output=True,
            check=False,
        )
        output = p.stdout or p.stderr
        try:
            data = json.loads(p.stdout)
        except (ValueError, TypeError):
            data = {}
        vulnerabilities = data.get("metadata", {}).get("vulnerabilities", {})
        high = int(vulnerabilities.get("high", 0))
        critical = int(vulnerabilities.get("critical", 0))
        if high or critical:
            print(
                f"::error file={pj},title=npm audit high::high={high}, critical={critical}"
            )
            for name, detail in (data.get("vulnerabilities") or {}).items():
                if detail.get("severity") not in ("high", "critical"):
                    continue
                via = detail.get("via") or []
                source = next((x for x in via if isinstance(x, dict)), {})
                title = (
                    (source.get("title") or name)
                    .replace("%", "%25")
                    .replace("\n", "%0A")
                )
                url = source.get("url", "")
                print(
                    f"::error file={pj},title={title}::{detail.get('severity')} vulnerability in {name}; range {detail.get('range', 'unknown')}; {url}"
                )
                if os.getenv("CI_ANNOT"):
                    with open(os.environ["CI_ANNOT"], "a", encoding="utf-8") as f:
                        f.write(
                            f"• {pj} [{detail.get('severity')}] {name}: {title} {url}\n"
                        )
        if p.returncode:
            print(output)
            failed = True
    if failed:
        raise SystemExit(1)


def job_report():
    ci = Path(
        os.getenv("CI_DIR", str(Path(os.getenv("RUNNER_TEMP", "/tmp")) / "gitrun-ci"))
    )
    ci.mkdir(parents=True, exist_ok=True)
    os.environ.setdefault("CI_DIR", str(ci))
    started = (
        (ci / "t0").read_text().strip()
        if (ci / "t0").exists()
        else str(int(time.time()))
    )
    secs = max(0, int(time.time()) - int(started))
    started_at = (
        (ci / "started_at").read_text().strip()
        if (ci / "started_at").exists()
        else "unavailable"
    )
    generated = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    status = os.getenv("GITRUN_JOB_STATUS", "unknown")
    label = {"success": "success", "failure": "failure", "cancelled": "cancelled"}.get(
        status, f"unavailable ({status})"
    )
    writer = ROOT / "scripts/ci/ci-job-report.py"
    if writer.is_file():
        run([sys.executable, str(writer), "write"])
    else:
        print(
            "::error::canonical job-result writer is missing; report artifact was not generated"
        )

    def read_lines(path):
        return path.read_text(encoding="utf-8").splitlines() if path.exists() else []

    steps = [line.split("\t") for line in read_lines(ci / "steps.tsv") if line]
    caches = [line.split("\t") for line in read_lines(ci / "caches.tsv") if line]
    details = read_lines(ci / "details.md")
    annotations = read_lines(ci / "annotations.txt")
    tails = read_lines(ci / "tails.txt")
    out = [
        "# GitRun CI job report",
        "",
        "| Field | Runtime value |",
        "|---|---|",
        f"| Job | {os.getenv('GITHUB_JOB', 'job')} |",
        f"| Result | **{label}** |",
        f"| Execution duration | {secs // 60}m{secs % 60:02d}s |",
        f"| Measurement started (UTC) | {started_at} |",
        f"| Report generated (UTC) | {generated} |",
        f"| Runner | {os.getenv('RUNNER_NAME', 'unknown')} ({os.getenv('RUNNER_OS', 'unknown')}/{os.getenv('RUNNER_ARCH', 'unknown')}) |",
        f"| Commit | {os.getenv('GITHUB_SHA', '')[:12]} |",
        f"| Run | [{os.getenv('GITHUB_RUN_ID', 'unknown')}]({os.getenv('GITHUB_SERVER_URL', 'https://github.com')}/{os.getenv('GITHUB_REPOSITORY', 'unknown')}/actions/runs/{os.getenv('GITHUB_RUN_ID', '')}) |",
        "",
        "_Duration is measured from completion of the shared CI helper bootstrap and runner diagnostics. Runner queue time and checkout are excluded. Skipped jobs cannot write a job-local summary; their status is reported by the workflow-level verification summary._",
        "",
        "## Step results and timings",
        "",
    ]
    if steps:
        out += ["| Step / check | Result | Time |", "|---|---|---:|"]
        for row in steps:
            name = row[0].replace("|", "\\|")
            state = row[1] if len(row) > 1 else "failure"
            try:
                duration = int(row[2]) if len(row) > 2 else 0
            except ValueError:
                duration = 0
            result = {"ok": "success", "warn": "warning"}.get(state, "failure")
            out.append(f"| {name} | {result} | {duration // 60}m{duration % 60:02d}s |")
    else:
        out.append(
            "_No instrumented command or check steps were recorded for this job. Setup/action step timing remains available in the Actions run view._"
        )
    out += ["", "## Cache activity", ""]
    if caches:
        out += [
            "| Cache | Restore result | Restored size | Matched key | Requested key |",
            "|---|---|---:|---|---|",
        ]
        for row in caches:
            row = (row + [""] * 5)[:5]
            out.append("| " + " | ".join(x or "—" for x in row) + " |")
    else:
        out.append("_No cache restore operation was recorded for this job._")
    out += ["", "## Job-specific details", ""]
    out += (
        details
        if details
        else ["_This job did not produce additional detail sections._"]
    )
    out.append("")
    if annotations:
        out += ["## Error annotations", ""] + annotations[:40] + [""]
    report = ci / "report.md"
    report.write_text("\n".join(out) + "\n", encoding="utf-8")
    summary = os.getenv("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write(report.read_text(encoding="utf-8"))
    cache_out = (
        " ".join(f"{row[0]}={row[1]}" for row in caches if len(row) > 1) or "not-used"
    )
    error_text = "\n".join(annotations if annotations else tails)[:1800]
    ghfile(
        "GITHUB_OUTPUT",
        f"secs={secs}\ncache={cache_out}\nerrors<<GITRUN_EOF\n{error_text}\nGITRUN_EOF\n",
    )


def variables_report():
    writer = ROOT / "scripts/ci/ci-job-report.py"
    if writer.is_file():
        run([sys.executable, str(writer), "write"])
    started = int(os.getenv("GITRUN_JOB_STARTED", str(int(time.time()))))
    secs = max(0, int(time.time()) - started)
    verify_secs = os.getenv("GITRUN_VERIFY_SECS", "unavailable")
    status = os.getenv("GITRUN_JOB_STATUS", "unknown")
    generated = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    details = (
        Path(os.getenv("RUNNER_TEMP", tempfile.gettempdir()))
        / "gitrun-variables-details.md"
    )
    out = [
        "# GitRun CI job report",
        "",
        "| Field | Runtime value |",
        "|---|---|",
        "| Job | Repository CI variables |",
        f"| Result | **{status}** |",
        f"| Execution duration | {secs}s |",
        f"| Measurement started (UTC) | {os.getenv('GITRUN_JOB_STARTED_UTC', 'unavailable')} |",
        f"| Report generated (UTC) | {generated} |",
        f"| Runner | {os.getenv('RUNNER_NAME', 'unknown')} ({os.getenv('RUNNER_OS', 'unknown')}/{os.getenv('RUNNER_ARCH', 'unknown')}) |",
        f"| Commit | {os.getenv('GITHUB_SHA', '')[:12]} |",
        f"| Run | {os.getenv('GITHUB_RUN_ID', 'unknown')} |",
        "",
        "_Skipped jobs do not execute a job-local report; their status is shown in the workflow-level verification summary._",
        "",
        "## Step results and timings",
        "",
        "| Step | Result | Time |",
        "|---|---|---:|",
        f"| Verify repository variables | {os.getenv('VERIFY_OUTCOME', 'unavailable')} | {verify_secs}s |",
        "",
        "## Cache activity",
        "",
        "_No cache restore operation was recorded for this job._",
        "",
        "## Job-specific details",
        "",
    ]
    out += (
        details.read_text(encoding="utf-8").splitlines()
        if details.exists()
        else ["_No details were captured._"]
    )
    summary = os.getenv("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write("\n".join(out) + "\n")
    errors = (
        ""
        if os.getenv("VERIFY_OUTCOME") == "success"
        else "Repository CI variable verification ended with: "
        + os.getenv("VERIFY_OUTCOME", "unavailable")
    )
    ghfile(
        "GITHUB_OUTPUT",
        f"secs={secs}\ncache=not-used\nerrors<<GITRUN_EOF\n{errors}\nGITRUN_EOF\n",
    )


def miri_setup():
    run(["cargo", "+nightly-2026-11-06", "miri", "setup"])


def miri_test():
    toolchain = "+nightly-2026-11-06"
    name = "canonical_premade_runner_source_is_immutable"
    source = "crates/gitrun-updater/src/lib.rs"
    listed = run(
        [
            "cargo",
            toolchain,
            "miri",
            "test",
            "--locked",
            "-p",
            "gitrun-updater",
            "--lib",
            "--",
            "--list",
        ],
        capture=True,
    ).stdout
    if not any(name + ": test" in line for line in listed.splitlines()):
        raise RuntimeError(f"required Miri test was not found: {name}")
    run(
        [
            "cargo",
            toolchain,
            "miri",
            "test",
            "--locked",
            "-p",
            "gitrun-updater",
            "--lib",
            name,
        ]
    )
    coverage = (
        Path(os.getenv("RUNNER_TEMP", tempfile.gettempdir()))
        / "gitrun-miri-source-coverage.tsv"
    )
    coverage.write_text(f"MIRI_TESTED\t{source}\t{name}\n", encoding="utf-8")
    summary = os.getenv("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write("### Miri interpreter coverage\n\n| Scope | Status |\n|---|---|\n")
            f.write(f"| {source}::{name} | **MIRI_TESTED** |\n")
            f.write(
                "| Other Rust sources | NOT IN SCOPE for this targeted Miri run |\n\n"
            )
            f.write(
                "Miri executes one deterministic, pure updater-source test under the interpreter. It does not claim whole-workspace Miri coverage or replace Kani, Clippy, Cargo tests, or package checks.\n\n"
            )


def verify_runner():
    checks = []
    steps = []

    def check(level, name, fn):
        start = time.monotonic()
        try:
            detail = fn() or "ok"
            status = "ok"
            print(
                f"OK {name}"
                + (f" — {detail.splitlines()[0]}" if detail != "ok" else "")
            )
        except Exception as exc:
            detail = str(exc).splitlines()[0] or type(exc).__name__
            status = "fail"
            if level == "error":
                print(f"::error title={name}::{detail}")
            else:
                print(f"::warning title={name}::{detail}")
            print(f"FAIL {name} — {detail}")
        elapsed = int(time.monotonic() - start)
        checks.append((level, status, name, detail))
        steps.append(
            (
                name,
                "ok" if status == "ok" else ("warn" if level == "warn" else "fail"),
                elapsed,
            )
        )

    def require_platform():
        if os.getenv("RUNNER_OS") != "Linux":
            raise RuntimeError(f"RUNNER_OS={os.getenv('RUNNER_OS')} (Linux required)")
        if os.getenv("RUNNER_ARCH") not in ("X64", "ARM64"):
            raise RuntimeError(f"unsupported architecture {os.getenv('RUNNER_ARCH')}")
        return f"{os.getenv('RUNNER_OS')}/{os.getenv('RUNNER_ARCH')} on {os.getenv('RUNNER_NAME', 'unknown')}"

    def writable_dirs():
        for key in ("GITHUB_WORKSPACE", "RUNNER_TEMP", "RUNNER_TOOL_CACHE"):
            p = Path(os.environ[key])
            if not p.is_dir() or not os.access(p, os.W_OK):
                raise RuntimeError(f"{p} is missing or not writable")
        return "workspace, temp and tool cache are writable"

    def executable_temp():
        path = Path(os.environ["RUNNER_TEMP"]) / "exec-probe.py"
        path.write_text(
            "#!/usr/bin/env python3\nraise SystemExit(0)\n", encoding="utf-8"
        )
        path.chmod(0o755)
        try:
            p = subprocess.run([str(path)], capture_output=True, check=False)
            if p.returncode:
                raise RuntimeError("RUNNER_TEMP does not allow executable files")
        finally:
            path.unlink(missing_ok=True)
        return "RUNNER_TEMP allows execution"

    def commands(names):
        missing = [x for x in names if shutil.which(x) is None]
        if missing:
            raise RuntimeError("missing: " + ", ".join(missing))
        return "all present"

    def host(name):
        req = urllib.request.Request("https://" + name + "/", method="HEAD")
        try:
            with urllib.request.urlopen(req, timeout=10) as response:
                code = response.status
        except urllib.error.HTTPError as exc:
            code = exc.code
        if not code:
            raise RuntimeError("unreachable: " + name)
        return f"HTTP {code}"

    def repo_api():
        req = urllib.request.Request(
            "https://api.github.com/repos/" + os.environ["GITHUB_REPOSITORY"],
            headers={
                "Authorization": "Bearer " + os.environ["GH_TOKEN"],
                "Accept": "application/vnd.github+json",
            },
        )
        with urllib.request.urlopen(req, timeout=20) as response:
            response.read(1)
        return "repository readable with the job token"

    def rate_limit():
        req = urllib.request.Request(
            "https://api.github.com/rate_limit",
            headers={"Authorization": "Bearer " + os.environ["GH_TOKEN"]},
        )
        with urllib.request.urlopen(req, timeout=20) as response:
            data = json.load(response)
        core = data["resources"]["core"]
        return f"API quota {core['remaining']}/{core['limit']} left"

    def clock():
        req = urllib.request.Request("https://api.github.com", method="HEAD")
        with urllib.request.urlopen(req, timeout=10) as response:
            date = response.headers.get("Date")
        if not date:
            raise RuntimeError("no Date header received")
        remote = email.utils.parsedate_to_datetime(date).timestamp()
        skew = int(time.time() - remote)
        if abs(skew) > 120:
            raise RuntimeError(
                f"clock skew {skew}s (TLS and cache signatures may fail)"
            )
        return f"clock skew {skew}s"

    def docker_check():
        if not shutil.which("docker"):
            raise RuntimeError("Docker CLI not installed: docker job will be skipped")
        if not Path("/var/run/docker.sock").is_socket():
            raise RuntimeError("Docker socket unavailable")
        if subprocess.run(
            ["docker", "info"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        ).returncode:
            raise RuntimeError("Docker daemon not accessible to this user")
        p = subprocess.run(
            ["docker", "--version"], text=True, capture_output=True, check=True
        )
        return p.stdout.strip()

    def actions_env():
        required = (
            "GITHUB_REPOSITORY",
            "GITHUB_SHA",
            "GITHUB_WORKSPACE",
            "RUNNER_NAME",
            "RUNNER_TEMP",
            "RUNNER_TOOL_CACHE",
        )
        missing = [x for x in required if not os.getenv(x)]
        if missing:
            raise RuntimeError("empty environment values: " + ", ".join(missing))
        return "GitHub Actions environment is usable"

    check("error", "platform", require_platform)
    check("error", "writable directories", writable_dirs)
    check("error", "RUNNER_TEMP executable", executable_temp)
    check(
        "error",
        "required commands",
        lambda: commands(
            (
                "bash",
                "git",
                "curl",
                "tar",
                "gzip",
                "xz",
                "sha256sum",
                "awk",
                "sed",
                "grep",
                "find",
            )
        ),
    )
    check(
        "warn",
        "build tools (Rust/Tauri jobs)",
        lambda: commands(("cc", "pkg-config", "make")),
    )
    check("warn", "optional tools", lambda: commands(("docker",)))
    check("error", "GitHub Actions environment", actions_env)
    check("error", "network: github.com", lambda: host("github.com"))
    check("error", "network: api.github.com", lambda: host("api.github.com"))
    check("error", "repository access", repo_api)
    check("warn", "API rate limit", rate_limit)
    check("warn", "clock", clock)
    for domain in (
        "codeload.github.com",
        "release-assets.githubusercontent.com",
        "index.crates.io",
        "static.crates.io",
        "static.rust-lang.org",
        "sh.rustup.rs",
        "registry.npmjs.org",
        "download.docker.com",
        "pypi.org",
    ):
        check("warn", "network: " + domain, lambda domain=domain: host(domain))
    check("warn", "docker", docker_check)
    summary = [
        "### Runner environment — "
        + os.getenv("RUNNER_NAME", "unknown")
        + " ("
        + os.getenv("RUNNER_ARCH", "unknown")
        + ")",
        "",
        "| Check | Result | Detail |",
        "|---|---|---|",
    ]
    bad = False
    for level, status, name, detail in checks:
        mark = "yes" if status == "ok" else ("warning" if level == "warn" else "failed")
        escaped_detail = detail.replace("|", "\\|")
        summary.append(f"| {name} | {mark} | {escaped_detail} |")
        if status == "fail" and level == "error":
            bad = True
    target = os.getenv("CI_DETAILS") or os.getenv("GITHUB_STEP_SUMMARY")
    if target:
        with open(target, "a", encoding="utf-8") as stream:
            stream.write("\n".join(summary) + "\n\n")
    if os.getenv("CI_CHECKS"):
        with open(os.environ["CI_CHECKS"], "a", encoding="utf-8") as stream:
            for level, status, name, detail in checks:
                stream.write(f"{level}\t{status}\t{name}\t{detail.splitlines()[0]}\n")
    if os.getenv("CI_STEPS"):
        with open(os.environ["CI_STEPS"], "a", encoding="utf-8") as stream:
            for name, status, elapsed in steps:
                stream.write(f"{name}\t{status}\t{elapsed}\n")
    if bad:
        raise SystemExit(1)


def install_yaml_parser():
    try:
        import yaml  # noqa: F401

        print("PyYAML already available")
        return
    except ImportError:
        pass
    version = "6.0.2"
    target = Path(os.environ["RUNNER_TOOL_CACHE"]) / "gitrun-tools" / "pyyaml" / version
    if not (target / "yaml").is_dir():
        target.mkdir(parents=True, exist_ok=True)
        run(
            [
                sys.executable,
                "-m",
                "pip",
                "install",
                "--quiet",
                "--disable-pip-version-check",
                "--no-cache-dir",
                "--target",
                str(target),
                f"pyyaml=={version}",
            ]
        )
    old = os.getenv("PYTHONPATH", "")
    ghfile("GITHUB_ENV", f"PYTHONPATH={target}{os.pathsep + old if old else ''}\n")


def set_version():
    version = "".join((ROOT / "version.txt").read_text(encoding="utf-8").split())
    if not version:
        raise RuntimeError("version.txt is empty")
    ghfile("GITHUB_ENV", f"VERSION_NUMBER={version}\nVERSION=v{version}\n")
    print(f"Release version: {version}")


def restore_canonical():
    src = ROOT / "canonical" / "gitrun"
    if not src.is_file() or src.stat().st_size == 0:
        raise FileNotFoundError(f"missing or empty canonical executable: {src}")
    src.chmod(0o755)
    if os.getenv("TARGET"):
        dst = src.with_name("gitrun-" + os.environ["TARGET"])
        src.replace(dst)


def validate_cargo_lockfiles():
    raw = run(["git", "ls-files", "-z"], capture=True).stdout
    locks = []
    for name in filter(None, raw.split("\0")):
        path = ROOT / name
        if name == "Cargo.lock":
            locks.append(name)
        elif path.is_file():
            try:
                with path.open(encoding="utf-8") as source:
                    first = source.readline()
            except (OSError, UnicodeError):
                continue
            if first.startswith("# This file is automatically @generated by Cargo."):
                locks.append(name)
    if not locks:
        raise RuntimeError("No Cargo lockfile was discovered in the repository")
    print(
        f"Discovered Cargo lockfiles ({len(locks)}):\n"
        + "\n".join("  - " + name for name in locks)
    )
    failed = False
    for lock in locks:
        if lock == "Cargo.lock":
            result = run(
                [
                    "cargo",
                    "tree",
                    "--manifest-path",
                    str(ROOT / "Cargo.toml"),
                    "--workspace",
                    "--locked",
                    "--depth",
                    "0",
                ],
                check=False,
            )
        elif lock == "crates/gitrun-setup/src/runner-bootstrap.lock":
            with tempfile.TemporaryDirectory(
                prefix="gitrun-bootstrap-lock-"
            ) as directory:
                temporary = Path(directory)
                (temporary / "crates").mkdir()
                manifest = '[workspace]\nresolver = "2"\nmembers = ["crates/gitrun-core", "crates/gitrun-exe", "crates/gitrun-gsr", "crates/gitrun-platform"]\n'
                (temporary / "Cargo.toml").write_text(manifest, encoding="utf-8")
                shutil.copy2(ROOT / lock, temporary / "Cargo.lock")
                for crate in (
                    "gitrun-core",
                    "gitrun-exe",
                    "gitrun-gsr",
                    "gitrun-platform",
                ):
                    shutil.copytree(
                        ROOT / "crates" / crate, temporary / "crates" / crate
                    )
                result = run(
                    [
                        "cargo",
                        "tree",
                        "--manifest-path",
                        str(temporary / "Cargo.toml"),
                        "--workspace",
                        "--locked",
                        "--depth",
                        "0",
                    ],
                    check=False,
                )
        else:
            print(f"::error::Unvalidated Cargo lockfile discovered: {lock}")
            failed = True
            continue
        failed |= result.returncode != 0
    if failed:
        raise SystemExit(1)


CMDS = {
    "bootstrap": bootstrap,
    "selftest": selftest,
    "rust-source-inventory": rust_source_inventory,
    "install-verus": install_verus,
    "garr-apt-canary": garr_apt_canary,
    "docker-tools": docker_tools,
    "actionlint": actionlint,
    "zizmor-audit": zizmor_audit,
    "ensure-powershell": ensure_powershell,
    "rust-audit-cache-report": rust_audit_cache_report,
    "rust-keys": rust_keys,
    "tauri-system-deps": tauri_system_deps,
    "tauri-linux-deps": tauri_linux_deps,
    "metadata-tools": metadata_tools,
    "package-inspection-tools": package_inspection_tools,
    "release-inspection-tools": release_inspection_tools,
    "assemble-release-assets": assemble_release_assets,
    "detect-migration-release": detect_migration_release,
    "release-version-metadata": release_version_metadata,
    "release-common-inputs": release_common_inputs,
    "docker-builder": docker_builder,
    "docker-hashes": docker_hashes,
    "docker-compose-lint": docker_compose_lint,
    "docker-build-images": docker_build_images,
    "docker-cleanup": docker_cleanup,
    "tauri-frontend-install": lambda: tauri_frontend_install(False),
    "tauri-security-tests": tauri_security_tests,
    "tauri-build": tauri_build,
    "tauri-bundle": tauri_bundle,
    "recovery-gui-test": recovery_gui_test,
    "recovery-build": recovery_build,
    "tauri-frontend-ci": tauri_frontend_ci,
    "normalize-tauri-icons": normalize_tauri_icons,
    "tauri-arm64-build": tauri_arm64_build,
    "privileged-mount-test": privileged_mount_test,
    "target-cache-save-report": target_cache_save_report,
    "platform-contracts": platform_contracts,
    "multidistro-contracts": multidistro_contracts,
    "rust-audit": rust_audit,
    "target-cache-note": target_cache_note,
    "cross-runtime": cross_runtime,
    "install-cross": install_cross,
    "cross-build": cross_build,
    "shell-quality": shell_quality,
    "powershell-quality": powershell_quality,
    "rust-cache-note": rust_cache_note,
    "rust-cache-prune": rust_cache_prune,
    "rust-cache-save-report": rust_cache_save_report,
    "rust-lint": rust_lint,
    "security-regression": security_regression,
    "watchdog-regression": watchdog_regression,
    "runtime-contracts": runtime_contracts,
    "rust-test": rust_test,
    "rust-build": rust_build,
    "rust-headless": rust_headless,
    "sync-markdown": sync_markdown,
    "native-service-contracts": native_service_contracts,
    "repository-validation-tools": repository_validation_tools,
    "native-service-runtime-e2e": native_service_runtime_e2e,
    "release-contracts": release_contracts,
    "python-quality": python_quality,
    "python-quality-setup": python_quality_setup,
    "python-compile": python_compile,
    "python-lint": python_lint,
    "python-tests": python_tests,
    "install-kani": install_kani,
    "npm-hash": npm_hash,
    "npm-validate": npm_validate,
    "npm-prune": npm_prune,
    "npm-save-report": npm_save_report,
    "npm-audit": npm_audit,
    "job-report": job_report,
    "variables-report": variables_report,
    "miri-setup": miri_setup,
    "miri-test": miri_test,
    "verify-runner": verify_runner,
    "install-yaml-parser": install_yaml_parser,
    "set-version": set_version,
    "restore-canonical": restore_canonical,
    "start-clock": start_clock,
    "verify-variables": verify_variables,
    "detect": detect,
    "configure-rust": configure_rust,
    "install-rust": install_rust,
    "validate-cargo-lockfiles": validate_cargo_lockfiles,
}
if __name__ == "__main__":
    if len(sys.argv) != 2 or sys.argv[1] not in CMDS:
        raise SystemExit("usage: ci-workflow.py " + "|".join(CMDS))
    CMDS[sys.argv[1]]()
