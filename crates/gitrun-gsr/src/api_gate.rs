//! GSR authorization gate for workflow-facing GitRun APIs.
//!
//! This module performs authorization only. It does not execute anything.
//! A request must pass the API contract, effective repository policy, the
//! resource policy, and (for Dock execute) the existing GSR command policy
//! before it can be converted into an AuthorizedOperation for gitrun-exe.

#[cfg(verus)]
use vstd::prelude::{verus_spec, verus_verify};

#[cfg(not(any(kani, verus)))]
use gitrun_core::{
    api_policy::{parse_boolean_argument, validate_arguments, GitRunApi, GitRunOperation},
    command_policy::{parse_simple_command, CommandPolicy, Decision},
    settings::EffectiveRepositorySettings,
    GitRunSettings,
};
#[cfg(not(any(kani, verus)))]
use gitrun_exe::{
    protocol::{ChannelKey, ReplayGuard, SignedRequest},
    AuthorizedOperation,
};
#[cfg(not(any(kani, verus)))]
use std::collections::BTreeMap;
#[cfg(not(any(kani, verus)))]
use std::sync::{Mutex, MutexGuard};
#[cfg(not(any(kani, verus)))]
use thiserror::Error;
#[allow(unused_imports)]
use vstd::prelude::*;

#[derive(Debug, Error, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub enum ApiGateError {
    #[error("API {api:?} is disabled")]
    ApiDisabled { api: GitRunApi },
    #[error("operation {operation:?} is not available for API {api:?}")]
    OperationDisabled {
        api: GitRunApi,
        operation: GitRunOperation,
    },
    #[error("invalid {api:?}/{operation:?} request: {detail}")]
    InvalidArguments {
        api: GitRunApi,
        operation: GitRunOperation,
        detail: String,
    },
    #[error("resource denied: no matching repository allow rule for {resource}")]
    ResourceDenied { resource: String },
    #[error("repository policy denied API operation: {reason}")]
    PolicyDenied { reason: String },
    #[error("command denied by GSR command policy: {reason}")]
    CommandDenied { reason: String },
    #[error("GSR-to-executor authentication failed: {0}")]
    ExecutionAuthentication(String),
}

/// Authenticated authority used for the private GSR -> GitExecuteRun handoff.
///
/// The key never leaves this process. If the executor is later moved to a
/// separate service, the same signed envelope can be verified there without
/// changing the public Git*Run contract.
#[cfg(not(any(kani, verus)))]
pub struct ExecutionAuthority {
    key: ChannelKey,
    replay: Mutex<ReplayGuard>,
}

#[cfg(not(any(kani, verus)))]
impl ExecutionAuthority {
    pub fn new() -> Result<Self, ApiGateError> {
        Ok(Self {
            key: ChannelKey::generate()
                .map_err(|error| ApiGateError::ExecutionAuthentication(error.to_string()))?,
            replay: Mutex::new(ReplayGuard::default()),
        })
    }

    pub fn handoff_to_executor(
        &self,
        operation: AuthorizedOperation,
    ) -> Result<AuthorizedOperation, ApiGateError> {
        let signed = SignedRequest::sign(operation, &self.key)
            .map_err(|error| ApiGateError::ExecutionAuthentication(error.to_string()))?;
        let mut replay = lock_replay(&self.replay)?;
        signed
            .verify(
                &self.key,
                gitrun_exe::protocol::DEFAULT_MAX_CLOCK_SKEW_SECS,
                &mut replay,
            )
            .map_err(|error| ApiGateError::ExecutionAuthentication(error.to_string()))?;
        Ok(signed.request)
    }
}

#[cfg(not(any(kani, verus)))]
fn lock_replay(mutex: &Mutex<ReplayGuard>) -> Result<MutexGuard<'_, ReplayGuard>, ApiGateError> {
    mutex
        .lock()
        .map_err(|_| ApiGateError::ExecutionAuthentication("GSR replay guard is poisoned".into()))
}

/// Identity already established by the GitRun/GSR transport layer.
///
/// The transport/authentication mechanism is intentionally not hidden inside
/// this authorization function: callers must provide a verified repository,
/// workflow, job and runner identity before asking GSR to authorize work.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(not(any(kani, verus)))]
pub struct VerifiedCaller {
    pub repository: String,
    pub workflow: String,
    pub run_id: Option<u64>,
    pub job: String,
    pub runner: String,
}

