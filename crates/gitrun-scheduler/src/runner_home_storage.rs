//! Quota-backed runner-home provisioning for Linux hosts.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Xfs,
    Btrfs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub filesystem: String,
    pub supported: bool,
    pub quota_enabled: bool,
    pub xfs_quota_tool: bool,
    pub btrfs_tool: bool,
    pub detail: String,
}

fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|error| format!("start {program}: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{program} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

pub fn parse_size(raw: &str) -> Result<u64, String> {
    let value = raw.trim();
    if value.is_empty() || value != raw {
        return Err("size must not be empty or padded".into());
    }

    let split = value
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(value.len());
    let amount: u64 = value[..split]
        .parse()
        .map_err(|_| "invalid runner-home size")?;
    let factor = match value[split..].to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" | "kib" => 1024,
        "m" | "mb" | "mib" => 1024u64.pow(2),
        "g" | "gb" | "gib" => 1024u64.pow(3),
        "t" | "tb" | "tib" => 1024u64.pow(4),
        _ => return Err("unsupported runner-home size suffix".into()),
    };

    amount
        .checked_mul(factor)
        .filter(|bytes| *bytes > 0)
        .ok_or_else(|| "runner-home size overflows or is zero".into())
}

fn safe_name(name: &str) -> Result<String, String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.len() > 120
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    {
        return Err("runner storage name contains unsupported characters".into());
    }
    Ok(name.to_owned())
}

fn mountpoint(path: &Path) -> Result<PathBuf, String> {
    let raw = output(
        "findmnt",
        &[
            "-n",
            "-o",
            "TARGET",
            "--target",
            path.to_str().ok_or("non-UTF8 storage path")?,
        ],
    )?;
    let mountpoint = PathBuf::from(raw);
    if !mountpoint.is_absolute() {
        return Err("filesystem mountpoint is not absolute".into());
    }
    Ok(mountpoint)
}

fn command_exists(program: &str) -> bool {
    Command::new("sh")
        .args(["-c", "command -v \"$1\" >/dev/null 2>&1", "sh", program])
        .status()
        .is_ok_and(|status| status.success())
}

fn btrfs_quotas_enabled(report: &str) -> bool {
    report.lines().any(|line| {
        let Some((key, value)) = line.split_once(':') else {
            return false;
        };
        key.trim().eq_ignore_ascii_case("enabled")
            && matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "yes" | "on" | "true"
            )
    }) || report.lines().any(|line| {
        let Some((key, value)) = line.split_once(':') else {
            return false;
        };
        key.trim().eq_ignore_ascii_case("status")
            && matches!(value.trim().to_ascii_lowercase().as_str(), "on" | "enabled")
    })
}

pub fn inspect(root: &Path) -> Status {
    let target = root
        .ancestors()
        .find(|candidate| candidate.exists())
        .unwrap_or(Path::new("/"));
    let target_path = target.to_str().unwrap_or("/");
    let filesystem = output("findmnt", &["-n", "-o", "FSTYPE", "--target", target_path])
        .unwrap_or_else(|error| format!("unknown ({error})"));
    let xfs_quota_tool = command_exists("xfs_quota");
    let btrfs_tool = command_exists("btrfs");

    let quota_enabled = match filesystem.as_str() {
        "xfs" if xfs_quota_tool => output("xfs_quota", &["-x", "-c", "state -p", target_path])
            .is_ok_and(|report| {
                let report = report.to_ascii_lowercase();
                report.contains("accounting: on") && report.contains("enforcement: on")
            }),
        "btrfs" if btrfs_tool => output("btrfs", &["quota", "status", target_path])
            .is_ok_and(|report| btrfs_quotas_enabled(&report)),
        _ => false,
    };

    let supported = matches!(filesystem.as_str(), "xfs" | "btrfs") && quota_enabled;
    let detail = match filesystem.as_str() {
        "xfs" if !xfs_quota_tool => "XFS detected, but xfs_quota is unavailable".into(),
        "xfs" if !quota_enabled => {
            "XFS project quota accounting/enforcement is not enabled on the storage filesystem"
                .into()
        }
        "btrfs" if !btrfs_tool => "Btrfs detected, but btrfs-progs is unavailable".into(),
        "btrfs" if !quota_enabled => {
            "Btrfs qgroup quotas are not enabled on the storage filesystem".into()
        }
        "xfs" | "btrfs" => {
            "Filesystem, quota tooling and filesystem-wide enforcement are available; each runner limit is verified at provisioning".into()
        }
        _ => format!("XFS or Btrfs is required; detected {filesystem}"),
    };

    Status {
        filesystem,
        supported,
        quota_enabled,
        xfs_quota_tool,
        btrfs_tool,
        detail,
    }
}

