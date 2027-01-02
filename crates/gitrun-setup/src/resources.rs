#[cfg(verus)]
use vstd::prelude::{verus_spec, verus_verify};

#[cfg(not(any(kani, verus)))]
use super::SetupError;

#[cfg(verus)]
#[allow(unused_imports)]
use vstd::prelude::*;
#[cfg(verus)]
verus! {
    /// Character-level model of searching one string inside another.
    pub open spec fn contains_char_subsequence(
        haystack: Seq<char>,
        needle: Seq<char>,
    ) -> bool {
        exists |start: int|
            0 <= start
                && start + needle.len() <= haystack.len()
                && #[trigger] haystack.subrange(start, start + needle.len()) =~= needle
    }
}

/// Rust's `str::contains` is not currently modeled by vstd. Keep the standard
/// library operation behind one narrow trusted boundary with its exact character
/// substring contract. Kani and setup tests exercise the concrete body.
#[cfg(not(verus))]
#[doc(hidden)]
pub fn contains_literal(haystack: &str, needle: &str) -> bool {
    haystack.contains(needle)
}

#[cfg(verus)]
#[verifier::external_body]
#[verifier::allow_in_spec]
#[verus_spec(
    returns contains_char_subsequence(haystack@, needle@)
)]
#[doc(hidden)]
pub fn contains_literal(haystack: &str, needle: &str) -> bool {
    // The concrete implementation is compiled only in non-Verus builds.
    // Verus reasons from the exact character-subsequence contract above.
    true
}

/// Build from the Dockerfile shipped in this signed GitRun release. The updater
/// must not silently keep using an older independently pinned Premade file.
#[cfg(not(any(kani, verus)))]
pub(crate) fn runner_dockerfile_for_bootstrap() -> Result<String, SetupError> {
    runner_dockerfile_from_source(include_str!("../../../docker/runner/Dockerfile"))
}

#[cfg_attr(verus, verus_verify(dual_spec, open))]
#[cfg_attr(
    verus,
    verus_spec(
        returns contains_char_subsequence(
            source@,
            "COPY Cargo.toml Cargo.lock ./"@
        ) && contains_char_subsequence(
            source@,
            "COPY crates ./crates"@
        )
    )
)]
pub fn dockerfile_has_full_workspace_copy(source: &str) -> bool {
    contains_literal(source, "COPY Cargo.toml Cargo.lock ./")
        && contains_literal(source, "COPY crates ./crates")
}

#[cfg_attr(verus, verus_verify(dual_spec, open))]
#[cfg_attr(
    verus,
    verus_spec(returns contains_char_subsequence(
        source@,
        "/bin/bash.gitrun-real"@
    ))
)]
pub fn dockerfile_uses_safe_bash_entrypoint(source: &str) -> bool {
    contains_literal(source, "/bin/bash.gitrun-real")
}

#[cfg_attr(verus, verus_verify(dual_spec, open))]
#[cfg_attr(
    verus,
    verus_spec(
        returns !contains_char_subsequence(
            source@,
            "COPY crates ./crates"@
        )
    )
)]
pub fn dockerfile_build_context_is_minimal(source: &str) -> bool {
    !contains_literal(source, "COPY crates ./crates")
}

#[cfg(not(any(kani, verus)))]
fn runner_dockerfile_from_source(source: &str) -> Result<String, SetupError> {
    const FULL_WORKSPACE_COPY: &str = "COPY Cargo.toml Cargo.lock ./\nCOPY crates ./crates";
    const MINIMAL_WORKSPACE_COPY: &str = concat!(
        "COPY Cargo.toml Cargo.lock ./\n",
        "COPY crates/gitrun-core ./crates/gitrun-core\n",
        "COPY crates/gitrun-exe ./crates/gitrun-exe\n",
        "COPY crates/gitrun-gsr ./crates/gitrun-gsr\n",
        "COPY crates/gitrun-platform ./crates/gitrun-platform"
    );

    if !dockerfile_has_full_workspace_copy(source) {
        return Err(SetupError::Command(
            "Premade runner Dockerfile is missing the expected workspace marker".into(),
        ));
    }
    const LEGACY_ENTRYPOINT: &str = "ENTRYPOINT [\"/entrypoint.sh\"]";
    const SAFE_ENTRYPOINT: &str = "ENTRYPOINT [\"/bin/bash.gitrun-real\", \"/entrypoint.sh\"]";

    let adapted = source
        .replace(FULL_WORKSPACE_COPY, MINIMAL_WORKSPACE_COPY)
        .replace(LEGACY_ENTRYPOINT, SAFE_ENTRYPOINT);

    if !dockerfile_uses_safe_bash_entrypoint(&adapted) || adapted.contains(LEGACY_ENTRYPOINT) {
        return Err(SetupError::Command(
            "Premade runner Dockerfile must launch the bootstrap through the original Bash binary"
                .into(),
        ));
    }

    if !dockerfile_build_context_is_minimal(&adapted) {
        return Err(SetupError::Command(
            "Premade runner Dockerfile could not be reduced to the setup build context".into(),
        ));
    }
    Ok(adapted)
}