#[cfg(not(any(kani, verus)))]
impl VerifiedCaller {
    pub fn new(
        repository: impl Into<String>,
        workflow: impl Into<String>,
        job: impl Into<String>,
        runner: impl Into<String>,
    ) -> Self {
        Self {
            repository: repository.into(),
            workflow: workflow.into(),
            run_id: None,
            job: job.into(),
            runner: runner.into(),
        }
    }
}

#[cfg(not(any(kani, verus)))]
impl VerifiedCaller {
    pub fn with_run_id(mut self, run_id: Option<u64>) -> Self {
        self.run_id = run_id;
        self
    }
}
/// Authorize one explicit Git*Run request and convert it to the internal
/// execution-engine request only after every gate has passed.
#[cfg(not(any(kani, verus)))]
pub fn authorize(
    settings: &GitRunSettings,
    caller: &VerifiedCaller,
    api: GitRunApi,
    operation: GitRunOperation,
    resource: Option<&str>,
    arguments: BTreeMap<String, String>,
    command_policy: Option<&CommandPolicy>,
) -> Result<AuthorizedOperation, ApiGateError> {
    let effective = settings.effective_for_repository(&caller.repository);
    authorize_with_effective(
        &effective,
        caller,
        api,
        operation,
        resource,
        arguments,
        command_policy,
    )
}

#[cfg_attr(verus, verus_verify(dual_spec, closed))]
#[cfg_attr(
    verus,
    verus_spec(returns api_enabled && operation_supported && policy_enabled)
)]
pub(crate) fn api_operation_authorized(
    api_enabled: bool,
    operation_supported: bool,
    policy_enabled: bool,
) -> bool {
    api_enabled && operation_supported && policy_enabled
}

#[cfg(not(any(kani, verus)))]
pub fn authorize_with_effective(
    effective: &EffectiveRepositorySettings,
    caller: &VerifiedCaller,
    api: GitRunApi,
    operation: GitRunOperation,
    resource: Option<&str>,
    arguments: BTreeMap<String, String>,
    command_policy: Option<&CommandPolicy>,
) -> Result<AuthorizedOperation, ApiGateError> {
    let api_policy = effective.api_policy.get(api);
    if !api_policy.enabled {
        return Err(ApiGateError::ApiDisabled { api });
    }
    if !api_operation_authorized(
        api_policy.enabled,
        api.supports_operation(operation),
        api_policy.allows(operation),
    ) {
        return Err(ApiGateError::OperationDisabled { api, operation });
    }
    if let Err(detail) = validate_arguments(api, operation, &arguments) {
        return Err(ApiGateError::InvalidArguments {
            api,
            operation,
            detail,
        });
    }

    authorize_resource_scope(
        effective,
        caller,
        api,
        operation,
        resource,
        &arguments,
        command_policy,
    )?;

    Ok(AuthorizedOperation {
        request_id: request_id(caller, api, operation),
        api,
        operation,
        repository: caller.repository.clone(),
        workflow: caller.workflow.clone(),
        run_id: caller.run_id,
        job: caller.job.clone(),
        resource: resource.map(str::to_owned),
        arguments,
    })
}