pub fn provision(
    backend: Backend,
    root: &Path,
    runner_name: &str,
    size: &str,
) -> Result<PathBuf, String> {
    if !cfg!(target_os = "linux") {
        return Err("quota-backed runner homes require Linux".into());
    }

    let name = safe_name(runner_name)?;
    let bytes = parse_size(size)?;
    // Reject an existing non-directory (including symlinks) before create_dir_all:
    // otherwise a regular file produces an incidental AlreadyExists error instead
    // of the storage-root policy error. Keep the post-creation metadata check below
    // as a second validation against changes during setup.
    match std::fs::symlink_metadata(root) {
        Ok(metadata) if !metadata.is_dir() || metadata.file_type().is_symlink() => {
            return Err("runner storage root must be a real directory".into());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(root)
                .map_err(|error| format!("create storage root: {error}"))?;
        }
        Err(error) => return Err(format!("inspect storage root: {error}")),
    }

    let root_metadata = std::fs::symlink_metadata(root).map_err(|error| error.to_string())?;
    if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
        return Err("runner storage root must be a real directory".into());
    }
    let canonical_root = root
        .canonicalize()
        .map_err(|error| format!("canonicalize runner storage root: {error}"))?;
    if canonical_root.as_path() != root {
        return Err("runner storage root must not traverse symlink ancestors".into());
    }
    let root = canonical_root;

    let root_path = root.to_str().ok_or("non-UTF8 storage root")?;
    output("chown", &["0:0", root_path])?;
    output("chmod", &["0700", root_path])?;

    let filesystem = output("findmnt", &["-n", "-o", "FSTYPE", "--target", root_path])?;
    let expected_filesystem = match backend {
        Backend::Xfs => "xfs",
        Backend::Btrfs => "btrfs",
    };
    if filesystem != expected_filesystem {
        return Err(format!(
            "requested {expected_filesystem} runner-home quota but storage root is on {filesystem}"
        ));
    }

    let path = root.join(&name);
    if std::fs::symlink_metadata(&path).is_ok() {
        return Err(
            "runner storage path already exists; refusing to reuse unverified quota state".into(),
        );
    }

    match backend {
        Backend::Btrfs => {
            let path_string = path.to_str().ok_or("non-UTF8 runner path")?;
            output("btrfs", &["subvolume", "create", path_string])?;

            let mut qgroup_created = false;
            let mut qgroup_registry_recorded = false;
            let mut subvolume_id_for_rollback = None;
            let setup = (|| {
                let root_string = root.to_str().ok_or("non-UTF8 root")?;
                let status_before =
                    output("btrfs", &["quota", "status", root_string]).unwrap_or_default();
                let was_enabled = btrfs_quotas_enabled(&status_before);
                if !was_enabled {
                    if let Err(enable_error) = output("btrfs", &["quota", "enable", root_string]) {
                        let already_enabled = output("btrfs", &["quota", "status", root_string])
                            .is_ok_and(|status| btrfs_quotas_enabled(&status));
                        if !already_enabled {
                            return Err(format!("enable Btrfs qgroup quotas: {enable_error}"));
                        }
                    }
                    // Enabling qgroups starts the initial accounting scan. Limits
                    // must not be trusted until that scan has completed.
                    output("btrfs", &["quota", "rescan", "-w", root_string])?;
                } else if status_before
                    .to_ascii_lowercase()
                    .contains("rescan status: running")
                {
                    output("btrfs", &["quota", "rescan", "-w", root_string])?;
                }

                let subvolume_id = output("btrfs", &["inspect-internal", "rootid", path_string])?
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| "invalid Btrfs subvolume ID")?;
                subvolume_id_for_rollback = Some(subvolume_id);
                let qgroup = format!("1/{}", qgroup_id(&name));
                let existing = output("btrfs", &["qgroup", "show", "--raw", root_string])?;
                if existing
                    .lines()
                    .any(|line| line.split_whitespace().next() == Some(qgroup.as_str()))
                {
                    return Err(
                        "Btrfs qgroup ID collision; refusing to reuse existing accounting group"
                            .into(),
                    );
                }

                output("btrfs", &["qgroup", "create", &qgroup, root_string])?;
                qgroup_created = true;
                append_registry(
                    &btrfs_qgroup_registry_path(&root),
                    &btrfs_qgroup_registry_entry(&name),
                )?;
                qgroup_registry_recorded = true;
                output(
                    "btrfs",
                    &[
                        "qgroup",
                        "assign",
                        &format!("0/{subvolume_id}"),
                        &qgroup,
                        root_string,
                    ],
                )?;
                output(
                    "btrfs",
                    &["qgroup", "limit", &bytes.to_string(), &qgroup, root_string],
                )?;

                let report = output(
                    "btrfs",
                    &["qgroup", "show", "--raw", "-r", "--sync", root_string],
                )?;
                let row = report
                    .lines()
                    .find(|line| line.split_whitespace().next() == Some(qgroup.as_str()))
                    .ok_or("Btrfs qgroup missing from accounting report")?;
                let fields: Vec<&str> = row.split_whitespace().collect();
                if fields.get(3).and_then(|value| value.parse::<u64>().ok()) != Some(bytes) {
                    return Err(
                        "Btrfs hard referenced-byte quota does not match the requested limit"
                            .into(),
                    );
                }
                Ok(())
            })();

            if let Err(error) = setup {
                let qgroup = format!("1/{}", qgroup_id(&name));
                let root_string = root.to_str().unwrap_or("");
                if qgroup_created {
                    if let Some(subvolume_id) = subvolume_id_for_rollback {
                        let _ = output(
                            "btrfs",
                            &[
                                "qgroup",
                                "remove",
                                &format!("0/{subvolume_id}"),
                                &qgroup,
                                root_string,
                            ],
                        );
                    }
                    if let Err(cleanup_error) =
                        output("btrfs", &["qgroup", "destroy", &qgroup, root_string])
                    {
                        return Err(format!(
                            "{error}; qgroup rollback failed ({cleanup_error}); preserving the subvolume and registry entry for retry"
                        ));
                    }
                } else {
                    let report = match output("btrfs", &["qgroup", "show", "--raw", root_string]) {
                        Ok(report) => report,
                        Err(report_error) => {
                            if !qgroup_registry_recorded {
                                let _ = append_registry(
                                    &btrfs_qgroup_registry_path(&root),
                                    &btrfs_qgroup_registry_entry(&name),
                                );
                            }
                            return Err(format!(
                                "{error}; unable to verify qgroup rollback ({report_error}); preserving the subvolume for retry"
                            ));
                        }
                    };
                    if qgroup_exists(&report, &qgroup) {
                        // This attempt did not create the qgroup. It may belong
                        // to another runner or predate this provisioning attempt;
                        // never register it as ours or let orphan cleanup destroy it.
                    }
                    if qgroup_registry_recorded {
                        remove_registry_entry(
                            &btrfs_qgroup_registry_path(&root),
                            &format!("{}:", qgroup_id(&name)),
                        )?;
                    }
                }

                if qgroup_created {
                    remove_registry_entry(
                        &btrfs_qgroup_registry_path(&root),
                        &format!("{}:", qgroup_id(&name)),
                    )?;
                }
                output("btrfs", &["subvolume", "delete", path_string]).map_err(
                    |cleanup_error| format!("{error}; subvolume rollback failed: {cleanup_error}"),
                )?;
                return Err(error);
            }
        }
        Backend::Xfs => {
            let id = qgroup_id(&name);
            let project = format!("gitrun-{id}");
            let root_mount = mountpoint(&root)?;
            let mount_string = root_mount.to_str().ok_or("non-UTF8 XFS mountpoint")?;
            let path_string = path.to_str().ok_or("non-UTF8 runner path")?;
            ensure_private_xfs_registries(&root)?;
            let projects = projects_registry_path(&root);
            let project_ids = projid_registry_path(&root);
            let projects_arg = projects.to_string_lossy().into_owned();
            let project_ids_arg = project_ids.to_string_lossy().into_owned();
            let project_line = format!("{id}:{path_string}");
            let project_id_line = format!("{project}:{id}");

            let quota_state =
                output("xfs_quota", &["-x", "-c", "state -p", mount_string])?.to_ascii_lowercase();
            if !quota_state.contains("accounting: on") || !quota_state.contains("enforcement: on") {
                return Err(
                    "XFS project quota accounting and enforcement must be enabled on the storage filesystem"
                        .into(),
                );
            }

            std::fs::create_dir(&path)
                .map_err(|error| format!("create XFS runner directory: {error}"))?;
            if let Err(error) = append_registry(&projects, &project_line) {
                return match std::fs::remove_dir(&path) {
                    Ok(()) => Err(error),
                    Err(cleanup_error) => Err(format!(
                        "{error}; runner-home creation rollback failed: {cleanup_error}"
                    )),
                };
            }
            if let Err(error) = append_registry(&project_ids, &project_id_line) {
                if let Err(cleanup_error) = remove_registry_entry(&projects, &format!("{id}:")) {
                    return Err(format!(
                        "{error}; XFS registry rollback failed: {cleanup_error}; preserving {} for reconciliation",
                        path.display()
                    ));
                }
                return match std::fs::remove_dir(&path) {
                    Ok(()) => Err(error),
                    Err(cleanup_error) => Err(format!(
                        "{error}; runner-home creation rollback failed: {cleanup_error}"
                    )),
                };
            }

            let setup = (|| {
                output(
                    "xfs_quota",
                    &[
                        "-D",
                        &projects_arg,
                        "-P",
                        &project_ids_arg,
                        "-x",
                        "-c",
                        &format!("project -s {project}"),
                        "-c",
                        &format!("limit -p bhard={bytes} {project}"),
                        mount_string,
                    ],
                )?;

                let report = output(
                    "xfs_quota",
                    &[
                        "-D",
                        &projects_arg,
                        "-P",
                        &project_ids_arg,
                        "-x",
                        "-c",
                        "report -p -n -b",
                        mount_string,
                    ],
                )?;
                let id_string = id.to_string();
                let row = report
                    .lines()
                    .find(|line| {
                        line.split_whitespace()
                            .next()
                            .and_then(|field| field.strip_prefix('#').or(Some(field)))
                            == Some(id_string.as_str())
                    })
                    .ok_or("XFS project is absent from quota report")?;
                let fields: Vec<&str> = row.split_whitespace().collect();
                let hard_kib = fields
                    .get(3)
                    .ok_or("XFS quota report omitted the hard block limit")?
                    .parse::<u64>()
                    .map_err(|_| "XFS hard quota report is not numeric")?;
                if hard_kib.checked_mul(1024) != Some(bytes) {
                    return Err("XFS hard quota does not match the requested byte limit".into());
                }
                Ok(())
            })();

            if let Err(error) = setup {
                if let Err(cleanup_error) = cleanup(Backend::Xfs, &path) {
                    return Err(format!(
                        "{error}; XFS quota rollback deferred for {}: {cleanup_error}",
                        path.display()
                    ));
                }
                return Err(error);
            }
        }
    }

    let path_string = path.to_str().ok_or("non-UTF8 runner path")?;
    if let Err(error) = output("chown", &["1000:1000", path_string])
        .and_then(|_| output("chmod", &["0700", path_string]).map(|_| ()))
    {
        let rollback = cleanup(backend, &path);
        return Err(match rollback {
            Ok(()) => format!("set runner-home ownership/permissions: {error}"),
            Err(cleanup_error) => format!(
                "set runner-home ownership/permissions: {error}; rollback failed: {cleanup_error}"
            ),
        });
    }

    Ok(path)
}