/// Resolve an official, compiled-in runner profile. Arbitrary remote Dockerfiles
/// are never executed by the privileged bootstrap path.
#[cfg(not(any(kani, verus)))]
pub(crate) fn runner_dockerfile_for_profile(profile: &str) -> Result<String, SetupError> {
    match profile {
        "minimum" => Ok(include_str!(
            "../../../Core/Dockers/runners/linux-x86_64/minimum/Dockerfile"
        )
        .to_owned()),
        "workbench" => runner_dockerfile_for_bootstrap(),
        _ => Err(SetupError::Command(format!(
            "unsupported runner profile: {profile}"
        ))),
    }
}

#[cfg(not(any(kani, verus)))]
pub(crate) const RUNNER_ENTRYPOINT: &str = include_str!("../../../docker/runner/entrypoint.sh");

#[cfg(not(any(kani, verus)))]
pub(crate) const SYSTEMD_SERVICE: &str = include_str!("../../../systemd/gitrun.service");
#[cfg(not(any(kani, verus)))]
pub(crate) const SYSTEMD_GSR_SERVICE: &str = include_str!("../../../systemd/gitrun-gsr.service");
#[cfg(not(any(kani, verus)))]
pub(crate) const SYSTEMD_CONTROL_MANAGER_SERVICE: &str =
    include_str!("../../../systemd/gitrun-control.service");

#[cfg(not(any(kani, verus)))]
pub(crate) const GITRUN_SERVICE: &str = include_str!("../../../packaging/gitrun-service");
#[cfg(not(any(kani, verus)))]
pub(crate) const OPENRC_GITRUN: &str = include_str!("../../../packaging/openrc/gitrun");
#[cfg(not(any(kani, verus)))]
pub(crate) const OPENRC_GITRUN_GSR: &str = include_str!("../../../packaging/openrc/gitrun-gsr");
#[cfg(not(any(kani, verus)))]
pub(crate) const OPENRC_GITRUN_CONTROL: &str =
    include_str!("../../../packaging/openrc/gitrun-control");
#[cfg(not(any(kani, verus)))]
pub(crate) const RUNIT_GITRUN_CONTROL_RUN: &str =
    include_str!("../../../packaging/runit/gitrun-control/run");
#[cfg(not(any(kani, verus)))]
pub(crate) const RUNIT_GITRUN_CONTROL_LOG_RUN: &str =
    include_str!("../../../packaging/runit/gitrun-control/log/run");
#[cfg(not(any(kani, verus)))]
pub(crate) const RUNIT_GITRUN_RUN: &str = include_str!("../../../packaging/runit/gitrun/run");
#[cfg(not(any(kani, verus)))]
pub(crate) const RUNIT_GITRUN_LOG_RUN: &str =
    include_str!("../../../packaging/runit/gitrun/log/run");
#[cfg(not(any(kani, verus)))]
pub(crate) const RUNIT_GITRUN_GSR_RUN: &str =
    include_str!("../../../packaging/runit/gitrun-gsr/run");
#[cfg(not(any(kani, verus)))]
pub(crate) const RUNIT_GITRUN_GSR_LOG_RUN: &str =
    include_str!("../../../packaging/runit/gitrun-gsr/log/run");

#[cfg(not(any(kani, verus)))]
pub(crate) const SYSTEMD_SERVICE_DIRECT: &str = r#"[Unit]
Description=GitRun Rust scheduler
Requires=docker.service
After=docker.service
Wants=network-online.target
After=network-online.target