#[cfg(not(any(kani, verus)))]
fn authorize_resource_scope(
    effective: &EffectiveRepositorySettings,
    caller: &VerifiedCaller,
    api: GitRunApi,
    operation: GitRunOperation,
    resource: Option<&str>,
    arguments: &BTreeMap<String, String>,
    command_policy: Option<&CommandPolicy>,
) -> Result<(), ApiGateError> {
    match api {
        GitRunApi::GitVaultRun => authorize_vault(effective, operation, arguments),
        GitRunApi::GitDockRun => authorize_dock(
            effective,
            caller,
            operation,
            resource,
            arguments,
            command_policy,
        ),
        GitRunApi::GitSaveRun => {
            if !effective.storage.enabled {
                return Err(ApiGateError::PolicyDenied {
                    reason: "shared storage is disabled".into(),
                });
            }
            match operation {
                GitRunOperation::File if effective.storage.allow_files => Ok(()),
                GitRunOperation::Logs if effective.storage.allow_logs => Ok(()),
                GitRunOperation::File | GitRunOperation::Logs => Err(ApiGateError::PolicyDenied {
                    reason: "requested shared-storage operation is disabled".into(),
                }),
                _ => Ok(()),
            }
        }
        GitRunApi::GitRegisterRun => {
            if !effective.register.enabled {
                return Err(ApiGateError::PolicyDenied {
                    reason: "resource registration is disabled".into(),
                });
            }
            let entry =
                required_argument(GitRunApi::GitRegisterRun, operation, arguments, "entry")?;
            if !effective.register.allows_entry(entry) {
                return Err(ApiGateError::ResourceDenied {
                    resource: entry.to_owned(),
                });
            }

            let permanent = arguments
                .get("permanent")
                .and_then(|value| parse_boolean_argument(value))
                .ok_or_else(|| ApiGateError::InvalidArguments {
                    api: GitRunApi::GitRegisterRun,
                    operation: GitRunOperation::Register,
                    detail: "permanent must be true or false".into(),
                })?;
            if permanent && effective.register.allow_permanent {
                return Ok(());
            }
            if !permanent && effective.register.allow_workflow {
                return Ok(());
            }
            Err(ApiGateError::PolicyDenied {
                reason: if permanent {
                    "permanent registration is disabled".into()
                } else {
                    "workflow registration is disabled".into()
                },
            })
        }
        _ => Ok(()),
    }
}

#[cfg(not(any(kani, verus)))]
fn authorize_vault(
    effective: &EffectiveRepositorySettings,
    operation: GitRunOperation,
    arguments: &BTreeMap<String, String>,
) -> Result<(), ApiGateError> {
    if matches!(
        operation,
        GitRunOperation::Read
            | GitRunOperation::Write
            | GitRunOperation::Exists
            | GitRunOperation::Delete
    ) {
        let name = required_argument(GitRunApi::GitVaultRun, operation, arguments, "name")?;
        if !effective.vault.allows_name(name) {
            return Err(ApiGateError::ResourceDenied {
                resource: name.to_owned(),
            });
        }
    }

    let allowed = match operation {
        GitRunOperation::Read => effective.vault.read,
        GitRunOperation::Write => effective.vault.write,
        GitRunOperation::Exists => effective.vault.exists,
        GitRunOperation::Delete => effective.vault.delete,
        GitRunOperation::List => effective.vault.list_metadata,
        _ => false,
    };

    if allowed {
        Ok(())
    } else {
        Err(ApiGateError::PolicyDenied {
            reason: "vault operation is disabled".into(),
        })
    }
}