fn btrfs_qgroup_registry_path(root: &Path) -> PathBuf {
    root.join(".gitrun-btrfs-qgroups")
}

fn btrfs_qgroup_registry_entry(name: &str) -> String {
    format!("{}:{name}", qgroup_id(name))
}

fn qgroup_exists(report: &str, qgroup: &str) -> bool {
    report
        .lines()
        .any(|line| line.split_whitespace().next() == Some(qgroup))
}

fn cleanup_missing_btrfs_qgroups(
    root: &Path,
    live_names: &HashSet<String>,
    only_name: Option<&str>,
) -> Result<usize, String> {
    let registry = btrfs_qgroup_registry_path(root);
    let contents = read_registry(&registry)?;
    let root_string = root.to_str().ok_or("non-UTF8 Btrfs root")?;
    let mut cleaned = 0usize;

    for line in contents.lines() {
        let Some((id, raw_name)) = line.split_once(':') else {
            return Err("invalid Btrfs qgroup registry entry".into());
        };
        let name = safe_name(raw_name)?;
        let id_value = id
            .parse::<u32>()
            .map_err(|_| "invalid Btrfs qgroup registry ID")?;
        if id_value != qgroup_id(&name) {
            return Err(format!(
                "Btrfs qgroup registry ID does not match runner {name}"
            ));
        }
        if only_name.is_some_and(|selected| selected != name) || live_names.contains(&name) {
            continue;
        }

        let home = root.join(&name);
        match std::fs::symlink_metadata(&home) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(format!(
                    "refusing to retire Btrfs qgroup for non-directory runner path {}",
                    home.display()
                ));
            }
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("inspect missing runner home: {error}")),
        }

        let qgroup = format!("1/{id_value}");
        let report = output("btrfs", &["qgroup", "show", "--raw", root_string])?;
        if qgroup_exists(&report, &qgroup) {
            output("btrfs", &["qgroup", "destroy", &qgroup, root_string])?;
        }
        remove_registry_entry(&registry, &format!("{id_value}:"))?;
        cleaned += 1;
    }

    Ok(cleaned)
}

fn cleanup_missing_xfs_projects(
    root: &Path,
    live_names: &HashSet<String>,
    only_name: Option<&str>,
) -> Result<usize, String> {
    ensure_private_xfs_registries(root)?;
    let projects = projects_registry_path(root);
    let project_ids = projid_registry_path(root);
    let contents = read_registry(&projects)?;
    let project_ids_contents = read_registry(&project_ids)?;
    let mut cleaned = 0usize;

    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((id, raw_path)) = line.split_once(':') else {
            return Err("invalid XFS projects registry entry".into());
        };
        let id_value = id.parse::<u32>().map_err(|_| "invalid XFS project ID")?;
        let home = Path::new(raw_path);
        if home.parent() != Some(root) {
            continue;
        }
        let Some(raw_name) = home.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let name = safe_name(raw_name)?;
        if id_value != qgroup_id(&name) {
            return Err(format!("XFS project ID does not match runner {name}"));
        }
        if only_name.is_some_and(|selected| selected != name.as_str()) || live_names.contains(&name)
        {
            continue;
        }
        let project = format!("gitrun-{id_value}");
        let expected_project_id_line = format!("{project}:{id_value}");
        let project_id_entry = project_ids_contents.lines().find(|entry| {
            entry
                .split_once(':')
                .is_some_and(|(key, _)| key == project.as_str())
        });
        if project_id_entry.is_some_and(|entry| entry != expected_project_id_line.as_str()) {
            return Err(format!(
                "XFS project ID registry conflicts for runner {name}"
            ));
        }

        match std::fs::symlink_metadata(home) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(format!(
                    "refusing to retire XFS project {id_value} for non-directory runner path {}",
                    home.display()
                ));
            }
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("inspect missing XFS runner home: {error}")),
        }

        // The home path is already absent, so its inodes have been removed.
        // Do not invoke project -C against a missing tree; retire the durable
        // project-name mappings so a later startup cannot rediscover stale state.
        remove_registry_entry(&project_ids, &format!("{project}:"))?;
        remove_registry_entry(&projects, &format!("{id_value}:"))?;
        cleaned += 1;
    }

    Ok(cleaned)
}

fn projects_registry_path(root: &Path) -> PathBuf {
    #[cfg(test)]
    if let Some(path) = std::env::var_os("GITRUN_XFS_PROJECTS_FILE") {
        return PathBuf::from(path);
    }
    root.parent().unwrap_or(root).join("xfs-projects")
}
fn projid_registry_path(root: &Path) -> PathBuf {
    #[cfg(test)]
    if let Some(path) = std::env::var_os("GITRUN_XFS_PROJID_FILE") {
        return PathBuf::from(path);
    }
    root.parent().unwrap_or(root).join("xfs-projid")
}
fn ensure_private_xfs_registries(root: &Path) -> Result<(), String> {
    with_registry_lock(|| {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let test_override = cfg!(test)
            && (std::env::var_os("GITRUN_XFS_PROJECTS_FILE").is_some()
                || std::env::var_os("GITRUN_XFS_PROJID_FILE").is_some());
        for (private_path, legacy_path) in [
            (projects_registry_path(root), Path::new("/etc/projects")),
            (projid_registry_path(root), Path::new("/etc/projid")),
        ] {
            let parent = private_path.parent().ok_or_else(|| {
                format!(
                    "XFS registry path has no parent: {}",
                    private_path.display()
                )
            })?;
            let parent_metadata = std::fs::symlink_metadata(parent).map_err(|error| {
                format!(
                    "inspect XFS registry directory {}: {error}",
                    parent.display()
                )
            })?;
            if parent_metadata.file_type().is_symlink()
                || !parent_metadata.is_dir()
                || parent_metadata.uid() != unsafe { libc::geteuid() }
                || parent_metadata.permissions().mode() & 0o022 != 0
            {
                return Err(format!(
                    "XFS registry directory {} must be a real, service-owned, non-writable-by-group-or-world directory",
                    parent.display()
                ));
            }

            match std::fs::symlink_metadata(&private_path) {
                Ok(metadata) => {
                    if metadata.file_type().is_symlink()
                        || !metadata.is_file()
                        || metadata.nlink() != 1
                        || metadata.uid() != unsafe { libc::geteuid() }
                        || metadata.permissions().mode() & 0o077 != 0
                    {
                        return Err(format!(
                            "private XFS registry {} must be a private, service-owned regular file",
                            private_path.display()
                        ));
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    // Preserve existing host project mappings on first migration,
                    // but keep subsequent updates inside this private service-state registry.
                    let legacy_contents = if test_override {
                        String::new()
                    } else {
                        match std::fs::symlink_metadata(legacy_path) {
                            Ok(metadata) => {
                                if metadata.file_type().is_symlink()
                                    || !metadata.is_file()
                                    || metadata.nlink() != 1
                                    || metadata.uid() != 0
                                    || metadata.permissions().mode() & 0o022 != 0
                                {
                                    return Err(format!(
                                        "legacy XFS registry {} is not a regular, non-symlink file",
                                        legacy_path.display()
                                    ));
                                }
                                read_registry(legacy_path)?
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                                String::new()
                            }
                            Err(error) => {
                                return Err(format!(
                                    "inspect legacy XFS registry {}: {error}",
                                    legacy_path.display()
                                ));
                            }
                        }
                    };
                    write_registry_atomically(&private_path, &legacy_contents)?;
                }
                Err(error) => {
                    return Err(format!(
                        "inspect private XFS registry {}: {error}",
                        private_path.display()
                    ));
                }
            }
        }
        Ok(())
    })
}

fn registry_lock_path() -> PathBuf {
    #[cfg(test)]
    {
        // Ordinary unit tests run unprivileged and must not depend on the
        // service-owned /run/lock directory. A process-scoped lock serializes
        // parallel registry tests without changing production permissions.
        std::env::var_os("GITRUN_XFS_REGISTRY_LOCK")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::temp_dir().join(format!(
                    "gitrun-xfs-project-registry-test-{}.lock",
                    std::process::id()
                ))
            })
    }
    #[cfg(not(test))]
    PathBuf::from("/run/lock/gitrun-xfs-project-registry.lock")
}