[Service]
Type=simple
ExecStart=/usr/local/bin/gitrun scheduler
Restart=on-failure
RestartSec=5
TimeoutStopSec=60
KillMode=control-group
# Keep the embedded fallback aligned with systemd/gitrun.service.
# The scheduler still runs as root for Docker/mount orchestration.
NoNewPrivileges=yes
ProtectSystem=full
PrivateTmp=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
RestrictSUIDSGID=yes
LockPersonality=yes
SystemCallArchitectures=native
UMask=0077
EnvironmentFile=/etc/gitrun/gitrun.env
Environment=HOME=/root

[Install]
WantedBy=multi-user.target
"#;

/// The bootstrap needs a small self-contained Cargo workspace for building the
/// GSR agent after the GitRun package has been installed. This intentionally
/// contains only the crates required by gitrun-gsr-agent; it is not the
/// application's main workspace manifest.
#[cfg(not(any(kani, verus)))]
pub(crate) const RUNNER_BUILD_CARGO_MANIFEST: &str = r#"[workspace]
resolver = "2"
members = ["crates/gitrun-core", "crates/gitrun-exe", "crates/gitrun-gsr", "crates/gitrun-platform"]

"#;

#[cfg(not(any(kani, verus)))]
pub(crate) const RUNNER_BUILD_FILES: &[(&str, &str, u32)] = &[
    (
        "crates/gitrun-platform/Cargo.toml",
        include_str!("../../../crates/gitrun-platform/Cargo.toml"),
        0o644,
    ),
    (
        "crates/gitrun-platform/src/lib.rs",
        include_str!("../../../crates/gitrun-platform/src/lib.rs"),
        0o644,
    ),
    ("Cargo.toml", RUNNER_BUILD_CARGO_MANIFEST, 0o644),
    ("Cargo.lock", include_str!("runner-bootstrap.lock"), 0o644),
    (
        "crates/gitrun-core/Cargo.toml",
        include_str!("../../../crates/gitrun-core/Cargo.toml"),
        0o644,
    ),
    (
        "crates/gitrun-core/src/lib.rs",
        include_str!("../../../crates/gitrun-core/src/lib.rs"),
        0o644,
    ),
    (
        "crates/gitrun-core/src/api_policy.rs",
        include_str!("../../../crates/gitrun-core/src/api_policy.rs"),
        0o644,
    ),
    (
        "crates/gitrun-core/src/compatibility.rs",
        include_str!("../../../crates/gitrun-core/src/compatibility.rs"),
        0o644,
    ),
    (
        "crates/gitrun-core/src/app_auth.rs",
        include_str!("../../../crates/gitrun-core/src/app_auth.rs"),
        0o644,
    ),
    (
        "crates/gitrun-core/src/command_policy.rs",
        include_str!("../../../crates/gitrun-core/src/command_policy.rs"),
        0o644,
    ),
    (
        "crates/gitrun-core/src/config.rs",
        include_str!("../../../crates/gitrun-core/src/config.rs"),
        0o644,
    ),
    (
        "crates/gitrun-core/src/github_auth.rs",
        include_str!("../../../crates/gitrun-core/src/github_auth.rs"),
        0o644,
    ),
    (
        "crates/gitrun-core/src/hypervisor_decision.rs",
        include_str!("../../../crates/gitrun-core/src/hypervisor_decision.rs"),
        0o644,
    ),
    (
        "crates/gitrun-core/src/runner.rs",
        include_str!("../../../crates/gitrun-core/src/runner.rs"),
        0o644,
    ),
    (
        "crates/gitrun-core/src/settings.rs",
        include_str!("../../../crates/gitrun-core/src/settings.rs"),
        0o644,
    ),
    (
        "crates/gitrun-core/src/state.rs",
        include_str!("../../../crates/gitrun-core/src/state.rs"),
        0o644,
    ),
    (
        "crates/gitrun-core/src/workflow_validation.rs",
        include_str!("../../../crates/gitrun-core/src/workflow_validation.rs"),
        0o644,
    ),
    (
        "crates/gitrun-exe/Cargo.toml",
        include_str!("../../../crates/gitrun-exe/Cargo.toml"),
        0o644,
    ),
    (
        "crates/gitrun-exe/src/lib.rs",
        include_str!("../../../crates/gitrun-exe/src/lib.rs"),
        0o644,
    ),
    (
        "crates/gitrun-exe/src/ipc.rs",
        include_str!("../../../crates/gitrun-exe/src/ipc.rs"),
        0o644,
    ),
    (
        "crates/gitrun-exe/src/protocol.rs",
        include_str!("../../../crates/gitrun-exe/src/protocol.rs"),
        0o644,
    ),
    (
        "crates/gitrun-gsr/Cargo.toml",
        include_str!("../../../crates/gitrun-gsr/Cargo.toml"),
        0o644,
    ),
    (
        "crates/gitrun-gsr/src/lib.rs",
        include_str!("../../../crates/gitrun-gsr/src/lib.rs"),
        0o644,
    ),
    (
        "crates/gitrun-gsr/src/agent.rs",
        include_str!("../../../crates/gitrun-gsr/src/agent.rs"),
        0o644,
    ),
    (
        "crates/gitrun-gsr/src/api_gate.rs",
        include_str!("../../../crates/gitrun-gsr/src/api_gate.rs"),
        0o644,
    ),
    (
        "crates/gitrun-gsr/src/automation_gate.rs",
        include_str!("../../../crates/gitrun-gsr/src/automation_gate.rs"),
        0o644,
    ),
    (
        "crates/gitrun-gsr/src/events.rs",
        include_str!("../../../crates/gitrun-gsr/src/events.rs"),
        0o644,
    ),
    (
        "crates/gitrun-gsr/src/main.rs",
        include_str!("../../../crates/gitrun-gsr/src/main.rs"),
        0o644,
    ),
    (
        "crates/gitrun-gsr/src/watchdog.rs",
        include_str!("../../../crates/gitrun-gsr/src/watchdog.rs"),
        0o644,
    ),
    (
        "crates/gitrun-gsr/src/exec_supervisor.rs",
        include_str!("../../../crates/gitrun-gsr/src/exec_supervisor.rs"),
        0o644,
    ),
    (
        "crates/gitrun-gsr/src/bin/gitrun-gsr-agent.rs",
        include_str!("../../../crates/gitrun-gsr/src/bin/gitrun-gsr-agent.rs"),
        0o644,
    ),
    (
        "crates/gitrun-gsr/src/bin/gitrun-api.rs",
        include_str!("../../../crates/gitrun-gsr/src/bin/gitrun-api.rs"),
        0o644,
    ),
];