#[cfg(not(any(kani, verus)))]
fn authorize_dock(
    effective: &EffectiveRepositorySettings,
    caller: &VerifiedCaller,
    operation: GitRunOperation,
    resource: Option<&str>,
    arguments: &BTreeMap<String, String>,
    command_policy: Option<&CommandPolicy>,
) -> Result<(), ApiGateError> {
    match operation {
        GitRunOperation::Connect | GitRunOperation::Disconnect => {
            let job_name = arguments
                .get("job")
                .map(String::as_str)
                .unwrap_or(&caller.job);
            if job_name != caller.job {
                return Err(ApiGateError::PolicyDenied {
                    reason: format!(
                        "GitDockRun {} may only target the caller's current workflow job",
                        operation.as_str()
                    ),
                });
            }
            if effective.docker.allows_job(job_name) {
                Ok(())
            } else {
                Err(ApiGateError::ResourceDenied {
                    resource: job_name.to_owned(),
                })
            }
        }
        GitRunOperation::Mount => {
            let container = resource
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| ApiGateError::InvalidArguments {
                    api: GitRunApi::GitDockRun,
                    operation,
                    detail: "missing docked resource".into(),
                })?;
            if !effective.docker.allows_container(container) {
                return Err(ApiGateError::ResourceDenied {
                    resource: container.to_owned(),
                });
            }
            let logic = effective.docker.logic_container(container).ok_or_else(|| {
                ApiGateError::ResourceDenied {
                    resource: container.to_owned(),
                }
            })?;
            if !logic.mountable {
                return Err(ApiGateError::PolicyDenied {
                    reason: format!("mounting is disabled for logic container {container}"),
                });
            }
            let source = required_argument(GitRunApi::GitDockRun, operation, arguments, "source")?;
            let read_only =
                required_argument(GitRunApi::GitDockRun, operation, arguments, "read_only")?
                    == "true";
            effective
                .docker
                .allowed_mounts
                .authorize_source(std::path::Path::new(source), read_only)
                .map_err(|reason| ApiGateError::PolicyDenied { reason })?;
            Ok(())
        }
        GitRunOperation::Unmount => {
            let container = resource
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| ApiGateError::InvalidArguments {
                    api: GitRunApi::GitDockRun,
                    operation,
                    detail: "missing docked resource".into(),
                })?;
            if effective.docker.allows_container(container) {
                // The execution backend validates mount ownership, resource
                // identity and the mount ID again. Keep cleanup possible even
                // after the administrator has disabled new mounts.
                Ok(())
            } else {
                Err(ApiGateError::ResourceDenied {
                    resource: container.to_owned(),
                })
            }
        }
        GitRunOperation::Read
        | GitRunOperation::Write
        | GitRunOperation::Execute
        | GitRunOperation::Melt => {
            let container = resource
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| ApiGateError::InvalidArguments {
                    api: GitRunApi::GitDockRun,
                    operation,
                    detail: "missing docked resource".into(),
                })?;

            if !effective.docker.allows_container(container) {
                return Err(ApiGateError::ResourceDenied {
                    resource: container.to_owned(),
                });
            }

            let logic = effective.docker.logic_container(container).ok_or_else(|| {
                ApiGateError::ResourceDenied {
                    resource: container.to_owned(),
                }
            })?;

            if !logic.allows_operation(operation) {
                return Err(ApiGateError::PolicyDenied {
                    reason: format!(
                        "operation {} is disabled for logic container {container}",
                        operation.as_str()
                    ),
                });
            }

            if operation == GitRunOperation::Melt {
                let target = arguments
                    .get("target")
                    .map(String::as_str)
                    .unwrap_or("runner");
                if !logic.allows_melt_target(target) {
                    return Err(ApiGateError::PolicyDenied {
                        reason: format!("melt target {target} is not allowed for {container}"),
                    });
                }
            }

            if operation == GitRunOperation::Execute {
                let command = required_argument(
                    GitRunApi::GitDockRun,
                    GitRunOperation::Execute,
                    arguments,
                    "command",
                )?;
                let argv = parse_simple_command(command).map_err(|detail| {
                    ApiGateError::PolicyDenied {
                        reason: detail.into(),
                    }
                })?;
                let policy = command_policy.ok_or(ApiGateError::PolicyDenied {
                    reason: "GSR command policy is required for docked execute".into(),
                })?;
                // Docker exec starts outside the long-lived runner's GSR
                // supervisor tree. A blacklist-only policy is therefore not
                // sufficient for this API: require the administrator to
                // explicitly enumerate permitted executables before allowing
                // direct Execute operations.
                if !policy.user_whitelist.enabled {
                    return Err(ApiGateError::PolicyDenied {
                        reason: "GitDockRun Execute requires an enabled command whitelist".into(),
                    });
                }
                if let Decision::Denied { reason } =\n                    policy.evaluate_invocation(&argv[0], &argv[1..])\n                {
                    return Err(ApiGateError::CommandDenied { reason });
                }
            }

            Ok(())
        }
        _ => Ok(()),
    }
}

#[cfg(not(any(kani, verus)))]
fn required_argument<'a>(
    api: GitRunApi,
    operation: GitRunOperation,
    arguments: &'a BTreeMap<String, String>,
    name: &'static str,
) -> Result<&'a str, ApiGateError> {
    arguments
        .get(name)
        .map(String::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApiGateError::InvalidArguments {
            api,
            operation,
            detail: format!("missing argument: {name}"),
        })
}