fn with_registry_lock<T>(operation: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        if let Some(parent) = registry_lock_path().parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(registry_lock_path())
            .map_err(|error| error.to_string())?;
        let metadata = lock.metadata().map_err(|error| error.to_string())?;
        if !metadata.is_file() || metadata.permissions().mode() & 0o077 != 0 {
            return Err(
                "XFS registry lock sidecar must be a private regular file (mode 0600)".into(),
            );
        }

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let result = unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            if result == 0 {
                break;
            }
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::WouldBlock
                || std::time::Instant::now() >= deadline
            {
                return Err(format!("lock XFS registry within 10 seconds: {error}"));
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }

        let result = operation();
        unsafe {
            libc::flock(lock.as_raw_fd(), libc::LOCK_UN);
        }
        result
    }
    #[cfg(not(target_os = "linux"))]
    {
        operation()
    }
}

fn read_registry(path: &Path) -> Result<String, String> {
    match std::fs::read_to_string(path) {
        Ok(contents) => Ok(contents),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(format!("read {}: {error}", path.display())),
    }
}

fn write_registry_atomically(path: &Path, contents: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

    let parent = path
        .parent()
        .ok_or_else(|| format!("registry path has no parent: {}", path.display()))?;
    let existing = match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.nlink() != 1 {
                return Err(format!(
                    "registry {} must be a regular, single-link, non-symlink file",
                    path.display()
                ));
            }
            Some(metadata)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("inspect {}: {error}", path.display())),
    };
    let mode = existing
        .as_ref()
        .map(|metadata| metadata.permissions().mode() & 0o777)
        .unwrap_or(0o600);
    let uid = existing
        .as_ref()
        .map(|metadata| metadata.uid())
        .unwrap_or_else(|| unsafe { libc::geteuid() });
    let gid = existing
        .as_ref()
        .map(|metadata| metadata.gid())
        .unwrap_or_else(|| unsafe { libc::getegid() });
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = parent.join(format!(
        ".{}.{}-{nonce}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("registry"),
        std::process::id()
    ));

    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true).mode(mode);
        let mut file = options
            .open(&temporary)
            .map_err(|error| format!("create registry temporary file: {error}"))?;
        if unsafe { libc::fchown(file.as_raw_fd(), uid, gid) } != 0 {
            return Err(format!(
                "preserve registry ownership: {}",
                std::io::Error::last_os_error()
            ));
        }
        file.set_permissions(std::fs::Permissions::from_mode(mode))
            .map_err(|error| format!("set registry permissions: {error}"))?;
        file.write_all(contents.as_bytes())
            .map_err(|error| format!("write registry temporary file: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("sync registry temporary file: {error}"))?;
        std::fs::rename(&temporary, path)
            .map_err(|error| format!("publish registry {}: {error}", path.display()))?;
        std::fs::File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|error| format!("sync registry directory: {error}"))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn append_registry(path: &Path, line: &str) -> Result<(), String> {
    with_registry_lock(|| {
        let contents = read_registry(path)?;
        let key = line.split_once(':').map(|(key, _)| key).unwrap_or(line);
        if let Some(existing) = contents
            .lines()
            .find(|entry| entry.split_once(':').map(|(key, _)| key) == Some(key))
        {
            if existing == line {
                return Ok(());
            }
            return Err(format!("XFS project registry collision for {key}"));
        }

        let value = line.split_once(':').map(|(_, value)| value).unwrap_or("");
        if contents.lines().any(|entry| {
            entry
                .split_once(':')
                .is_some_and(|(_, existing_value)| existing_value == value)
                && entry != line
        }) {
            return Err(format!("XFS project registry value collision for {value}"));
        }

        let updated = if contents.is_empty() {
            format!("{line}\n")
        } else {
            format!("{}\n{line}\n", contents.trim_end_matches('\n'))
        };
        write_registry_atomically(path, &updated)
    })
}

fn remove_registry_entry(path: &Path, prefix: &str) -> Result<(), String> {
    with_registry_lock(|| {
        let contents = read_registry(path)?;
        if contents.is_empty() && !path.exists() {
            return Ok(());
        }
        let filtered = contents
            .lines()
            .filter(|line| !line.starts_with(prefix))
            .collect::<Vec<_>>()
            .join("\n");
        let updated = if filtered.is_empty() {
            String::new()
        } else {
            format!("{filtered}\n")
        };
        write_registry_atomically(path, &updated)
    })
}

fn qgroup_id(name: &str) -> u32 {
    let mut hash = 2_166_136_261u32;
    for byte in name.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    (hash & 0x7fff_ffff).max(1)
}

pub fn cleanup(backend: Backend, path: &Path) -> Result<(), String> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("inspect runner storage: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("refusing to clean non-directory runner storage".into());
    }

    let name = safe_name(
        path.file_name()
            .and_then(|value| value.to_str())
            .ok_or("invalid runner storage name")?,
    )?;
    let root = path
        .parent()
        .ok_or("runner storage path has no parent")?
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let canonical = path.canonicalize().map_err(|error| error.to_string())?;
    if canonical.parent() != Some(root.as_path()) {
        return Err("runner storage path escaped its managed root".into());
    }

    match backend {
        Backend::Btrfs => {
            let root_string = root.to_str().ok_or("non-UTF8 root")?;
            let path_string = canonical.to_str().ok_or("non-UTF8 runner path")?;
            let subvolume_id = output("btrfs", &["inspect-internal", "rootid", path_string])?
                .trim()
                .parse::<u64>()
                .map_err(|_| "invalid Btrfs subvolume ID")?;
            let qgroup = format!("1/{}", qgroup_id(&name));
            let registry = btrfs_qgroup_registry_path(&root);
            let registry_entry = btrfs_qgroup_registry_entry(&name);
            let registry_contents = read_registry(&registry)?;
            let qgroup_registered = registry_contents.lines().any(|line| line == registry_entry);
            let report = output("btrfs", &["qgroup", "show", "--raw", root_string])?;

            if qgroup_exists(&report, &qgroup) {
                if !qgroup_registered {
                    return Err(format!(
                        "refusing to destroy unregistered Btrfs qgroup {qgroup}; preserving runner home"
                    ));
                }
                let _ = output(
                    "btrfs",
                    &[
                        "qgroup",
                        "remove",
                        &format!("0/{subvolume_id}"),
                        &qgroup,
                        root_string,
                    ],
                );
                output("btrfs", &["qgroup", "destroy", &qgroup, root_string])?;
            }
            remove_registry_entry(&registry, &format!("{}:", qgroup_id(&name)))?;
            output("btrfs", &["subvolume", "delete", path_string])?;
        }
        Backend::Xfs => {
            let id = qgroup_id(&name);
            let project = format!("gitrun-{id}");
            let mount = mountpoint(&root)?;
            let mount_string = mount.to_str().ok_or("non-UTF8 XFS mountpoint")?;
            ensure_private_xfs_registries(&root)?;
            let projects = projects_registry_path(&root);
            let project_ids = projid_registry_path(&root);
            let projects_arg = projects.to_string_lossy().into_owned();
            let project_ids_arg = project_ids.to_string_lossy().into_owned();
            let projects_contents = read_registry(&projects)?;
            let project_ids_contents = read_registry(&project_ids)?;
            let id_string = id.to_string();
            let expected_project_line = format!("{id}:{}", canonical.display());
            let expected_project_id_line = format!("{project}:{id}");
            let project_entry = projects_contents.lines().find(|line| {
                line.split_once(':')
                    .is_some_and(|(key, _)| key == id_string.as_str())
            });
            let project_id_entry = project_ids_contents
                .lines()
                .find(|line| line.split_once(':').is_some_and(|(key, _)| key == project));
            if project_entry.is_some_and(|entry| entry != expected_project_line.as_str())
                || project_id_entry.is_some_and(|entry| entry != expected_project_id_line)
            {
                return Err(
                    "XFS project registry entry conflicts with this runner-home path".into(),
                );
            }
            let project_registered = project_entry == Some(expected_project_line.as_str());
            let project_id_registered = project_id_entry == Some(expected_project_id_line.as_str());

            if project_registered && project_id_registered {
                output(
                    "xfs_quota",
                    &[
                        "-D",
                        &projects_arg,
                        "-P",
                        &project_ids_arg,
                        "-x",
                        "-c",
                        &format!("project -C {project}"),
                        mount_string,
                    ],
                )?;
            }
            remove_registry_entry(&project_ids, &format!("{project}:"))?;
            remove_registry_entry(&projects, &format!("{id}:"))?;
            std::fs::remove_dir_all(&canonical)
                .map_err(|error| format!("remove XFS runner home: {error}"))?;
        }
    }

    Ok(())
}