#[cfg(all(test, not(any(kani, verus))))]
mod tests {
    use super::*;

    fn assert_public_modules_are_packaged(paths: &[&str], crate_name: &str, lib_source: &str) {
        for declaration in lib_source.lines().map(str::trim) {
            let Some(module) = declaration
                .strip_prefix("pub mod ")
                .and_then(|value| value.strip_suffix(';'))
            else {
                continue;
            };
            let expected = format!("crates/{crate_name}/src/{module}.rs");
            assert!(
                paths.contains(&expected.as_str()),
                "runner build resources are missing {expected}, declared by {crate_name}/src/lib.rs"
            );
        }
    }

    #[test]
    fn runner_build_resources_include_all_public_workspace_modules() {
        let paths: Vec<_> = RUNNER_BUILD_FILES
            .iter()
            .map(|(path, _, _)| *path)
            .collect();

        assert_public_modules_are_packaged(
            &paths,
            "gitrun-core",
            include_str!("../../../crates/gitrun-core/src/lib.rs"),
        );
        assert_public_modules_are_packaged(
            &paths,
            "gitrun-exe",
            include_str!("../../../crates/gitrun-exe/src/lib.rs"),
        );
        assert_public_modules_are_packaged(
            &paths,
            "gitrun-gsr",
            include_str!("../../../crates/gitrun-gsr/src/lib.rs"),
        );
    }

    fn assert_toolchain_roots_are_protected(dockerfile: &str, image: &str) {
        assert!(
            dockerfile.contains("chown -R root:root /opt/rustup /opt/cargo"),
            "{image} must keep both Rust toolchain roots owned by root"
        );
        assert!(
            dockerfile.contains("chmod -R go-w /opt/rustup /opt/cargo"),
            "{image} must remove group/other write permission from toolchain trees"
        );
        assert!(
            dockerfile.contains("! -user root"),
            "{image} must audit ownership throughout both toolchain trees"
        );
        assert!(
            dockerfile.contains("! -type l -a -perm /022"),
            "{image} must audit write bits on non-symlink toolchain entries"
        );
        assert!(
            !dockerfile.contains(
                "chown -R runner:runner /home/runner /var/lib/gitrun/shared /opt/rustup /opt/cargo"
            ),
            "{image} must never transfer toolchain ownership to runner"
        );
    }