#[cfg(not(any(kani, verus)))]
fn request_id(caller: &VerifiedCaller, api: GitRunApi, operation: GitRunOperation) -> String {
    format!(
        "{}:{}:{}:{}:{}:{}",
        caller.repository,
        caller.workflow,
        caller.job,
        caller.runner,
        api.as_str(),
        operation.as_str()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitrun_core::{
        ApiPolicy, DockerPolicy, GitRunOperation, LogicContainerPolicy, MountPolicy, MountRule,
        RepositorySettings,
    };

    fn settings_for_dock() -> GitRunSettings {
        let mut settings = GitRunSettings::default();
        let mut docker = DockerPolicy {
            allowed_job_names: vec!["cache".into()],
            allowed_container_names: vec!["cache".into()],
            logic_containers: Default::default(),
            ..DockerPolicy::default()
        };
        docker.logic_containers.insert(
            "cache".into(),
            LogicContainerPolicy {
                connect: true,
                read: true,
                write: true,
                execute: true,
                melt: true,
                mountable: false,
                allowed_melt_targets: vec!["runner".into()],
            },
        );

        let mut matrix = gitrun_core::PolicyMatrix::default();
        matrix.set(
            GitRunApi::GitDockRun,
            ApiPolicy::enabled_with([
                GitRunOperation::Connect,
                GitRunOperation::Disconnect,
                GitRunOperation::Read,
                GitRunOperation::Write,
                GitRunOperation::Execute,
                GitRunOperation::Melt,
            ]),
        );
        settings.global = matrix;
        settings.repositories.insert(
            "owner/repo".into(),
            RepositorySettings {
                docker,
                ..RepositorySettings::default()
            },
        );
        settings
    }

    #[test]
    fn denied_api_never_reaches_executor_shape() {
        let settings = GitRunSettings::default();
        let caller = VerifiedCaller::new("owner/repo", "ci.yml", "build", "runner-1");
        let result = authorize(
            &settings,
            &caller,
            GitRunApi::GitDockRun,
            GitRunOperation::Connect,
            None,
            BTreeMap::from([("job".into(), "cache".into())]),
            None,
        );
        assert!(matches!(result, Err(ApiGateError::ApiDisabled { .. })));
    }

    #[test]
    fn repository_scope_can_only_reduce_global_access() {
        let settings = settings_for_dock();
        let mut caller = VerifiedCaller::new("owner/repo", "ci.yml", "build", "runner-1");
        caller.repository = "other/repo".into();
        let result = authorize(
            &settings,
            &caller,
            GitRunApi::GitDockRun,
            GitRunOperation::Connect,
            None,
            BTreeMap::from([("job".into(), "cache".into())]),
            None,
        );
        assert!(result.is_err());
    }

    #[test]
    fn dock_execute_still_requires_gsr_command_policy() {
        let settings = settings_for_dock();
        let caller = VerifiedCaller::new("owner/repo", "ci.yml", "build", "runner-1");
        let result = authorize(
            &settings,
            &caller,
            GitRunApi::GitDockRun,
            GitRunOperation::Execute,
            Some("cache"),
            BTreeMap::from([("command".into(), "cargo test".into())]),
            None,
        );
        assert!(matches!(result, Err(ApiGateError::PolicyDenied { .. })));
    }

    #[test]
    fn dock_execute_fails_closed_when_command_whitelist_is_disabled() {
        let settings = settings_for_dock();
        let caller = VerifiedCaller::new("owner/repo", "ci.yml", "build", "runner-1");
        let policy = CommandPolicy {
            baseline_blacklist: gitrun_core::PatternList::new(
                true,
                gitrun_core::baseline_patterns(),
            ),
            user_blacklist: Default::default(),
            user_whitelist: Default::default(),
        };
        let result = authorize(
            &settings,
            &caller,
            GitRunApi::GitDockRun,
            GitRunOperation::Execute,
            Some("cache"),
            BTreeMap::from([("command".into(), "cargo test".into())]),
            Some(&policy),
        );
        assert!(matches!(
            result,
            Err(ApiGateError::PolicyDenied { reason })
                if reason.contains("enabled command whitelist")
        ));
    }

    #[test]
    fn dock_execute_rejects_shell_operators_even_when_whitelist_matches() {
        let settings = settings_for_dock();
        let caller = VerifiedCaller::new("owner/repo", "ci.yml", "build", "runner-1");
        let policy = CommandPolicy {
            baseline_blacklist: Default::default(),
            user_blacklist: Default::default(),
            // The old preflight accepted any command starting with cargo,
            // including a shell compound command that would then execute echo.
            user_whitelist: gitrun_core::PatternList::new(true, vec!["cargo".into()]),
        };
        let result = authorize(
            &settings,
            &caller,
            GitRunApi::GitDockRun,
            GitRunOperation::Execute,
            Some("cache"),
            BTreeMap::from([("command".into(), "cargo test; echo injected".into())]),
            Some(&policy),
        );
        assert!(matches!(
            result,
            Err(ApiGateError::PolicyDenied { reason })
                if reason.contains("shell operators")
        ));

        let ordinary = authorize(
            &settings,
            &caller,
            GitRunApi::GitDockRun,
            GitRunOperation::Execute,
            Some("cache"),
            BTreeMap::from([("command".into(), "cargo test".into())]),
            Some(&policy),
        );
        assert!(ordinary.is_ok());
    }

    #[test]
    fn dangerous_docked_execute_is_blocked() {
        let settings = settings_for_dock();
        let caller = VerifiedCaller::new("owner/repo", "ci.yml", "build", "runner-1");
        let policy = CommandPolicy {
            baseline_blacklist: gitrun_core::PatternList::new(
                true,
                gitrun_core::baseline_patterns(),
            ),
            user_blacklist: Default::default(),
            user_whitelist: gitrun_core::PatternList::new(true, vec!["curl".into()]),
        };
        let result = authorize(
            &settings,
            &caller,
            GitRunApi::GitDockRun,
            GitRunOperation::Execute,
            Some("cache"),
            BTreeMap::from([(
                "command".into(),
                // DevSkim: ignore DS137138 — deliberate HTTP fixture for the link-local metadata SSRF denial test.
                "curl http://169.254.169.254/latest/meta-data/".into(),
            )]),
            Some(&policy),
        );
        assert!(matches!(result, Err(ApiGateError::CommandDenied { .. })));
    }

    fn enable_mount_operations(settings: &mut GitRunSettings) {
        let mut policy = settings.global.get(GitRunApi::GitDockRun);
        policy.allowed_operations.insert(GitRunOperation::Mount);
        policy.allowed_operations.insert(GitRunOperation::Unmount);
        settings.global.set(GitRunApi::GitDockRun, policy);
    }

    #[test]
    fn mount_is_denied_when_logic_container_is_not_mountable() {
        let mut settings = settings_for_dock();
        enable_mount_operations(&mut settings);
        let dir = std::env::temp_dir().join(format!("gitrun-gate-mount-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("payload.txt");
        std::fs::write(&source, "safe").unwrap();
        let repo = settings.repositories.get_mut("owner/repo").unwrap();
        repo.docker.allowed_mounts = MountPolicy {
            enabled: true,
            rules: vec![MountRule {
                source: dir.to_string_lossy().into_owned(),
                recursive: true,
                read_only: true,
                allow: true,
            }],
        };
        // settings_for_dock deliberately leaves mountable=false.
        let caller = VerifiedCaller::new("owner/repo", "ci.yml", "build", "runner-1");
        let result = authorize(
            &settings,
            &caller,
            GitRunApi::GitDockRun,
            GitRunOperation::Mount,
            Some("cache"),
            BTreeMap::from([
                ("source".into(), source.to_string_lossy().into_owned()),
                ("target".into(), "/workspace/shared".into()),
                ("read_only".into(), "true".into()),
            ]),
            None,
        );
        assert!(matches!(result, Err(ApiGateError::PolicyDenied { .. })));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mount_enforces_enabled_allowlist_and_read_only_mode() {
        let mut settings = settings_for_dock();
        enable_mount_operations(&mut settings);
        let dir =
            std::env::temp_dir().join(format!("gitrun-gate-mount-policy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("payload.txt");
        std::fs::write(&source, "safe").unwrap();
        {
            let repo = settings.repositories.get_mut("owner/repo").unwrap();
            repo.docker
                .logic_containers
                .get_mut("cache")
                .unwrap()
                .mountable = true;
        }
        let caller = VerifiedCaller::new("owner/repo", "ci.yml", "build", "runner-1");

        let args = |read_only: &str| {
            BTreeMap::from([
                ("source".into(), source.to_string_lossy().into_owned()),
                ("target".into(), "/workspace/shared".into()),
                ("read_only".into(), read_only.into()),
            ])
        };
        let disabled = authorize(
            &settings,
            &caller,
            GitRunApi::GitDockRun,
            GitRunOperation::Mount,
            Some("cache"),
            args("true"),
            None,
        );
        assert!(matches!(disabled, Err(ApiGateError::PolicyDenied { .. })));

        {
            let repo = settings.repositories.get_mut("owner/repo").unwrap();
            repo.docker.allowed_mounts = MountPolicy {
                enabled: true,
                rules: vec![MountRule {
                    source: dir.to_string_lossy().into_owned(),
                    recursive: true,
                    read_only: true,
                    allow: true,
                }],
            };
        }
        let writable = authorize(
            &settings,
            &caller,
            GitRunApi::GitDockRun,
            GitRunOperation::Mount,
            Some("cache"),
            args("false"),
            None,
        );
        assert!(matches!(writable, Err(ApiGateError::PolicyDenied { .. })));
        let read_only = authorize(
            &settings,
            &caller,
            GitRunApi::GitDockRun,
            GitRunOperation::Mount,
            Some("cache"),
            args("true"),
            None,
        );
        assert!(read_only.is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn register_permanent_uses_boolean_modifier() {
        let mut settings = GitRunSettings::default();
        let mut matrix = gitrun_core::PolicyMatrix::default();
        matrix.set(
            GitRunApi::GitRegisterRun,
            ApiPolicy::enabled_with([GitRunOperation::Register]),
        );
        settings.global = matrix;
        settings.repositories.insert(
            "owner/repo".into(),
            RepositorySettings {
                register: gitrun_core::RegisterPolicy {
                    enabled: true,
                    allow_workflow: true,
                    allow_permanent: false,
                    allowed_entries: vec!["*".into()],
                },
                ..RepositorySettings::default()
            },
        );
        let caller = VerifiedCaller::new("owner/repo", "ci.yml", "build", "runner-1");

        let args = BTreeMap::from([
            ("name".into(), "tool".into()),
            ("entry".into(), "/opt/tool".into()),
            ("permanent".into(), "true".into()),
        ]);
        let result = authorize(
            &settings,
            &caller,
            GitRunApi::GitRegisterRun,
            GitRunOperation::Register,
            None,
            args,
            None,
        );
        assert!(matches!(result, Err(ApiGateError::PolicyDenied { .. })));
    }

    fn settings_for_register(allowed_entries: Vec<String>) -> GitRunSettings {
        let mut settings = GitRunSettings::default();
        let mut matrix = gitrun_core::PolicyMatrix::default();
        matrix.set(
            GitRunApi::GitRegisterRun,
            ApiPolicy::enabled_with([GitRunOperation::Register]),
        );
        settings.global = matrix;
        settings.repositories.insert(
            "owner/repo".into(),
            RepositorySettings {
                register: gitrun_core::RegisterPolicy {
                    enabled: true,
                    allow_workflow: true,
                    allow_permanent: false,
                    allowed_entries,
                },
                ..RepositorySettings::default()
            },
        );
        settings
    }

    #[test]
    fn register_permanent_values_use_the_shared_canonical_boolean_parser() {
        let settings = settings_for_register(vec!["*".into()]);
        let caller = VerifiedCaller::new("owner/repo", "ci.yml", "build", "runner-1");
        let args = |permanent: &str| {
            BTreeMap::from([
                ("name".into(), "tool".into()),
                ("entry".into(), "/home/runner/tool".into()),
                ("permanent".into(), permanent.into()),
            ])
        };

        assert!(authorize(
            &settings,
            &caller,
            GitRunApi::GitRegisterRun,
            GitRunOperation::Register,
            None,
            args("false"),
            None,
        )
        .is_ok());

        assert!(matches!(
            authorize(
                &settings,
                &caller,
                GitRunApi::GitRegisterRun,
                GitRunOperation::Register,
                None,
                args("true"),
                None,
            ),
            Err(ApiGateError::PolicyDenied { .. })
        ));

        for value in ["TRUE", "False", "yes", "1"] {
            assert!(
                matches!(
                    authorize(
                        &settings,
                        &caller,
                        GitRunApi::GitRegisterRun,
                        GitRunOperation::Register,
                        None,
                        args(value),
                        None,
                    ),
                    Err(ApiGateError::InvalidArguments { detail, .. })
                        if detail.contains("permanent must be true or false")
                ),
                "non-canonical boolean {value:?} must be rejected"
            );
        }
    }

    #[test]
    fn register_entry_must_match_the_repository_allowlist_before_authorization() {
        let settings = settings_for_register(vec!["/home/runner/approved".into()]);
        let caller = VerifiedCaller::new("owner/repo", "ci.yml", "build", "runner-1");
        let args = |entry: &str| {
            BTreeMap::from([
                ("name".into(), "tool".into()),
                ("entry".into(), entry.into()),
                ("permanent".into(), "false".into()),
            ])
        };

        let denied = authorize(
            &settings,
            &caller,
            GitRunApi::GitRegisterRun,
            GitRunOperation::Register,
            None,
            args("/home/runner/unapproved"),
            None,
        );
        assert!(matches!(
            denied,
            Err(ApiGateError::ResourceDenied { resource }) if resource == "/home/runner/unapproved"
        ));

        let allowed = authorize(
            &settings,
            &caller,
            GitRunApi::GitRegisterRun,
            GitRunOperation::Register,
            None,
            args("/home/runner/approved"),
            None,
        );
        assert!(allowed.is_ok());
    }

    #[test]
    fn dock_connect_and_disconnect_only_authorize_the_callers_current_job() {
        let settings = settings_for_dock();
        let caller = VerifiedCaller::new("owner/repo", "ci.yml", "build", "runner-1");

        for operation in [GitRunOperation::Connect, GitRunOperation::Disconnect] {
            let result = authorize(
                &settings,
                &caller,
                GitRunApi::GitDockRun,
                operation,
                None,
                BTreeMap::from([("job".into(), "cache".into())]),
                None,
            );
            assert!(matches!(
                result,
                Err(ApiGateError::PolicyDenied { reason })
                    if reason.contains("caller's current workflow job")
            ));
        }
    }

    #[test]
    fn dock_connect_and_disconnect_allow_the_current_job_when_policy_permits_it() {
        let mut settings = settings_for_dock();
        settings
            .repositories
            .get_mut("owner/repo")
            .unwrap()
            .docker
            .allowed_job_names = vec!["build".into()];
        let caller = VerifiedCaller::new("owner/repo", "ci.yml", "build", "runner-1");

        for operation in [GitRunOperation::Connect, GitRunOperation::Disconnect] {
            let result = authorize(
                &settings,
                &caller,
                GitRunApi::GitDockRun,
                operation,
                None,
                BTreeMap::from([("job".into(), "build".into())]),
                None,
            );
            assert!(result.is_ok());
        }
    }

    #[test]
    fn melt_defaults_to_requesting_runner_target() {
        let settings = settings_for_dock();
        let caller = VerifiedCaller::new("owner/repo", "ci.yml", "build", "runner-1");
        let result = authorize(
            &settings,
            &caller,
            GitRunApi::GitDockRun,
            GitRunOperation::Melt,
            Some("cache"),
            BTreeMap::new(),
            None,
        );
        assert!(result.is_ok());
        assert_eq!(result.unwrap().arguments.get("target"), None);
    }
}

#[cfg(kani)]
mod kani_verification {
    use super::api_operation_authorized;

    #[kani::proof]
    fn api_operation_authorization_is_fail_closed() {
        let api_enabled: bool = kani::any();
        let operation_supported: bool = kani::any();
        let policy_enabled: bool = kani::any();
        assert_eq!(
            api_operation_authorized(api_enabled, operation_supported, policy_enabled),
            api_enabled && operation_supported && policy_enabled
        );
    }
}

#[cfg(verus)]
mod verus_verification {
    use super::api_operation_authorized;
    use vstd::prelude::*;

    verus! {
        proof fn api_operation_authorization_is_fail_closed(
            api_enabled: bool,
            operation_supported: bool,
            policy_enabled: bool,
        )
            ensures
                api_operation_authorized(api_enabled, operation_supported, policy_enabled)
                    == (api_enabled && operation_supported && policy_enabled),
        {
        }
    }
}

#[cfg(kani)]
fn main() {}

#[cfg(verus)]
fn main() {}