pub fn cleanup_orphans(root: &Path, live_names: &HashSet<String>) -> Result<usize, String> {
    if !cfg!(target_os = "linux") || !root.exists() {
        return Ok(0);
    }

    let metadata = std::fs::symlink_metadata(root).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("runner storage root must be a real directory".into());
    }

    let canonical_root = root
        .canonicalize()
        .map_err(|error| format!("canonicalize runner storage root: {error}"))?;
    if canonical_root.as_path() != root {
        return Err("runner storage root must not traverse symlink ancestors".into());
    }
    let root = canonical_root;
    let entries = std::fs::read_dir(&root)
        .map_err(|error| format!("read runner storage root: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("read runner storage entry: {error}"))?;
    let has_runner_directories = entries
        .iter()
        .any(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
    ensure_private_xfs_registries(&root)?;
    let btrfs_registry = read_registry(&btrfs_qgroup_registry_path(&root))?;
    let xfs_projects = read_registry(&projects_registry_path(&root))?;
    let has_xfs_pending = xfs_projects.lines().any(|line| {
        line.split_once(':')
            .is_some_and(|(_, path)| Path::new(path).parent() == Some(root.as_path()))
    });
    if !has_runner_directories && btrfs_registry.trim().is_empty() && !has_xfs_pending {
        return Ok(0);
    }
    let filesystem = output(
        "findmnt",
        &[
            "-n",
            "-o",
            "FSTYPE",
            "--target",
            root.to_str().ok_or("non-UTF8 root")?,
        ],
    )?;
    let backend = match filesystem.as_str() {
        "xfs" => Backend::Xfs,
        "btrfs" => Backend::Btrfs,
        _ => {
            return Err(format!(
                "refusing orphan cleanup on unsupported filesystem {filesystem}"
            ));
        }
    };

    let mut removed = 0usize;
    for entry in entries {
        let file_type = entry.file_type().map_err(|error| error.to_string())?;
        if !file_type.is_dir() || file_type.is_symlink() {
            continue;
        }

        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(name) = safe_name(&name) else {
            continue;
        };
        if live_names.contains(&name) {
            continue;
        }

        cleanup(backend, &entry.path())
            .map_err(|error| format!("cleanup orphaned runner-home {name}: {error}"))?;
        removed += 1;
    }

    removed += match backend {
        Backend::Btrfs => cleanup_missing_btrfs_qgroups(&root, live_names, None)?,
        Backend::Xfs => cleanup_missing_xfs_projects(&root, live_names, None)?,
    };

    Ok(removed)
}

pub fn cleanup_registered(root: &Path, runner_name: &str) -> Result<(), String> {
    let name = safe_name(runner_name)?;
    if !root.exists() {
        return Ok(());
    }

    let metadata = std::fs::symlink_metadata(root).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("runner storage root must be a real directory".into());
    }

    let canonical_root = root
        .canonicalize()
        .map_err(|error| format!("canonicalize runner storage root: {error}"))?;
    if canonical_root.as_path() != root {
        return Err("runner storage root must not traverse symlink ancestors".into());
    }
    let root = canonical_root;
    let path = root.join(&name);

    // tmpfs and failed quota provisioning can leave no per-runner home or
    // durable quota record. In that case cleanup is a no-op; do not require
    // the storage root itself to be XFS/Btrfs just to retire an absent runner.
    if std::fs::symlink_metadata(&path)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        ensure_private_xfs_registries(&root)?;
        let btrfs_registry = read_registry(&btrfs_qgroup_registry_path(&root))?;
        let xfs_projects = read_registry(&projects_registry_path(&root))?;
        let xfs_project_ids = read_registry(&projid_registry_path(&root))?;
        let has_btrfs_state = btrfs_registry
            .lines()
            .any(|line| line.starts_with(&format!("{}:", qgroup_id(&name))));
        let path_text = path.to_string_lossy();
        let has_xfs_state = xfs_projects.lines().any(|line| {
            line.split_once(':')
                .is_some_and(|(_, registered)| registered == path_text.as_ref())
        }) || xfs_project_ids
            .lines()
            .any(|line| line.starts_with(&format!("gitrun-{}:", qgroup_id(&name))));
        if !has_btrfs_state && !has_xfs_state {
            return Ok(());
        }
    }

    let filesystem = output(
        "findmnt",
        &[
            "-n",
            "-o",
            "FSTYPE",
            "--target",
            root.to_str().ok_or("non-UTF8 root")?,
        ],
    )?;
    let backend = match filesystem.as_str() {
        "xfs" => Backend::Xfs,
        "btrfs" => Backend::Btrfs,
        _ => {
            return Err(format!(
                "refusing cleanup on unexpected filesystem {filesystem}"
            ));
        }
    };

    if !path.exists() {
        match backend {
            Backend::Btrfs => {
                cleanup_missing_btrfs_qgroups(&root, &HashSet::new(), Some(&name))?;
            }
            Backend::Xfs => {
                cleanup_missing_xfs_projects(&root, &HashSet::new(), Some(&name))?;
            }
        }
        return Ok(());
    }

    cleanup(backend, &path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_binary_sizes() {
        assert_eq!(parse_size("8g").unwrap(), 8 * 1024u64.pow(3));
        assert_eq!(parse_size("512m").unwrap(), 512 * 1024 * 1024);
    }

    #[test]
    fn rejects_ambiguous_sizes() {
        for size in ["", " 8g", "0g", "-1g", "1gbx", "18446744073709551615g"] {
            assert!(parse_size(size).is_err(), "{size}");
        }
    }

    #[test]
    fn validates_runner_storage_names() {
        assert!(safe_name("gitrun-runner_123").is_ok());
        assert!(safe_name(&"a".repeat(120)).is_ok());
        for name in [
            "../escape",
            "a/b",
            "",
            "a b",
            ".",
            "..",
            "runner\0name",
            "é",
        ] {
            assert!(safe_name(name).is_err(), "accepted invalid name {name:?}");
        }
        assert!(safe_name(&"a".repeat(121)).is_err());
    }

    #[test]
    fn parses_every_documented_size_suffix_case_insensitively() {
        for (raw, expected) in [
            ("1", 1),
            ("1b", 1),
            ("1K", 1024),
            ("1kb", 1024),
            ("1KiB", 1024),
            ("1m", 1024u64.pow(2)),
            ("1MB", 1024u64.pow(2)),
            ("1MiB", 1024u64.pow(2)),
            ("1g", 1024u64.pow(3)),
            ("1GB", 1024u64.pow(3)),
            ("1GiB", 1024u64.pow(3)),
            ("1t", 1024u64.pow(4)),
            ("1TB", 1024u64.pow(4)),
            ("1TiB", 1024u64.pow(4)),
        ] {
            assert_eq!(parse_size(raw), Ok(expected), "size {raw}");
        }
    }

    #[test]
    fn qgroup_ids_are_stable_nonzero_and_fit_the_supported_range() {
        let long_name = "a".repeat(120);
        for name in ["runner", "runner-1", "gitrun_runner.2", long_name.as_str()] {
            let first = qgroup_id(name);
            assert_eq!(first, qgroup_id(name));
            assert!((1..=0x7fff_ffff).contains(&first));
        }
    }

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};

            static NEXT_ID: AtomicU64 = AtomicU64::new(0);
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "gitrun-runner-home-{label}-{}-{id}",
                std::process::id()
            ));
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                std::fs::DirBuilder::new()
                    .mode(0o700)
                    .create(&path)
                    .expect("create private isolated test directory");
            }
            #[cfg(not(unix))]
            std::fs::create_dir(&path).expect("create isolated test directory");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn cleanup_rejects_regular_files_before_invoking_backend_tools() {
        let temp = TestDir::new("regular-file");
        let file = temp.path().join("runner-1");
        std::fs::write(&file, b"not a runner home").unwrap();

        let error = cleanup(Backend::Btrfs, &file).unwrap_err();
        assert!(error.contains("refusing to clean non-directory"));
        assert_eq!(std::fs::read(&file).unwrap(), b"not a runner home");
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_rejects_symlinked_runner_homes_without_touching_targets() {
        use std::os::unix::fs::symlink;

        let temp = TestDir::new("cleanup-symlink");
        let target = temp.path().join("target");
        let link = temp.path().join("runner-1");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep"), b"preserve").unwrap();
        symlink(&target, &link).unwrap();

        let error = cleanup(Backend::Btrfs, &link).unwrap_err();
        assert!(error.contains("refusing to clean non-directory"));
        assert_eq!(std::fs::read(target.join("keep")).unwrap(), b"preserve");
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    }

    #[test]
    fn cleanup_orphans_is_a_noop_for_an_empty_storage_root() {
        let temp = TestDir::new("empty-orphans");
        let root = temp.path().join("storage");
        std::fs::create_dir(&root).unwrap();
        let removed = cleanup_orphans(&root, &HashSet::new()).unwrap();
        assert_eq!(removed, 0);
        assert!(root.is_dir());
    }

    #[test]
    fn cleanup_orphans_rejects_a_regular_file_as_the_storage_root() {
        let temp = TestDir::new("file-root");
        let root = temp.path().join("not-a-directory");
        std::fs::write(&root, b"preserve").unwrap();

        let error = cleanup_orphans(&root, &HashSet::new()).unwrap_err();
        assert!(error.contains("runner storage root must be a real directory"));
        assert_eq!(std::fs::read(root).unwrap(), b"preserve");
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_orphans_rejects_a_symlinked_storage_root() {
        use std::os::unix::fs::symlink;

        let temp = TestDir::new("symlink-root");
        let target = temp.path().join("target");
        let root = temp.path().join("root-link");
        std::fs::create_dir(&target).unwrap();
        symlink(&target, &root).unwrap();

        let error = cleanup_orphans(&root, &HashSet::new()).unwrap_err();
        assert!(error.contains("runner storage root must be a real directory"));
        assert!(target.is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn registry_read_errors_never_truncate_non_utf8_files() {
        let temp = TestDir::new("registry-invalid-utf8");
        let registry = temp.path().join("projects");
        let original = b"123:/srv/gitrun/runner-1\n\xff\n";
        std::fs::write(&registry, original).unwrap();

        assert!(append_registry(&registry, "456:/srv/gitrun/runner-2").is_err());
        assert_eq!(std::fs::read(&registry).unwrap(), original);
        assert!(remove_registry_entry(&registry, "123:").is_err());
        assert_eq!(std::fs::read(&registry).unwrap(), original);
    }

    #[test]
    fn btrfs_quota_status_parser_accepts_the_real_enabled_field() {
        assert!(btrfs_quotas_enabled("  Enabled: yes\n"));
        assert!(btrfs_quotas_enabled("Status: ON\n"));
        assert!(!btrfs_quotas_enabled("Enabled: no\n"));
        assert!(!btrfs_quotas_enabled("Rescan status: running\n"));
    }

    #[test]
    fn registry_append_is_idempotent_for_the_same_entry() {
        let temp = TestDir::new("registry-idempotent");
        let registry = temp.path().join("projects");

        append_registry(&registry, "123:/srv/gitrun/runner-1").unwrap();
        append_registry(&registry, "123:/srv/gitrun/runner-1").unwrap();

        assert_eq!(
            std::fs::read_to_string(registry).unwrap(),
            "123:/srv/gitrun/runner-1\n"
        );
    }

    #[test]
    fn registry_append_rejects_key_collisions_without_overwriting() {
        let temp = TestDir::new("registry-key-collision");
        let registry = temp.path().join("projects");
        std::fs::write(&registry, "123:/srv/gitrun/runner-1\n").unwrap();

        let error = append_registry(&registry, "123:/srv/gitrun/runner-2").unwrap_err();
        assert!(error.contains("registry collision"));
        assert_eq!(
            std::fs::read_to_string(registry).unwrap(),
            "123:/srv/gitrun/runner-1\n"
        );
    }

    #[test]
    fn registry_append_rejects_value_collisions_across_different_keys() {
        let temp = TestDir::new("registry-value-collision");
        let registry = temp.path().join("projid");
        std::fs::write(&registry, "gitrun-123:123\n").unwrap();

        let error = append_registry(&registry, "gitrun-456:123").unwrap_err();
        assert!(error.contains("value collision"));
        assert_eq!(
            std::fs::read_to_string(registry).unwrap(),
            "gitrun-123:123\n"
        );
    }

    #[test]
    fn registry_remove_deletes_only_entries_with_the_requested_prefix() {
        let temp = TestDir::new("registry-remove");
        let registry = temp.path().join("projects");
        std::fs::write(
            &registry,
            "123:/srv/gitrun/runner-1\n1234:/srv/gitrun/runner-2\n456:/srv/gitrun/runner-3\n",
        )
        .unwrap();

        remove_registry_entry(&registry, "123:").unwrap();

        assert_eq!(
            std::fs::read_to_string(registry).unwrap(),
            "1234:/srv/gitrun/runner-2\n456:/srv/gitrun/runner-3\n"
        );
    }

    #[test]
    fn cleanup_registered_does_not_create_a_missing_storage_root() {
        let temp = TestDir::new("missing-registered");
        let root = temp.path().join("missing-root");

        cleanup_registered(&root, "runner-1").unwrap();
        assert!(!root.exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn provision_rejects_invalid_name_and_size_before_creating_storage_root() {
        let temp = TestDir::new("invalid-provision");
        let root = temp.path().join("must-not-exist");

        assert!(provision(Backend::Btrfs, &root, "../escape", "1g").is_err());
        assert!(!root.exists());

        assert!(provision(Backend::Btrfs, &root, "runner-1", "0g").is_err());
        assert!(!root.exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn provision_rejects_a_regular_file_as_the_storage_root() {
        let temp = TestDir::new("provision-file-root");
        let root = temp.path().join("not-a-directory");
        std::fs::write(&root, b"preserve").unwrap();

        let error = provision(Backend::Btrfs, &root, "runner-1", "1g").unwrap_err();
        assert!(error.contains("runner storage root must be a real directory"));
        assert_eq!(std::fs::read(root).unwrap(), b"preserve");
    }

    #[cfg(unix)]
    #[test]
    fn provision_rejects_a_symlinked_storage_root() {
        use std::os::unix::fs::symlink;

        let temp = TestDir::new("provision-symlink-root");
        let target = temp.path().join("target");
        let root = temp.path().join("root-link");
        std::fs::create_dir(&target).unwrap();
        symlink(&target, &root).unwrap();

        let error = provision(Backend::Btrfs, &root, "runner-1", "1g").unwrap_err();
        assert!(error.contains("runner storage root must be a real directory"));
        assert!(target.is_dir());
    }

    #[test]
    fn cleanup_registered_rejects_invalid_names_even_when_root_is_missing() {
        let temp = TestDir::new("invalid-registered-name");
        let root = temp.path().join("missing-root");

        assert!(cleanup_registered(&root, "../escape").is_err());
        assert!(!root.exists());
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_registered_rejects_a_symlinked_storage_root() {
        use std::os::unix::fs::symlink;

        let temp = TestDir::new("registered-symlink-root");
        let target = temp.path().join("target");
        let root = temp.path().join("root-link");
        std::fs::create_dir(&target).unwrap();
        symlink(&target, &root).unwrap();

        let error = cleanup_registered(&root, "runner-1").unwrap_err();
        assert!(error.contains("runner storage root must be a real directory"));
        assert!(target.is_dir());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn runner_home_storage_backend_lifecycle_harness() {
        use std::{os::unix::fs::PermissionsExt, process::Command as ProcessCommand};
        const CHILD_FLAG: &str = "GITRUN_STORAGE_HARNESS_CHILD";
        if std::env::var_os(CHILD_FLAG).is_none() {
            let temp = TestDir::new("backend-harness-parent");
            let bin = temp.path().join("bin");
            std::fs::create_dir(&bin).unwrap();
            let script = bin.join("gitrun-fake-backend");
            std::fs::write(
                &script,
                r#"#!/bin/sh
cmd=$(basename "$0")
case "$cmd" in
  chown|chmod) exit 0 ;;
  findmnt)
    printf "%s %s\n" "$cmd" "$*" >> "$GITRUN_TEST_LOG"
    case " $* " in
      *" FSTYPE "*) printf '%s\n' "$GITRUN_TEST_FILESYSTEM" ;;
      *" TARGET "*) printf '%s\n' "$GITRUN_TEST_MOUNTPOINT" ;;
      *) exit 2 ;;
    esac ;;
  xfs_quota)
    printf "%s %s\n" "$cmd" "$*" >> "$GITRUN_TEST_LOG"
    case "$*" in
      *"state -p"*) printf 'Accounting: ON\nEnforcement: ON\n' ;;
      *"report -p -n -b"*)
        [ "$GITRUN_TEST_FAIL" = xfs-report ] && exit 41
        printf '#%s runner 0 %s\n' "$GITRUN_TEST_QGROUP_ID" "$GITRUN_TEST_HARD_KIB" ;;
      *) exit 0 ;;
    esac ;;
  btrfs)
    printf "%s %s\n" "$cmd" "$*" >> "$GITRUN_TEST_LOG"
    case "$1:$2" in
      quota:status) printf '  Enabled: yes\n' ;;
      quota:enable|quota:rescan) exit 0 ;;
      subvolume:create) mkdir -p "$3" ;;
      subvolume:delete) rm -rf -- "$3" ;;
      inspect-internal:rootid) printf '256\n' ;;
      qgroup:show)
        case " $* " in
          *" -r "*) printf '1/%s 0 0 %s\n' "$GITRUN_TEST_QGROUP_ID" "$GITRUN_TEST_BYTES" ;;
          *)
            case "$GITRUN_TEST_FAIL" in
              btrfs-collision|btrfs-orphaned-qgroup|btrfs-destroy)
                printf '1/%s 0 0 0\n' "$GITRUN_TEST_QGROUP_ID" ;;
            esac
            exit 0 ;;
        esac ;;
      qgroup:destroy) [ "$GITRUN_TEST_FAIL" = btrfs-destroy ] && exit 43; exit 0 ;;
      qgroup:limit) [ "$GITRUN_TEST_FAIL" = btrfs-limit ] && exit 42; exit 0 ;;
      *) exit 0 ;;
    esac ;;
  *) exit 127 ;;