    #[test]
    fn every_catalogued_runner_image_protects_executable_toolchain_roots() {
        let catalogued_workbench =
            include_str!("../../../Core/Dockers/runners/linux-x86_64/workbench/Dockerfile");
        let bootstrap_workbench = include_str!("../../../docker/runner/Dockerfile");
        let minimum = include_str!("../../../Core/Dockers/runners/linux-x86_64/minimum/Dockerfile");

        assert_toolchain_roots_are_protected(catalogued_workbench, "catalogued Workbench");
        assert_toolchain_roots_are_protected(bootstrap_workbench, "bootstrap Workbench");

        // Minimum deliberately ships no Rust toolchain and therefore must not
        // advertise toolchain directories as executable roots.
        assert!(!minimum.contains("RUSTUP_HOME=/opt/rustup"));
        assert!(!minimum.contains("CARGO_HOME=/opt/cargo"));
        assert!(!minimum.contains("PATH=/opt/cargo/bin"));
    }

    #[test]
    fn runner_entrypoint_uses_trusted_path_before_privileged_stat() {
        let entrypoint = RUNNER_ENTRYPOINT;
        let trusted_path = entrypoint
            .find("PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin")
            .expect("trusted bootstrap PATH must be set");
        let first_stat = entrypoint
            .find("stat -c")
            .expect("control validation must inspect metadata");
        let runner_path = entrypoint
            .find(
                "PATH=/opt/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            )
            .expect("toolchain PATH must be restored for the runner workload");
        let supervisor = entrypoint
            .find("exec /usr/local/bin/gitrun-gsr-agent --supervise-runner")
            .expect("GSR supervisor must remain the final process");
        assert!(trusted_path < first_stat);
        assert!(first_stat < runner_path);
        assert!(runner_path < supervisor);
    }

    #[test]
    fn shipped_workbench_dockerfile_keeps_symlink_modes_out_of_permission_audit() {
        let dockerfile = runner_dockerfile_for_profile("workbench").unwrap();
        assert!(
            dockerfile.contains("! -type l -a -perm /022"),
            "runner Dockerfile must not reject symlink permission bits"
        );
        assert!(
            !dockerfile.contains("! -user root -o -perm /022"),
            "legacy predicate incorrectly checks symlink mode bits"
        );
    }

    #[test]
    fn bootstrap_dockerfile_uses_minimal_gsr_build_context_and_original_bash() {
        // Model the pinned older Premade Dockerfile, whose entrypoint invokes
        // /entrypoint.sh through /usr/bin/env bash. The adapter must make that
        // bootstrap use the retained, unwrapped Bash binary before GSR starts.
        let source = include_str!("../../../docker/runner/Dockerfile").replace(
            r#"ENTRYPOINT ["/bin/bash.gitrun-real", "/entrypoint.sh"]"#,
            r#"ENTRYPOINT ["/entrypoint.sh"]"#,
        );
        let dockerfile = runner_dockerfile_from_source(&source).unwrap();
        assert!(dockerfile.contains("COPY crates/gitrun-core ./crates/gitrun-core"));
        assert!(dockerfile.contains("COPY crates/gitrun-exe ./crates/gitrun-exe"));
        assert!(dockerfile.contains("COPY crates/gitrun-gsr ./crates/gitrun-gsr"));
        assert!(dockerfile.contains("COPY crates/gitrun-platform ./crates/gitrun-platform"));
        assert!(!dockerfile.contains("COPY crates ./crates"));
        assert!(dockerfile.contains("cargo build --locked --release -p gitrun-gsr"));
        assert!(dockerfile.contains(r#"ENTRYPOINT ["/bin/bash.gitrun-real", "/entrypoint.sh"]"#));
        assert!(!dockerfile.contains(r#"ENTRYPOINT ["/entrypoint.sh"]"#));
    }

    #[test]
    fn built_in_runner_profiles_keep_gsr_mandatory() {
        let minimum = runner_dockerfile_for_profile("minimum").unwrap();
        let workbench = runner_dockerfile_for_profile("workbench").unwrap();
        for dockerfile in [&minimum, &workbench] {
            assert!(dockerfile.contains("gitrun-gsr-agent"));
            assert!(dockerfile.contains("GITRUN_GSR_COMMAND_POLICY_ENABLED=true"));
            assert!(dockerfile.contains("cp /usr/local/bin/gitrun-gsr-agent /bin/sh"));
            assert!(
                dockerfile.contains(r#"ENTRYPOINT ["/bin/bash.gitrun-real", "/entrypoint.sh"]"#)
            );
            assert!(!dockerfile.contains(r#"ENTRYPOINT ["/entrypoint.sh"]"#));
        }
    }

    #[test]
    fn bootstrap_lock_matches_the_minimal_workspace() {
        assert!(RUNNER_BUILD_CARGO_MANIFEST.contains("gitrun-core"));
        assert!(RUNNER_BUILD_CARGO_MANIFEST.contains("gitrun-exe"));
        assert!(RUNNER_BUILD_CARGO_MANIFEST.contains("gitrun-gsr"));
        assert!(RUNNER_BUILD_CARGO_MANIFEST.contains("gitrun-platform"));
        assert!(!RUNNER_BUILD_CARGO_MANIFEST.contains("[patch.crates-io]"));
        assert!(include_str!("runner-bootstrap.lock").contains("name = \"gitrun-core\""));
        assert!(include_str!("runner-bootstrap.lock").contains("name = \"gitrun-gsr\""));
        assert!(include_str!("runner-bootstrap.lock").contains("name = \"gitrun-platform\""));
        assert!(
            !include_str!("runner-bootstrap.lock").contains("name = \"gitrun-dashboard-tauri\"")
        );
    }

    #[test]
    fn installed_services_share_the_single_gitrun_binary_and_start_separate_watchdog() {
        assert!(SYSTEMD_SERVICE.contains("ExecStart=/usr/local/bin/gitrun scheduler"));
        assert!(SYSTEMD_GSR_SERVICE.contains("ExecStart=/usr/local/bin/gitrun gsr-watchdog"));
        assert!(SYSTEMD_GSR_SERVICE.contains("After=gitrun.service"));
        assert!(SYSTEMD_CONTROL_MANAGER_SERVICE
            .contains("ExecStart=/usr/local/bin/gitrun control-manager"));
        assert!(SYSTEMD_CONTROL_MANAGER_SERVICE.contains("WantedBy=multi-user.target"));
        assert!(SYSTEMD_CONTROL_MANAGER_SERVICE.contains("Restart=on-failure"));
        assert!(SYSTEMD_CONTROL_MANAGER_SERVICE.contains("Group=gitrun-control"));
        assert!(SYSTEMD_CONTROL_MANAGER_SERVICE.contains(
            "ReadWritePaths=/etc/gitrun /var/lib/gitrun /var/log/gitrun /var/cache/gitrun /opt/gitrun /usr/share/gitrun /run/gitrun-control"
        ));
        assert!(SYSTEMD_CONTROL_MANAGER_SERVICE
            .contains("Environment=GITRUN_CONFIG_FILE=/etc/gitrun/gitrun.env"));
    }

    #[test]
    fn bootstrap_resources_include_every_required_source() {
        let paths: Vec<_> = RUNNER_BUILD_FILES
            .iter()
            .map(|(path, _, _)| *path)
            .collect();
        assert!(paths.contains(&"Cargo.toml"));
        assert!(paths.contains(&"Cargo.lock"));
        assert!(paths.contains(&"crates/gitrun-core/src/lib.rs"));
        assert!(paths.contains(&"crates/gitrun-core/src/api_policy.rs"));
        assert!(paths.contains(&"crates/gitrun-core/src/compatibility.rs"));
        assert!(paths.contains(&"crates/gitrun-core/src/settings.rs"));
        assert!(paths.contains(&"crates/gitrun-exe/src/lib.rs"));
        assert!(paths.contains(&"crates/gitrun-exe/src/ipc.rs"));
        assert!(paths.contains(&"crates/gitrun-exe/src/protocol.rs"));
        assert!(paths.contains(&"crates/gitrun-platform/src/lib.rs"));
        assert!(paths.contains(&"crates/gitrun-platform/Cargo.toml"));
        assert!(paths.contains(&"crates/gitrun-gsr/src/api_gate.rs"));
        assert!(paths.contains(&"crates/gitrun-gsr/src/bin/gitrun-gsr-agent.rs"));
        assert!(paths.contains(&"crates/gitrun-gsr/src/bin/gitrun-api.rs"));
        assert!(paths.contains(&"crates/gitrun-gsr/src/exec_supervisor.rs"));
        assert_eq!(
            RUNNER_ENTRYPOINT,
            include_str!("../../../docker/runner/entrypoint.sh")
        );
        assert!(RUNNER_ENTRYPOINT.contains("sudo -P -u runner"));
        assert!(RUNNER_ENTRYPOINT.contains("CONTROL_DIR=/var/lib/gitrun/control"));
        assert!(RUNNER_ENTRYPOINT.contains(r#"DOCK_ONLY_MARKER="$CONTROL_DIR/dock-only""#));
        assert!(RUNNER_ENTRYPOINT
            .contains(r#"echo "gitrun-runner: starting in GitDockRun dock-only mode""#));
        assert!(RUNNER_ENTRYPOINT.contains("gitrun-ci"));
        assert!(RUNNER_ENTRYPOINT.contains("RUNNER_NO_DEFAULT_LABELS"));
        assert!(RUNNER_ENTRYPOINT.contains("--no-default-labels"));
        assert!(RUNNER_ENTRYPOINT.contains("gitrun-job-wk-"));
        assert!(RUNNER_ENTRYPOINT
            .contains("exclusive runner requires one canonical GitRun workload-family label"));
        assert_eq!(
            SYSTEMD_SERVICE,
            include_str!("../../../systemd/gitrun.service")
        );
        assert!(SYSTEMD_SERVICE.contains("ExecStart=/usr/local/bin/gitrun scheduler"));
        assert!(!SYSTEMD_SERVICE.contains("docker compose"));
        for directive in [
            "NoNewPrivileges=yes",
            "ProtectSystem=full",
            "PrivateTmp=yes",
            "ProtectKernelTunables=yes",
            "ProtectKernelModules=yes",
            "RestrictSUIDSGID=yes",
            "LockPersonality=yes",
            "SystemCallArchitectures=native",
            "UMask=0077",
        ] {
            assert!(SYSTEMD_SERVICE.contains(directive), "missing {directive}");
            assert!(
                SYSTEMD_SERVICE_DIRECT.contains(directive),
                "fallback missing {directive}"
            );
        }
    }
}

#[cfg(kani)]
mod kani_verification {
    use super::{
        dockerfile_build_context_is_minimal, dockerfile_has_full_workspace_copy,
        dockerfile_uses_safe_bash_entrypoint,
    };

    #[kani::proof]
    fn bootstrap_dockerfile_requires_minimal_build_context_and_safe_entrypoint() {
        let source =
            "COPY Cargo.toml Cargo.lock ./\nCOPY crates ./crates\nENTRYPOINT [\"/entrypoint.sh\"]";
        let adapted = "COPY Cargo.toml Cargo.lock ./\nCOPY crates/gitrun-core ./crates/gitrun-core\nCOPY crates/gitrun-exe ./crates/gitrun-exe\nCOPY crates/gitrun-gsr ./crates/gitrun-gsr\nCOPY crates/gitrun-platform ./crates/gitrun-platform\nENTRYPOINT [\"/bin/bash.gitrun-real\", \"/entrypoint.sh\"]";
        assert!(dockerfile_has_full_workspace_copy(source));
        assert!(dockerfile_uses_safe_bash_entrypoint(adapted));
        assert!(dockerfile_build_context_is_minimal(adapted));
        assert!(!dockerfile_has_full_workspace_copy(adapted));
        assert!(!dockerfile_uses_safe_bash_entrypoint(source));
        assert!(!dockerfile_build_context_is_minimal(source));
    }
}

#[cfg(verus)]
mod verus_verification {
    use super::{
        contains_char_subsequence, dockerfile_build_context_is_minimal,
        dockerfile_has_full_workspace_copy, dockerfile_uses_safe_bash_entrypoint,
    };
    use vstd::prelude::*;

    verus! {
        proof fn lemma_contains_char_subsequence_at(
            haystack: Seq<char>,
            needle: Seq<char>,
            start: int,
        )
            requires
                0 <= start,
                start + needle.len() <= haystack.len(),
                haystack.subrange(start, start + needle.len()) =~= needle,
            ensures contains_char_subsequence(haystack, needle),
        {
            reveal(contains_char_subsequence);
            assert(exists |candidate: int|
                0 <= candidate
                    && candidate + needle.len() <= haystack.len()
                    && #[trigger] haystack.subrange(
                        candidate,
                        candidate + needle.len(),
                    ) =~= needle
            ) by {
                assert(start + needle.len() <= haystack.len());
                assert(haystack.subrange(start, start + needle.len()) =~= needle);
            }
        }

        proof fn bootstrap_dockerfile_requires_minimal_build_context_and_safe_entrypoint() {
            let source = "COPY Cargo.toml Cargo.lock ./ COPY crates ./crates";
            let adapted = "COPY crates/gitrun-core ./crates/gitrun-core /bin/bash.gitrun-real";
            let cargo_copy = "COPY Cargo.toml Cargo.lock ./";
            let crates_copy = "COPY crates ./crates";
            let safe_bash = "/bin/bash.gitrun-real";

            // Verus treats string-literal contents as opaque until each
            // concrete literal is revealed. Supply explicit witnesses for
            // the existential substring contracts rather than asking SMT to
            // discover offsets in the literals.
            reveal_strlit("COPY Cargo.toml Cargo.lock ./ COPY crates ./crates");
            reveal_strlit("COPY Cargo.toml Cargo.lock ./");
            reveal_strlit("COPY crates ./crates");
            reveal_strlit("COPY crates/gitrun-core ./crates/gitrun-core /bin/bash.gitrun-real");
            reveal_strlit("/bin/bash.gitrun-real");

            lemma_contains_char_subsequence_at(source@, cargo_copy@, 0);
            lemma_contains_char_subsequence_at(source@, crates_copy@, 30);
            assert(dockerfile_has_full_workspace_copy(source));

            lemma_contains_char_subsequence_at(adapted@, safe_bash@, 45);
            assert(dockerfile_uses_safe_bash_entrypoint(adapted));

            // Prove the adapted Dockerfile does not contain the broad COPY
            // marker. Every candidate either starts after index zero, where
            // its first character is not 'C', or starts at zero and differs
            // at index 11 ('/' rather than ' ').
            assert forall |index: int|
                0 <= index < adapted@.len() && index != 0
                implies #[trigger] adapted@[index] != 'C' by {
                reveal_strlit("COPY crates/gitrun-core ./crates/gitrun-core /bin/bash.gitrun-real");
            }
            assert forall |start: int|
                0 <= start
                    && start + (crates_copy@.len() as int) <= adapted@.len() as int
                    implies #[trigger] adapted@.subrange(
                        start,
                        start + (crates_copy@.len() as int),
                    ) != crates_copy@ by {
                reveal_strlit("COPY crates ./crates");
                reveal_strlit("COPY crates/gitrun-core ./crates/gitrun-core /bin/bash.gitrun-real");
                if start == 0 {
                    assert(adapted@[11] == '/');
                    assert(crates_copy@[11] == ' ');
                    vstd::seq::lemma_seq_subrange_index(
                        adapted@,
                        start,
                        start + (crates_copy@.len() as int),
                        11,
                    );
                } else {
                    assert(adapted@[start] != 'C');
                    assert(crates_copy@[0] == 'C');
                    vstd::seq::lemma_seq_subrange_index(
                        adapted@,
                        start,
                        start + (crates_copy@.len() as int),
                        0,
                    );
                }
            }
            assert(dockerfile_build_context_is_minimal(adapted));

            // The source contains no lowercase 'b', while the required Bash
            // marker has 'b' at offset one. This proves that the marker cannot
            // occur at any offset in the source Dockerfile.
            assert forall |index: int|
                0 <= index < source@.len()
                implies #[trigger] source@[index] != 'b' by {
                reveal_strlit("COPY Cargo.toml Cargo.lock ./ COPY crates ./crates");
            }
            assert forall |start: int|
                0 <= start && start + (safe_bash@.len() as int) <= source@.len()
                implies #[trigger] source@.subrange(
                    start,
                    start + (safe_bash@.len() as int),
                ) != safe_bash@ by {
                reveal_strlit("/bin/bash.gitrun-real");
                assert(source@[start + 1] != 'b');
                assert(safe_bash@[1] == 'b');
                vstd::seq::lemma_seq_subrange_index(
                    source@,
                    start,
                    start + (safe_bash@.len() as int),
                    1,
                );
            }
            assert(!dockerfile_uses_safe_bash_entrypoint(source));

            // The source has the broad COPY marker, so its build context is
            // correctly classified as non-minimal.
            assert(!dockerfile_build_context_is_minimal(source));
        }
    }
}

#[cfg(kani)]
#[allow(dead_code)]
fn main() {}

#[cfg(verus)]
fn main() {}