esac
"#,
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            for name in ["findmnt", "chown", "chmod", "xfs_quota", "btrfs"] {
                std::os::unix::fs::symlink(&script, bin.join(name)).unwrap();
            }
            let qgroup = qgroup_id("runner-1").to_string();
            let child = ProcessCommand::new(std::env::current_exe().unwrap())
                .arg("runner_home_storage_backend_lifecycle_harness")
                .arg("--nocapture")
                .env(CHILD_FLAG, "1")
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env("GITRUN_TEST_QGROUP_ID", qgroup)
                .env("GITRUN_TEST_BYTES", "1048576")
                .env("GITRUN_TEST_HARD_KIB", "1024")
                .env("GITRUN_TEST_LOG", temp.path().join("commands.log"))
                .env("GITRUN_TEST_MOUNTPOINT", temp.path())
                .env("GITRUN_XFS_PROJECTS_FILE", temp.path().join("etc-projects"))
                .env("GITRUN_XFS_PROJID_FILE", temp.path().join("etc-projid"))
                .env(
                    "GITRUN_XFS_REGISTRY_LOCK",
                    temp.path().join("registry.lock"),
                )
                .env("GITRUN_HARNESS_ROOT", temp.path())
                .status()
                .unwrap();
            assert!(
                child.success(),
                "isolated runner-home backend harness failed"
            );
            return;
        }

        let harness_root = PathBuf::from(std::env::var_os("GITRUN_HARNESS_ROOT").unwrap());
        let xfs_root = harness_root.join("xfs-root");
        std::fs::create_dir(&xfs_root).unwrap();
        std::env::set_var("GITRUN_TEST_FILESYSTEM", "xfs");
        std::env::remove_var("GITRUN_TEST_FAIL");
        let xfs_home = provision(Backend::Xfs, &xfs_root, "runner-1", "1m").unwrap();
        assert!(xfs_home.is_dir());
        let command_log = std::fs::read_to_string(harness_root.join("commands.log")).unwrap();
        assert!(command_log.contains("-D"));
        assert!(command_log.contains("-P"));
        let projects_path = std::env::var_os("GITRUN_XFS_PROJECTS_FILE").unwrap();
        let projid_path = std::env::var_os("GITRUN_XFS_PROJID_FILE").unwrap();
        assert!(std::fs::read_to_string(&projects_path)
            .unwrap()
            .contains(xfs_home.to_str().unwrap()));
        assert!(std::fs::read_to_string(&projid_path)
            .unwrap()
            .contains(&format!("gitrun-{}:", qgroup_id("runner-1"))));
        cleanup(Backend::Xfs, &xfs_home).unwrap();
        assert!(!xfs_home.exists());
        assert!(!std::fs::read_to_string(&projects_path)
            .unwrap()
            .contains(xfs_home.to_str().unwrap()));
        assert!(!std::fs::read_to_string(&projid_path)
            .unwrap()
            .contains(&format!("gitrun-{}:", qgroup_id("runner-1"))));

        let btrfs_root = harness_root.join("btrfs-root");
        std::fs::create_dir(&btrfs_root).unwrap();
        std::env::set_var("GITRUN_TEST_FILESYSTEM", "btrfs");
        let btrfs_home = provision(Backend::Btrfs, &btrfs_root, "runner-1", "1m").unwrap();
        assert!(btrfs_home.is_dir());
        std::env::set_var("GITRUN_TEST_FAIL", "btrfs-orphaned-qgroup");
        cleanup(Backend::Btrfs, &btrfs_home).unwrap();
        assert!(!btrfs_home.exists());
        std::env::remove_var("GITRUN_TEST_FAIL");

        let xfs_metadata_root = harness_root.join("xfs-metadata-only");
        std::fs::create_dir(&xfs_metadata_root).unwrap();
        std::env::set_var("GITRUN_TEST_FILESYSTEM", "xfs");
        let project_id = qgroup_id("runner-1");
        std::fs::write(
            &projects_path,
            format!(
                "{project_id}:{}\n",
                xfs_metadata_root.join("runner-1").display()
            ),
        )
        .unwrap();
        std::fs::write(&projid_path, format!("gitrun-{project_id}:{project_id}\n")).unwrap();
        let removed = cleanup_orphans(&xfs_metadata_root, &HashSet::new()).unwrap();
        assert_eq!(removed, 1);
        assert!(std::fs::read_to_string(&projects_path).unwrap().is_empty());
        assert!(std::fs::read_to_string(&projid_path).unwrap().is_empty());

        let btrfs_metadata_root = harness_root.join("btrfs-metadata-only");
        std::fs::create_dir(&btrfs_metadata_root).unwrap();
        std::env::set_var("GITRUN_TEST_FILESYSTEM", "btrfs");
        append_registry(
            &btrfs_qgroup_registry_path(&btrfs_metadata_root),
            &btrfs_qgroup_registry_entry("runner-1"),
        )
        .unwrap();
        std::env::set_var("GITRUN_TEST_FAIL", "btrfs-destroy");
        assert!(cleanup_orphans(&btrfs_metadata_root, &HashSet::new()).is_err());
        assert!(
            read_registry(&btrfs_qgroup_registry_path(&btrfs_metadata_root))
                .unwrap()
                .contains("runner-1")
        );
        std::env::set_var("GITRUN_TEST_FAIL", "btrfs-orphaned-qgroup");
        let removed = cleanup_orphans(&btrfs_metadata_root, &HashSet::new()).unwrap();
        assert_eq!(removed, 1);
        assert!(
            read_registry(&btrfs_qgroup_registry_path(&btrfs_metadata_root))
                .unwrap()
                .is_empty()
        );
        std::env::remove_var("GITRUN_TEST_FAIL");

        let rollback_root = harness_root.join("rollback-root");
        std::fs::create_dir(&rollback_root).unwrap();
        let rollback_log_start =
            std::fs::read_to_string(std::env::var_os("GITRUN_TEST_LOG").unwrap())
                .unwrap()
                .len();
        std::env::set_var("GITRUN_TEST_FAIL", "btrfs-limit");
        assert!(provision(Backend::Btrfs, &rollback_root, "runner-1", "1m").is_err());
        assert!(!rollback_root.join("runner-1").exists());
        let rollback_log =
            std::fs::read_to_string(std::env::var_os("GITRUN_TEST_LOG").unwrap()).unwrap();
        let rollback_log = &rollback_log[rollback_log_start..];
        let expected_btrfs_path = rollback_root.join("runner-1");
        let expected_btrfs_path = expected_btrfs_path.to_str().unwrap();
        assert!(rollback_log.lines().any(|line| {
            line.contains("btrfs subvolume delete") && line.contains(expected_btrfs_path)
        }));
        let expected_qgroup = format!("1/{}", qgroup_id("runner-1"));
        assert!(rollback_log.lines().any(|line| {
            line.contains("btrfs qgroup destroy") && line.contains(&expected_qgroup)
        }));
        std::env::remove_var("GITRUN_TEST_FAIL");

        let collision_root = harness_root.join("collision-root");
        std::fs::create_dir(&collision_root).unwrap();
        std::env::set_var("GITRUN_TEST_FAIL", "btrfs-collision");
        assert!(provision(Backend::Btrfs, &collision_root, "runner-1", "1m").is_err());
        let collision_log =
            std::fs::read_to_string(std::env::var_os("GITRUN_TEST_LOG").unwrap()).unwrap();
        let collision_attempt = collision_log
            .rsplit("btrfs subvolume create")
            .next()
            .unwrap();
        assert!(!collision_attempt.contains("btrfs qgroup destroy"));
        assert!(!collision_root.join("runner-1").exists());
        assert!(read_registry(&btrfs_qgroup_registry_path(&collision_root))
            .unwrap()
            .is_empty());

        let foreign_qgroup_root = harness_root.join("foreign-qgroup-root");
        std::fs::create_dir(&foreign_qgroup_root).unwrap();
        let foreign_home = foreign_qgroup_root.join("runner-1");
        std::fs::create_dir(&foreign_home).unwrap();
        let foreign_log_before =
            std::fs::read_to_string(std::env::var_os("GITRUN_TEST_LOG").unwrap())
                .unwrap()
                .len();
        assert!(cleanup(Backend::Btrfs, &foreign_home).is_err());
        assert!(foreign_home.exists());
        let foreign_log =
            std::fs::read_to_string(std::env::var_os("GITRUN_TEST_LOG").unwrap()).unwrap();
        assert!(
            !foreign_log[foreign_log_before..].contains("btrfs qgroup destroy"),
            "cleanup must preserve an unregistered qgroup"
        );
        std::env::remove_var("GITRUN_TEST_FAIL");

        let xfs_rollback_root = harness_root.join("xfs-rollback-root");
        std::fs::create_dir(&xfs_rollback_root).unwrap();
        let xfs_rollback_log_start =
            std::fs::read_to_string(std::env::var_os("GITRUN_TEST_LOG").unwrap())
                .unwrap()
                .len();
        std::env::set_var("GITRUN_TEST_FILESYSTEM", "xfs");
        std::env::set_var("GITRUN_TEST_FAIL", "xfs-report");
        assert!(provision(Backend::Xfs, &xfs_rollback_root, "runner-1", "1m").is_err());
        assert!(!xfs_rollback_root.join("runner-1").exists());
        assert!(!std::fs::read_to_string(&projects_path)
            .unwrap()
            .contains(xfs_rollback_root.to_str().unwrap()));
        assert!(!std::fs::read_to_string(&projid_path)
            .unwrap()
            .contains(&format!("gitrun-{}:", qgroup_id("runner-1"))));
        let rollback_log =
            std::fs::read_to_string(std::env::var_os("GITRUN_TEST_LOG").unwrap()).unwrap();
        let rollback_log = &rollback_log[xfs_rollback_log_start..];
        let expected_project = format!("project -C gitrun-{}", qgroup_id("runner-1"));
        let expected_xfs_path = xfs_rollback_root.join("runner-1");
        let expected_xfs_path = expected_xfs_path.to_str().unwrap();
        assert!(rollback_log
            .lines()
            .any(|line| { line.contains(&expected_project) && line.contains(expected_xfs_path) }));
        std::env::remove_var("GITRUN_TEST_FAIL");

        let orphan_root = harness_root.join("orphan-root");
        std::fs::create_dir(&orphan_root).unwrap();
        std::fs::create_dir(orphan_root.join("runner-live")).unwrap();
        std::fs::create_dir(orphan_root.join("runner-orphan")).unwrap();
        std::env::set_var("GITRUN_TEST_FILESYSTEM", "btrfs");
        let removed =
            cleanup_orphans(&orphan_root, &HashSet::from(["runner-live".to_owned()])).unwrap();
        assert_eq!(removed, 1);
        assert!(orphan_root.join("runner-live").is_dir());
        assert!(!orphan_root.join("runner-orphan").exists());
    }
}
