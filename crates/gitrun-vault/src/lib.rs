//! GitVault: encrypted-at-rest secret storage, shared across GitRun runner
//! containers via the same mount point as the package-manager cache
//! (`shared_cache_volume` in `gitrun-core::Config`).
//!
//! Threat model this addresses: today, secrets an operator wants available
//! to CI jobs (API keys, deploy credentials) have no first-class place to
//! live in GitRun — they'd end up as plaintext environment variables baked
//! into the runner container spec, visible via `docker inspect` to anyone
//! with Docker socket access (see `docs/SECURITY_MODEL.md`). GitVault gives
//! them an encrypted-at-rest home instead: secrets are stored as
//! AES-256-GCM ciphertext on disk, and only decrypted in memory when a
//! runner actually requests one by name.
//!
//! Scoping (reworked from an earlier `<repo>__NAME` / `global__NAME` naming
//! convention to an explicit `Scope` field): a secret belongs to exactly one
//! of three scopes —
//! - `Scope::Global`: injected into every repo's runners.
//! - `Scope::Group(name)`: injected into runners for any repo that lists
//!   `name` among its GitVault groups (see `gitrun_core::Config` — groups
//!   are how an operator says "these repos share the same deploy key"
//!   without duplicating the secret per repo or falling back to Global for
//!   everything).
//! - `Scope::Repo(repo)`: injected only into that one repo's runners.
//!
//! This is a first-match-most-specific model when resolving for a repo:
//! repo-scoped secrets, then group-scoped (for every group that repo is a
//! member of), then global — see `resolve_for_repo`. A name collision across
//! scopes (e.g. a repo-scoped `API_KEY` and a global `API_KEY`) resolves to
//! the more specific one; this is deliberate (repo-specific overrides should
//! win) and is exercised by a test.
//!
//! What this does *not* solve on its own: anyone with Docker socket access
//! (see `docs/SECURITY_MODEL.md`) can still start a container that mounts
//! the vault's storage path and, if it also has the master key, decrypt
//! everything. Encryption-at-rest protects against disk theft, backup
//! leakage, and casual inspection of the storage file — not against a
//! fully compromised host, which no software-only secret store can prevent.
//!
//! Master key handling: a 32-byte key generated once and stored at
//! `<vault_dir>/master.key` with 0600 permissions — same treatment
//! `gitrun-setup` already gives `gitrun.env`. Losing this file makes every
//! stored secret permanently unrecoverable by design (there is no
//! backdoor); back it up if the vault holds anything that isn't otherwise
//! recoverable.

#[allow(unused_imports)]
use vstd::prelude::*;

#[cfg(not(any(kani, verus)))]
use aes_gcm::aead::{Aead, KeyInit, Payload};
#[cfg(not(any(kani, verus)))]
use aes_gcm::{Aes256Gcm, Nonce};
#[cfg(not(any(kani, verus)))]
use rand::{rngs::SysRng, TryRng};
#[cfg(not(any(kani, verus)))]
use serde::{Deserialize, Serialize};
#[cfg(not(any(kani, verus)))]
use std::collections::HashMap;
#[cfg(not(any(kani, verus)))]
use std::fs;
#[cfg(not(any(kani, verus)))]
use std::mem::MaybeUninit;
#[cfg(not(any(kani, verus)))]
use std::path::{Path, PathBuf};
#[cfg(not(any(kani, verus)))]
use thiserror::Error;

/// Where a secret applies. See the module docs for the resolution order
/// (`resolve_for_repo`) when a repo could match more than one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[cfg(not(any(kani, verus)))]
pub enum Scope {
    Global,
    Group(String),
    Repo(String),
}

#[cfg(not(any(kani, verus)))]
impl Scope {
    /// Deterministic sort key used to pick the most specific match when a
    /// repo has secrets available from more than one scope: higher number
    /// wins. Repo-specific overrides group, which overrides global.
    fn specificity(&self) -> u8 {
        match self {
            Scope::Global => 0,
            Scope::Group(_) => 1,
            Scope::Repo(_) => 2,
        }
    }
}

#[derive(Debug, Error)]
#[cfg(not(any(kani, verus)))]
pub enum VaultError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("vault storage file is corrupt or tampered with: {0}")]
    Decode(#[from] serde_json::Error),
    #[error("vault index is inconsistent: {0}")]
    CorruptIndex(String),
    #[error("unsafe vault filesystem path: {0}")]
    UnsafePath(String),
    #[error("vault data was replaced but directory durability could not be confirmed: {0}")]
    DurabilityUncertain(String),
    #[error("secret '{0}' not found")]
    NotFound(String),
    #[error("encryption failed for secret '{0}'")]
    EncryptionFailed(String),
    #[error(
        "decryption failed for secret '{0}' — wrong master key or corrupted/tampered ciphertext"
    )]
    DecryptionFailed(String),
    #[error("master key file is the wrong size (expected 32 bytes, got {0})")]
    InvalidMasterKey(usize),
    #[error("secret name must not be empty")]
    EmptyName,
    #[error("secret value contains NUL and cannot be injected into a process environment")]
    InvalidValue,
    #[error("secret identifier contains a reserved control character")]
    InvalidIdentifier,
    #[error("cryptographic randomness unavailable: {0}")]
    Randomness(#[from] rand::rngs::SysError),
}

#[cfg(not(any(kani, verus)))]
pub type Result<T> = std::result::Result<T, VaultError>;

/// Gate for reporting security-relevant vault events to an external
/// observer — designed for GSR (not yet implemented) to plug into once it
/// exists, without GitVault needing to depend on GSR directly. A no-op
/// default means GitVault works standalone today; wiring in a real sink
/// later is additive.
#[cfg(not(any(kani, verus)))]
pub trait VaultEventSink: Send + Sync {
    /// Called when a stored secret fails to decrypt for reasons other than
    /// a simple missing entry — i.e. wrong master key or, more seriously,
    /// tampered ciphertext (AES-GCM's authentication tag check failing).
    /// This is exactly the kind of signal GSR's hardening layer should see:
    /// it can mean an attacker modified the vault's storage file on disk.
    fn on_decryption_failure(&self, secret_name: &str) {
        let _ = secret_name;
    }

    /// Called when the OS cryptographic random source fails while generating
    /// material required for vault encryption. This is a security-critical
    /// condition: the operation must fail rather than fall back to weaker
    /// randomness.
    fn on_randomness_failure(&self, operation: &str) {
        let _ = operation;
    }

    fn on_secret_read(&self, secret_name: &str, scope: &Scope) {
        let _ = (secret_name, scope);
    }

    fn on_secret_write(&self, secret_name: &str, scope: &Scope) {
        let _ = (secret_name, scope);
    }

    fn on_secret_delete(&self, secret_name: &str, scope: &Scope) {
        let _ = (secret_name, scope);
    }
}

/// Default sink used when no observer is configured: does nothing. Kept
/// explicit (rather than `Option<Box<dyn VaultEventSink>>` everywhere) so
/// `Vault::open` doesn't need an `Option` check on every operation.
#[cfg(not(any(kani, verus)))]
pub struct NoopEventSink;
#[cfg(not(any(kani, verus)))]
impl VaultEventSink for NoopEventSink {}

#[cfg(not(any(kani, verus)))]
const MASTER_KEY_FILE: &str = "master.key";
#[cfg(not(any(kani, verus)))]
const SECRETS_FILE: &str = "secrets.json";
#[cfg(not(any(kani, verus)))]
const TRANSACTION_LOCK_FILE: &str = ".vault-transaction.lock";
#[cfg(not(any(kani, verus)))]
const NONCE_LEN: usize = 12;
#[cfg(not(any(kani, verus)))]
const DATA_KEY_CONTEXT: &[u8] = b"GitRun/GitVault/data-key/v1";
#[cfg(not(any(kani, verus)))]
const DERIVED_KEY_VERSION_WITHOUT_AAD: u8 = 1;
#[cfg(not(any(kani, verus)))]
const DATA_KEY_VERSION: u8 = 2;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg(not(any(kani, verus)))]
struct StoredSecret {
    /// Base64-encoded nonce, unique per encryption — AES-GCM security
    /// depends entirely on never reusing a nonce with the same key, so this
    /// is generated fresh (via OS RNG) every time a secret is written, even
    /// when overwriting an existing name.
    nonce: String,
    /// Base64-encoded ciphertext (includes the GCM authentication tag).
    ciphertext: String,
    /// Unix seconds when this secret was last written, surfaced to callers
    /// (e.g. the dashboard) without requiring decryption.
    updated_at: u64,
    /// Where this secret applies. Defaults to `Global` when deserializing
    /// records written before scopes existed, so upgrading GitVault doesn't
    /// silently orphan or misfile previously-stored secrets — they keep
    /// behaving exactly as before (available to every repo).
    #[serde(default = "Scope::default_for_migration")]
    scope: Scope,
    /// 0 is the legacy master-key format; 1 uses the derived data key but
    /// does not authenticate metadata; 2 binds both secret name and scope as
    /// AES-GCM associated data. New writes always use version 2.
    #[serde(default)]
    key_version: u8,
}

#[cfg(not(any(kani, verus)))]
impl Scope {
    fn default_for_migration() -> Self {
        Scope::Global
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[cfg(not(any(kani, verus)))]
struct VaultFile {
    #[serde(default)]
    secrets: HashMap<String, StoredSecret>,
}

#[cfg(not(any(kani, verus)))]
pub struct Vault {
    dir: PathBuf,
    cipher: Aes256Gcm,
    /// Legacy master-key cipher retained only for decrypting pre-hierarchy
    /// records. New writes never use it.
    legacy_cipher: Aes256Gcm,
    data: VaultFile,
    events: Box<dyn VaultEventSink>,
}

#[cfg(not(any(kani, verus)))]
struct VaultTransactionLock {
    file: fs::File,
}

#[cfg(all(not(any(kani, verus)), unix))]
impl VaultTransactionLock {
    fn acquire(dir: &Path) -> Result<Self> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

        let directory_metadata = fs::symlink_metadata(dir)?;
        if directory_metadata.file_type().is_symlink() || !directory_metadata.is_dir() {
            return Err(VaultError::UnsafePath(
                "vault transaction directory must be a real directory".into(),
            ));
        }
        let path = dir.join(TRANSACTION_LOCK_FILE);
        match fs::symlink_metadata(&path) {
            Ok(metadata)
                if metadata.file_type().is_symlink()
                    || !metadata.is_file()
                    || metadata.nlink() != 1 =>
            {
                return Err(VaultError::UnsafePath(
                    "vault transaction lock must be a regular, single-link file".into(),
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(VaultError::UnsafePath(
                "vault transaction lock is not a regular, single-link file".into(),
            ));
        }
        // Root may create the lock before a desktop-user-owned vault is
        // reopened by that user. Keep the lock inode owned by the vault
        // directory owner so subsequent non-root transactions can reopen it.
        if metadata.uid() != directory_metadata.uid()
            && (unsafe { libc::geteuid() } != 0
                || unsafe {
                    libc::fchown(
                        file.as_raw_fd(),
                        directory_metadata.uid(),
                        directory_metadata.gid(),
                    )
                } != 0)
        {
            return Err(VaultError::UnsafePath(
                "vault transaction lock is not owned by the vault directory owner".into(),
            ));
        }
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        let metadata = file.metadata()?;
        if metadata.uid() != directory_metadata.uid()
            || metadata.mode() & 0o077 != 0
            || metadata.nlink() != 1
        {
            return Err(VaultError::UnsafePath(
                "vault transaction lock ownership or permissions are unsafe".into(),
            ));
        }
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(Self { file })
    }
}

#[cfg(all(not(any(kani, verus)), not(unix)))]
impl VaultTransactionLock {
    fn acquire(_dir: &Path) -> Result<Self> {
        Err(VaultError::UnsafePath(
            "cross-process vault transactions are unsupported on this platform".into(),
        ))
    }
}

#[cfg(not(any(kani, verus)))]
impl Drop for VaultTransactionLock {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let _ = unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
        }
    }
}

#[cfg(not(any(kani, verus)))]
fn read_vault_data(dir: &Path) -> Result<VaultFile> {
    let path = dir.join(SECRETS_FILE);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => Err(
            VaultError::UnsafePath("secrets.json must be a regular, non-symlink file".into()),
        ),
        Ok(_) => {
            let raw = read_private_vault_file(&path, "secrets.json")?;
            Ok(serde_json::from_str(&raw)?)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(VaultFile::default()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(not(any(kani, verus)))]
impl Vault {
    /// Opens (or initializes) a vault at `dir`, generating a new master key
    /// on first use. `dir` should be a path only GitRun's own processes can
    /// read — same trust boundary as `gitrun.env`. Uses a no-op event sink;
    /// use `open_with_sink` to observe decryption failures (e.g. from GSR).
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self> {
        Self::open_with_sink(dir, Box::new(NoopEventSink))
    }

    pub fn open_with_sink(
        dir: impl Into<PathBuf>,
        events: Box<dyn VaultEventSink>,
    ) -> Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        secure_vault_directory(&dir)?;
        let transaction = VaultTransactionLock::acquire(&dir)?;
        let mut randomness_failure = None;
        let key_result = load_or_create_master_key(&dir, &mut randomness_failure);
        let key_bytes = match key_result {
            Ok(key_bytes) => key_bytes,
            Err(error) => {
                drop(transaction);
                if let Some(operation) = randomness_failure {
                    events.on_randomness_failure(operation);
                }
                return Err(error);
            }
        };
        let legacy_cipher = Aes256Gcm::new_from_slice(&key_bytes)
            .map_err(|_| VaultError::InvalidMasterKey(key_bytes.len()))?;
        let data_key = derive_data_key(&key_bytes);
        let cipher = Aes256Gcm::new_from_slice(&data_key)
            .map_err(|_| VaultError::InvalidMasterKey(data_key.len()))?;

        let data = read_vault_data(&dir)?;
        drop(transaction);

        Ok(Self {
            dir,
            cipher,
            legacy_cipher,
            data,
            events,
        })
    }

    /// Encrypts and stores `value` under `name` with `Scope::Global`,
    /// overwriting any existing secret with the same name in that scope.
    /// Kept for compatibility with callers written before scopes existed;
    /// prefer `set_scoped` for anything new.
    pub fn set(&mut self, name: &str, value: &str) -> Result<()> {
        self.set_scoped(name, value, Scope::Global)
    }

    /// Encrypts and stores `value` under `name` within `scope`, overwriting
    /// any existing secret with the same (name, scope) pair — the same name
    /// can exist independently in different scopes (e.g. a repo-scoped
    /// `API_KEY` that overrides a global one of the same name for that repo
    /// only; see `resolve_for_repo`). Persists immediately (no separate
    /// "save" step) so a crash right after `set_scoped` can't silently lose
    /// the write — same reasoning as the atomic-write pattern used elsewhere
    /// in GitRun.
    pub fn set_scoped(&mut self, name: &str, value: &str, scope: Scope) -> Result<()> {
        validate_name(name)?;
        validate_scope(&scope)?;
        if value.contains('\0') {
            return Err(VaultError::InvalidValue);
        }
        let mut nonce_bytes = [0u8; NONCE_LEN];
        let mut rng = SysRng;
        if let Err(error) = rng.try_fill_bytes(&mut nonce_bytes) {
            self.events
                .on_randomness_failure("generating an AES-GCM nonce");
            return Err(VaultError::from(error));
        }
        let nonce = Nonce::try_from(nonce_bytes.as_slice())
            .map_err(|_| VaultError::EncryptionFailed(name.to_owned()))?;

        let aad = secret_associated_data(name, &scope);
        let ciphertext = self
            .cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: value.as_bytes(),
                    aad: &aad,
                },
            )
            // aes-gcm encryption failures are not caused by operator-provided
            // secret content; still report them with the correct operation.
            .map_err(|_| VaultError::EncryptionFailed(name.to_owned()))?;

        let _transaction = VaultTransactionLock::acquire(&self.dir)?;
        self.data = read_vault_data(&self.dir)?;
        let key = storage_key(name, &scope);
        let replacement = StoredSecret {
            nonce: base64_encode(&nonce_bytes),
            ciphertext: base64_encode(&ciphertext),
            updated_at: now(),
            scope: scope.clone(),
            key_version: DATA_KEY_VERSION,
        };
        let previous = self.data.secrets.insert(key.clone(), replacement);
        if let Err(error) = self.persist() {
            // A post-rename directory-sync failure means the new file is
            // already visible. Keep memory aligned with that committed state.
            if !matches!(&error, VaultError::DurabilityUncertain(_)) {
                match previous {
                    Some(previous) => {
                        self.data.secrets.insert(key, previous);
                    }
                    None => {
                        self.data.secrets.remove(&key);
                    }
                }
            }
            return Err(error);
        }
        drop(_transaction);
        self.events.on_secret_write(name, &scope);
        Ok(())
    }

    /// Decrypts and returns the secret stored under `name` in `Scope::Global`.
    /// Kept for compatibility with callers written before scopes existed;
    /// prefer `get_scoped` for anything new.
    pub fn get(&self, name: &str) -> Result<String> {
        self.get_scoped(name, &Scope::Global)
    }

    /// Decrypts and returns the secret stored under `name` within `scope`.
    pub fn get_scoped(&self, name: &str, scope: &Scope) -> Result<String> {
        let key = storage_key(name, scope);
        let entry = self
            .data
            .secrets
            .get(&key)
            .ok_or_else(|| VaultError::NotFound(name.to_owned()))?;
        self.decrypt_entry(name, entry)
    }

    fn decrypt_entry(&self, name: &str, entry: &StoredSecret) -> Result<String> {
        let nonce_bytes = base64_decode(&entry.nonce).ok_or_else(|| {
            self.events.on_decryption_failure(name);
            VaultError::DecryptionFailed(name.to_owned())
        })?;
        if nonce_bytes.len() != NONCE_LEN {
            self.events.on_decryption_failure(name);
            return Err(VaultError::DecryptionFailed(name.to_owned()));
        }

        let ciphertext = base64_decode(&entry.ciphertext).ok_or_else(|| {
            self.events.on_decryption_failure(name);
            VaultError::DecryptionFailed(name.to_owned())
        })?;
        let nonce = Nonce::try_from(nonce_bytes.as_slice()).map_err(|_| {
            self.events.on_decryption_failure(name);
            VaultError::DecryptionFailed(name.to_owned())
        })?;
        let plaintext = match entry.key_version {
            DATA_KEY_VERSION => {
                let aad = secret_associated_data(name, &entry.scope);
                self.cipher.decrypt(
                    &nonce,
                    Payload {
                        msg: ciphertext.as_slice(),
                        aad: &aad,
                    },
                )
            }
            DERIVED_KEY_VERSION_WITHOUT_AAD => {
                // Compatibility for records written before scope/name metadata
                // was authenticated. A successful read does not retroactively
                // prove their metadata was never modified; rewriting the secret
                // stores it in the authenticated v2 format.
                self.cipher.decrypt(&nonce, ciphertext.as_slice())
            }
            0 => self.legacy_cipher.decrypt(&nonce, ciphertext.as_slice()),
            _ => Err(aes_gcm::Error),
        }
        .map_err(|_| {
            self.events.on_decryption_failure(name);
            VaultError::DecryptionFailed(name.to_owned())
        })?;

        let value = String::from_utf8(plaintext).map_err(|_| {
            self.events.on_decryption_failure(name);
            VaultError::DecryptionFailed(name.to_owned())
        })?;
        // Unix process environments cannot represent NUL bytes. Reject legacy
        // or externally modified records before callers pass them to Command::env.
        if value.contains('\0') {
            return Err(VaultError::InvalidValue);
        }
        self.events.on_secret_read(name, &entry.scope);
        Ok(value)
    }

    pub fn delete(&mut self, name: &str) -> Result<()> {
        self.delete_scoped(name, &Scope::Global)
    }

    pub fn delete_scoped(&mut self, name: &str, scope: &Scope) -> Result<()> {
        let _transaction = VaultTransactionLock::acquire(&self.dir)?;
        self.data = read_vault_data(&self.dir)?;
        let key = storage_key(name, scope);
        let removed = self
            .data
            .secrets
            .remove(&key)
            .ok_or_else(|| VaultError::NotFound(name.to_owned()))?;
        if let Err(error) = self.persist() {
            // See set_scoped: after atomic rename, retain the new in-memory
            // state even if the directory fsync reports uncertain durability.
            if !matches!(&error, VaultError::DurabilityUncertain(_)) {
                self.data.secrets.insert(key, removed);
            }
            return Err(error);
        }
        drop(_transaction);
        self.events.on_secret_delete(name, scope);
        Ok(())
    }

    /// Lists every secret's name, scope, and last-updated time, without
    /// decrypting anything — safe to call for a dashboard listing view.
    pub fn list(&self) -> Vec<(String, Scope, u64)> {
        let mut entries: Vec<_> = self
            .data
            .secrets
            .iter()
            .map(|(key, secret)| {
                (
                    name_part_of_key(key),
                    secret.scope.clone(),
                    secret.updated_at,
                )
            })
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries
    }

    /// Lists only secrets within a specific scope — e.g. everything scoped
    /// to one repo, for a per-repo dashboard view.
    pub fn list_in_scope(&self, scope: &Scope) -> Vec<(String, u64)> {
        let mut entries: Vec<_> = self
            .data
            .secrets
            .iter()
            .filter(|(_, secret)| &secret.scope == scope)
            .map(|(key, secret)| (name_part_of_key(key), secret.updated_at))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries
    }

    pub fn contains(&self, name: &str, scope: &Scope) -> bool {
        self.data.secrets.contains_key(&storage_key(name, scope))
    }

    /// Resolves one secret using the same repo > group > global
    /// precedence as resolve_for_repo, without decrypting unrelated entries.
    pub fn get_effective_for_repo(
        &self,
        name: &str,
        repo: &str,
        groups: &[String],
    ) -> Result<String> {
        validate_name(name)?;
        let mut selected: Option<(&Scope, &StoredSecret)> = None;

        for (key, secret) in &self.data.secrets {
            if name_part_of_key(key) != name {
                continue;
            }
            let applies = match &secret.scope {
                Scope::Global => true,
                Scope::Group(group) => groups.iter().any(|owned| owned == group),
                Scope::Repo(owner_repo) => owner_repo == repo,
            };
            if !applies {
                continue;
            }
            if selected
                .as_ref()
                .is_none_or(|(scope, _)| secret.scope.specificity() > scope.specificity())
            {
                selected = Some((&secret.scope, secret));
            }
        }

        let (_, entry) = selected.ok_or_else(|| VaultError::NotFound(name.to_owned()))?;
        self.decrypt_entry(name, entry)
    }

    /// Reports whether a secret name is available to a repository without
    /// decrypting unrelated secrets.
    pub fn effective_contains_for_repo(
        &self,
        name: &str,
        repo: &str,
        groups: &[String],
    ) -> Result<bool> {
        match self.get_effective_for_repo(name, repo, groups) {
            Ok(_) => Ok(true),
            Err(VaultError::NotFound(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }
    /// Resolves every secret a given repo's runners should receive,
    /// decrypted and ready to inject as environment variables — the
    /// counterpart to the old `main.rs::vault_env_for_repo` naming-prefix
    /// scan, now scope-aware. `groups` is the list of GitVault group names
    /// this repo belongs to (from `gitrun_core::Config`); order doesn't
    /// matter, all matching groups are included.
    ///
    /// Resolution order when the same secret *name* exists in more than one
    /// applicable scope: repo-scoped wins over group-scoped, which wins over
    /// global (see `Scope::specificity`). This means an operator can set a
    /// global default and override it for one specific repo without
    /// deleting or renaming anything.
    pub fn resolve_for_repo(&self, repo: &str, groups: &[String]) -> Result<Vec<(String, String)>> {
        // Iterate (key, secret) pairs — not just secret values — because the
        // original secret name is encoded in the storage key, not
        // recoverable from `Scope` alone (multiple scopes can share a name).
        let mut best: HashMap<String, (&Scope, &str)> = HashMap::new();
        for (key, secret) in &self.data.secrets {
            let applies = match &secret.scope {
                Scope::Global => true,
                Scope::Group(g) => groups.iter().any(|owned| owned == g),
                Scope::Repo(r) => r == repo,
            };
            if !applies {
                continue;
            }
            let name = name_part_of_key(key);
            match best.get(&name) {
                Some((existing_scope, _))
                    if existing_scope.specificity() >= secret.scope.specificity() => {}
                _ => {
                    best.insert(name, (&secret.scope, key.as_str()));
                }
            }
        }

        let mut resolved = Vec::with_capacity(best.len());
        for (name, (_scope, key)) in best {
            let entry = self
                .data
                .secrets
                .get(key)
                .ok_or_else(|| VaultError::CorruptIndex(name.clone()))?;
            // A selected secret that cannot be decrypted must fail the entire
            // resolution. Returning a partial environment could start CI with
            // silently missing credentials and hide vault tampering.
            let value = self.decrypt_entry(&name, entry)?;
            resolved.push((name, value));
        }
        resolved.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(resolved)
    }

    fn persist(&self) -> Result<()> {
        let path = self.dir.join(SECRETS_FILE);
        let tmp = self.dir.join(format!(
            ".{SECRETS_FILE}.tmp.{}.{}",
            std::process::id(),
            TEMP_FILE_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        if let Err(error) = write_secret_file(&tmp, &self.data) {
            let _ = fs::remove_file(&tmp);
            return Err(error);
        }
        if let Err(error) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(error.into());
        }
        sync_parent_dir(&self.dir)
            .map_err(|error| VaultError::DurabilityUncertain(error.to_string()))
    }
}

/// Bind security-sensitive metadata to the ciphertext authentication tag.
/// Otherwise an editor of secrets.json could change a record's scope while
/// leaving the AES-GCM ciphertext untouched, potentially broadening visibility.
#[cfg(not(any(kani, verus)))]
fn secret_associated_data(name: &str, scope: &Scope) -> Vec<u8> {
    const DOMAIN: &[u8] = b"GitRun/GitVault/secret-aad/v2\0";
    let (scope_tag, scope_value): (u8, &str) = match scope {
        Scope::Global => (0, ""),
        Scope::Group(group) => (1, group.as_str()),
        Scope::Repo(repository) => (2, repository.as_str()),
    };
    let name_bytes = name.as_bytes();
    let scope_bytes = scope_value.as_bytes();
    let mut aad =
        Vec::with_capacity(DOMAIN.len() + 1 + 8 + name_bytes.len() + 8 + scope_bytes.len());
    aad.extend_from_slice(DOMAIN);
    aad.push(scope_tag);
    aad.extend_from_slice(&(name_bytes.len() as u64).to_be_bytes());
    aad.extend_from_slice(name_bytes);
    aad.extend_from_slice(&(scope_bytes.len() as u64).to_be_bytes());
    aad.extend_from_slice(scope_bytes);
    aad
}

#[cfg_attr(verus, verus_verify(dual_spec, open))]
#[cfg_attr(verus, verus_spec(returns codepoint != 0 && codepoint != 1 && codepoint != 61))]
pub fn secret_name_codepoint_is_allowed(codepoint: u32) -> bool {
    codepoint != 0 && codepoint != 1 && codepoint != 61
}

#[cfg_attr(verus, verus_verify(dual_spec, open))]
#[cfg_attr(verus, verus_spec(returns codepoint != 1))]
pub fn scope_component_codepoint_is_allowed(codepoint: u32) -> bool {
    codepoint != 1
}

#[cfg(not(any(kani, verus)))]
fn validate_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(VaultError::EmptyName);
    }
    if name
        .chars()
        .any(|character| !secret_name_codepoint_is_allowed(character as u32))
    {
        return Err(VaultError::InvalidIdentifier);
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn validate_scope(scope: &Scope) -> Result<()> {
    match scope {
        Scope::Global => Ok(()),
        Scope::Group(group) | Scope::Repo(group) => {
            if group.trim().is_empty()
                || group
                    .chars()
                    .any(|character| !scope_component_codepoint_is_allowed(character as u32))
            {
                Err(VaultError::InvalidIdentifier)
            } else {
                Ok(())
            }
        }
    }
}

#[cfg(all(unix, not(any(kani, verus))))]
fn write_secret_file(path: &Path, data: &VaultFile) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let serialized = serde_json::to_string_pretty(data)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(serialized.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

#[cfg(all(not(unix), not(any(kani, verus))))]
fn write_secret_file(path: &Path, data: &VaultFile) -> Result<()> {
    fs::write(path, serde_json::to_string_pretty(data)?)?;
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn secure_vault_directory(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(VaultError::UnsafePath(
            "vault directory must be a real directory, not a symlink".into(),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let directory = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        if !directory.metadata()?.is_dir() {
            return Err(VaultError::UnsafePath(
                "vault directory changed during validation".into(),
            ));
        }
        directory.set_permissions(fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn read_private_vault_file(path: &Path, label: &str) -> Result<String> {
    use std::io::Read;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
        let mut file = options.open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(VaultError::UnsafePath(format!(
                "{label} must be a regular file without hard links"
            )));
        }
        // lgtm[rust/hard-coded-cryptographic-value] -- 0o600 is a Unix permission mode, not cryptographic key material.
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        let mut raw = String::new();
        file.read_to_string(&mut raw)?;
        Ok(raw)
    }
    #[cfg(not(unix))]
    {
        let mut file = options.open(path)?;
        if !file.metadata()?.is_file() {
            return Err(VaultError::UnsafePath(format!(
                "{label} must be a regular file"
            )));
        }
        let mut raw = String::new();
        file.read_to_string(&mut raw)?;
        Ok(raw)
    }
}

#[cfg(not(any(kani, verus)))]
fn load_or_create_master_key(
    dir: &Path,
    randomness_failure: &mut Option<&'static str>,
) -> Result<[u8; 32]> {
    let path = dir.join(MASTER_KEY_FILE);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(VaultError::InvalidMasterKey(0));
        }
        Ok(_) => return read_master_key(&path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }

    let mut key = MaybeUninit::<[u8; 32]>::uninit();
    let key_bytes = unsafe { std::slice::from_raw_parts_mut(key.as_mut_ptr().cast::<u8>(), 32) };
    let mut rng = SysRng;
    if let Err(error) = rng.try_fill_bytes(key_bytes) {
        *randomness_failure = Some("generating the vault master key");
        return Err(VaultError::from(error));
    }
    let key = unsafe { key.assume_init() };
    match write_master_key(&path, &key) {
        Ok(()) => Ok(key),
        // Another process may have initialized the vault concurrently. The
        // canonical key is published with an atomic hard link, so it is safe
        // to read after AlreadyExists without observing a partial key.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => read_master_key(&path),
        Err(error) => Err(error.into()),
    }
}

#[cfg(not(any(kani, verus)))]
fn read_master_key(path: &Path) -> Result<[u8; 32]> {
    use std::io::Read;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
        let mut file = options.open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(VaultError::InvalidMasterKey(0));
        }
        // lgtm[rust/hard-coded-cryptographic-value] -- 0o600 is a Unix permission mode, not cryptographic key material.
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        let mut bytes = Vec::with_capacity(32);
        file.read_to_end(&mut bytes)?;
        if bytes.len() != 32 {
            return Err(VaultError::InvalidMasterKey(bytes.len()));
        }
        bytes
            .try_into()
            .map_err(|bytes: Vec<u8>| VaultError::InvalidMasterKey(bytes.len()))
    }
    #[cfg(not(unix))]
    {
        let metadata = fs::symlink_metadata(path)?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(VaultError::InvalidMasterKey(0));
        }
        let mut file = options.open(path)?;
        let mut bytes = Vec::with_capacity(32);
        file.read_to_end(&mut bytes)?;
        if bytes.len() != 32 {
            return Err(VaultError::InvalidMasterKey(bytes.len()));
        }
        bytes
            .try_into()
            .map_err(|bytes: Vec<u8>| VaultError::InvalidMasterKey(bytes.len()))
    }
}

/// Writes the master key with 0600 permissions set atomically at creation —
/// same fix already applied in `gitrun-setup` for `gitrun.env` (avoid the
/// create-then-chmod window where sensitive material sits world-readable).
#[cfg(all(unix, not(any(kani, verus))))]
fn write_master_key(path: &Path, key: &[u8; 32]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("master key path has no parent directory"))?;
    let temp = parent.join(format!(
        ".{MASTER_KEY_FILE}.tmp.{}.{}",
        std::process::id(),
        TEMP_FILE_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(key)?;
        file.sync_all()?;
        // Hard-link publication is atomic and refuses to overwrite a key
        // another process already created. The final path never exposes a
        // partially written key.
        fs::hard_link(&temp, path)?;
        fs::remove_file(&temp)?;
        sync_parent_dir(parent)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(all(not(unix), not(any(kani, verus))))]
fn write_master_key(path: &Path, key: &[u8; 32]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("master key path has no parent directory"))?;
    let temp = parent.join(format!(
        ".{MASTER_KEY_FILE}.tmp.{}.{}",
        std::process::id(),
        TEMP_FILE_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        use std::io::Write;
        file.write_all(key)?;
        file.sync_all()?;
        fs::hard_link(&temp, path)?;
        fs::remove_file(&temp)?;
        sync_parent_dir(parent)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Builds the internal storage key combining scope and name, so the same
/// secret name can exist independently in different scopes (a repo-scoped
/// `API_KEY` and a global `API_KEY` are different storage entries). The
/// separator `\u{1}` (a control character) is used rather than something
/// printable like `:` or `/` so it can never collide with a scope or secret
/// name an operator might plausibly choose.
#[cfg(not(any(kani, verus)))]
fn storage_key(name: &str, scope: &Scope) -> String {
    let scope_tag = match scope {
        Scope::Global => "global".to_owned(),
        Scope::Group(g) => format!("group\u{1}{g}"),
        Scope::Repo(r) => format!("repo\u{1}{r}"),
    };
    format!("{scope_tag}\u{1}{name}")
}

/// Extracts the original secret name back out of a storage key built by
/// `storage_key`. The name is always the last `\u{1}`-delimited segment.
#[cfg(not(any(kani, verus)))]
fn name_part_of_key(key: &str) -> String {
    key.rsplit('\u{1}').next().unwrap_or(key).to_owned()
}

#[cfg(not(any(kani, verus)))]
fn derive_data_key(master_key: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(master_key);
    hasher.update(DATA_KEY_CONTEXT);
    hasher.finalize().into()
}

#[cfg(not(any(kani, verus)))]
static TEMP_FILE_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(all(unix, not(any(kani, verus))))]
fn sync_parent_dir(path: &Path) -> std::io::Result<()> {
    fs::File::open(path)?.sync_all()
}

#[cfg(all(not(unix), not(any(kani, verus))))]
fn sync_parent_dir(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(not(any(kani, verus)))]
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Thin wrappers around the `base64` crate (standard alphabet, with
/// padding), kept as functions with this exact signature so every call
/// site in this file is unchanged. Previously a hand-rolled implementation
/// (correct per its own round-trip test, but unaudited and non-constant-
/// time); replaced with the vetted, widely-used crate on request.
#[cfg(not(any(kani, verus)))]
fn base64_encode(data: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(data)
}

#[cfg(not(any(kani, verus)))]
fn base64_decode(input: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.decode(input).ok()
}

#[cfg(all(test, not(any(kani, verus))))]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("gitrun-vault-test-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn base64_round_trips() {
        for input in [
            b"".as_slice(),
            b"a",
            b"ab",
            b"abc",
            b"hello world",
            &[0u8, 255, 128, 1, 2, 3],
        ] {
            let encoded = base64_encode(input);
            let decoded = base64_decode(&encoded).unwrap();
            assert_eq!(decoded, input);
        }
    }

    #[test]
    fn set_and_get_round_trips() {
        let dir = temp_dir("roundtrip");
        let mut vault = Vault::open(&dir).unwrap();
        vault.set("deploy-key", "super-secret-value").unwrap();
        assert_eq!(vault.get("deploy-key").unwrap(), "super-secret-value");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_nonce_is_rejected_without_panic() {
        let dir = temp_dir("malformed-nonce");
        let mut vault = Vault::open(&dir).unwrap();
        vault.set("key", "value").unwrap();

        let secrets_path = dir.join(SECRETS_FILE);
        let raw = fs::read_to_string(&secrets_path).unwrap();
        let mut file: VaultFile = serde_json::from_str(&raw).unwrap();
        // Start from the genuine random nonce generated by set(), then shorten
        // it to exercise length validation without embedding crypto bytes.
        let storage_key = storage_key("key", &Scope::Global);
        let original_nonce = base64_decode(&file.secrets.get(&storage_key).unwrap().nonce).unwrap();
        assert_eq!(original_nonce.len(), NONCE_LEN);
        let secret = file.secrets.get_mut(&storage_key).unwrap();
        secret.nonce = base64_encode(&original_nonce[..NONCE_LEN - 1]);
        fs::write(&secrets_path, serde_json::to_string_pretty(&file).unwrap()).unwrap();

        let reloaded = Vault::open(&dir).unwrap();
        assert!(matches!(
            reloaded.get("key"),
            Err(VaultError::DecryptionFailed(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reserved_separator_is_rejected_from_names_and_scopes() {
        let dir = temp_dir("identifier-validation");
        let mut vault = Vault::open(&dir).unwrap();

        assert!(matches!(
            vault.set("bad\u{1}name", "value"),
            Err(VaultError::InvalidIdentifier)
        ));
        assert!(matches!(
            vault.set_scoped("key", "value", Scope::Group("bad\u{1}group".into())),
            Err(VaultError::InvalidIdentifier)
        ));
        assert!(matches!(
            vault.set_scoped("key", "value", Scope::Repo("bad\u{1}repo".into())),
            Err(VaultError::InvalidIdentifier)
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn vault_directory_is_private_and_symlink_directories_are_rejected() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let base = temp_dir("directory-perms");
        fs::create_dir_all(&base).unwrap();
        let vault_dir = base.join("vault");
        let _vault = Vault::open(&vault_dir).unwrap();
        assert_eq!(
            fs::metadata(&vault_dir).unwrap().permissions().mode() & 0o777,
            0o700
        );

        let linked = base.join("linked-vault");
        symlink(&vault_dir, &linked).unwrap();
        assert!(matches!(
            Vault::open(&linked),
            Err(VaultError::UnsafePath(_))
        ));
        let _ = fs::remove_dir_all(base);
    }

    #[cfg(unix)]
    #[test]
    fn secrets_file_symlink_is_rejected_without_reading_target() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("secrets-symlink");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("outside.json");
        fs::write(&target, "{\"secrets\":{}}").unwrap();
        symlink(&target, dir.join(SECRETS_FILE)).unwrap();
        assert!(matches!(Vault::open(&dir), Err(VaultError::UnsafePath(_))));
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"secrets\":{}}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn secret_file_has_owner_only_permissions() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = temp_dir("secret-perms");
            let mut vault = Vault::open(&dir).unwrap();
            vault.set("key", "value").unwrap();
            let meta = fs::metadata(dir.join(SECRETS_FILE)).unwrap();
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn missing_secret_is_not_found() {
        let dir = temp_dir("missing");
        let vault = Vault::open(&dir).unwrap();
        assert!(matches!(vault.get("nope"), Err(VaultError::NotFound(_))));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn environment_incompatible_secret_names_and_values_are_rejected() {
        let dir = temp_dir("invalid-environment-values");
        let mut vault = Vault::open(&dir).unwrap();
        for name in ["bad=name", "bad\0name"] {
            assert!(matches!(
                vault.set(name, "value"),
                Err(VaultError::InvalidIdentifier)
            ));
        }
        assert!(matches!(
            vault.set("VALID_NAME", "bad\0value"),
            Err(VaultError::InvalidValue)
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_name_is_rejected() {
        let dir = temp_dir("emptyname");
        let mut vault = Vault::open(&dir).unwrap();
        assert!(matches!(vault.set("", "value"), Err(VaultError::EmptyName)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn overwrite_replaces_value() {
        let dir = temp_dir("overwrite");
        let mut vault = Vault::open(&dir).unwrap();
        vault.set("key", "first").unwrap();
        vault.set("key", "second").unwrap();
        assert_eq!(vault.get("key").unwrap(), "second");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_removes_secret() {
        let dir = temp_dir("delete");
        let mut vault = Vault::open(&dir).unwrap();
        vault.set("key", "value").unwrap();
        vault.delete("key").unwrap();
        assert!(matches!(vault.get("key"), Err(VaultError::NotFound(_))));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_missing_secret_errors() {
        let dir = temp_dir("delete-missing");
        let mut vault = Vault::open(&dir).unwrap();
        assert!(matches!(vault.delete("nope"), Err(VaultError::NotFound(_))));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_set_persistence_rolls_back_in_memory_state() {
        let dir = temp_dir("set-persist-failure");
        let mut vault = Vault::open(&dir).unwrap();
        vault.set("existing", "original").unwrap();
        fs::rename(dir.join(SECRETS_FILE), dir.join("secrets.json.saved")).unwrap();
        fs::create_dir(dir.join(SECRETS_FILE)).unwrap();

        assert!(vault.set("new", "value").is_err());
        assert!(matches!(vault.get("new"), Err(VaultError::NotFound(_))));
        assert_eq!(vault.get("existing").unwrap(), "original");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_delete_persistence_restores_in_memory_secret() {
        let dir = temp_dir("delete-persist-failure");
        let mut vault = Vault::open(&dir).unwrap();
        vault.set("existing", "value").unwrap();
        fs::rename(dir.join(SECRETS_FILE), dir.join("secrets.json.saved")).unwrap();
        fs::create_dir(dir.join(SECRETS_FILE)).unwrap();

        assert!(vault.delete("existing").is_err());
        assert_eq!(vault.get("existing").unwrap(), "value");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_does_not_require_decryption_and_hides_values() {
        let dir = temp_dir("list");
        let mut vault = Vault::open(&dir).unwrap();
        vault.set("a", "secret-a").unwrap();
        vault.set("b", "secret-b").unwrap();
        let listed = vault.list();
        assert_eq!(listed.len(), 2);
        let names: Vec<_> = listed.iter().map(|(n, _, _)| n.clone()).collect();
        assert!(names.contains(&"a".to_owned()));
        assert!(names.contains(&"b".to_owned()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn stale_vault_handles_merge_concurrent_scoped_mutations() {
        let dir = temp_dir("stale-handles");
        let mut first = Vault::open(&dir).unwrap();
        let mut second = Vault::open(&dir).unwrap();
        first
            .set_scoped("FIRST", "one", Scope::Repo("owner/one".into()))
            .unwrap();
        second
            .set_scoped("SECOND", "two", Scope::Repo("owner/two".into()))
            .unwrap();

        // The first handle predates SECOND, but its later write must reload
        // the committed store instead of publishing its stale snapshot.
        first
            .delete_scoped("FIRST", &Scope::Repo("owner/one".into()))
            .unwrap();
        let current = Vault::open(&dir).unwrap();
        assert!(matches!(
            current.get_scoped("FIRST", &Scope::Repo("owner/one".into())),
            Err(VaultError::NotFound(_))
        ));
        assert_eq!(
            current
                .get_scoped("SECOND", &Scope::Repo("owner/two".into()))
                .unwrap(),
            "two"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persists_across_reopen() {
        let dir = temp_dir("persist");
        {
            let mut vault = Vault::open(&dir).unwrap();
            vault.set("key", "value").unwrap();
        }
        let reopened = Vault::open(&dir).unwrap();
        assert_eq!(reopened.get("key").unwrap(), "value");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wrong_master_key_fails_decryption_rather_than_returning_garbage() {
        let dir = temp_dir("wrongkey");
        {
            let mut vault = Vault::open(&dir).unwrap();
            vault.set("key", "value").unwrap();
        }
        // Corrupt the master key in place, simulating a mismatched/rotated
        // key being used against old ciphertext.
        let key_path = dir.join(MASTER_KEY_FILE);
        let mut corrupted = fs::read(&key_path).unwrap();
        corrupted[0] ^= 0xFF;
        fs::write(&key_path, &corrupted).unwrap();

        let vault = Vault::open(&dir).unwrap();
        assert!(matches!(
            vault.get("key"),
            Err(VaultError::DecryptionFailed(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tampered_ciphertext_is_detected_not_silently_decrypted() {
        // This is the core guarantee of an *authenticated* cipher (AES-GCM):
        // flipping a ciphertext bit must fail decryption outright, not
        // produce different-but-plausible plaintext.
        let dir = temp_dir("tampered");
        let mut vault = Vault::open(&dir).unwrap();
        vault.set("key", "value").unwrap();

        let secrets_path = dir.join(SECRETS_FILE);
        let raw = fs::read_to_string(&secrets_path).unwrap();
        let mut file: VaultFile = serde_json::from_str(&raw).unwrap();
        let secret = file.secrets.get_mut("global\u{1}key").unwrap();
        let mut bytes = base64_decode(&secret.ciphertext).unwrap();
        bytes[0] ^= 0xFF;
        secret.ciphertext = base64_encode(&bytes);
        fs::write(&secrets_path, serde_json::to_string_pretty(&file).unwrap()).unwrap();

        let reloaded = Vault::open(&dir).unwrap();
        assert!(matches!(
            reloaded.get("key"),
            Err(VaultError::DecryptionFailed(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn changing_scope_metadata_invalidates_authenticated_ciphertext() {
        let dir = temp_dir("scope-aad-tamper");
        let mut vault = Vault::open(&dir).unwrap();
        let original_scope = Scope::Repo("owner/private-repo".into());
        vault
            .set_scoped("DEPLOY_TOKEN", "private-value", original_scope.clone())
            .unwrap();

        // Simulate an editor that can alter vault metadata but doesn't know the
        // master key: keep ciphertext and nonce exactly as written, but promote
        // the repository-scoped record to global. AAD authentication must fail.
        let key = storage_key("DEPLOY_TOKEN", &original_scope);
        vault.data.secrets.get_mut(&key).unwrap().scope = Scope::Global;
        assert!(matches!(
            vault.get_effective_for_repo("DEPLOY_TOKEN", "another/repo", &[]),
            Err(VaultError::DecryptionFailed(name)) if name == "DEPLOY_TOKEN"
        ));

        drop(vault);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_for_repo_fails_closed_when_selected_secret_cannot_decrypt() {
        let dir = temp_dir("resolve-corrupt");
        let mut vault = Vault::open(&dir).unwrap();
        vault
            .set_scoped("TOKEN", "valid-value", Scope::Global)
            .unwrap();
        let entry = vault.data.secrets.get_mut("global\u{1}TOKEN").unwrap();
        entry.ciphertext = "not-valid-base64!".to_owned();

        assert!(matches!(
            vault.resolve_for_repo("owner/repo", &[]),
            Err(VaultError::DecryptionFailed(_))
        ));
        assert!(matches!(
            vault.effective_contains_for_repo("TOKEN", "owner/repo", &[]),
            Err(VaultError::DecryptionFailed(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_name_in_different_scopes_are_independent_entries() {
        let dir = temp_dir("scope-independence");
        let mut vault = Vault::open(&dir).unwrap();
        vault
            .set_scoped("API_KEY", "global-value", Scope::Global)
            .unwrap();
        vault
            .set_scoped("API_KEY", "repo-value", Scope::Repo("owner/repo".into()))
            .unwrap();
        assert_eq!(
            vault.get_scoped("API_KEY", &Scope::Global).unwrap(),
            "global-value"
        );
        assert_eq!(
            vault
                .get_scoped("API_KEY", &Scope::Repo("owner/repo".into()))
                .unwrap(),
            "repo-value"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_for_repo_includes_global_secrets() {
        let dir = temp_dir("resolve-global");
        let mut vault = Vault::open(&dir).unwrap();
        vault
            .set_scoped("SHARED_TOKEN", "shared-value", Scope::Global)
            .unwrap();
        let resolved = vault.resolve_for_repo("owner/repo", &[]).unwrap();
        assert_eq!(
            resolved,
            vec![("SHARED_TOKEN".to_owned(), "shared-value".to_owned())]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_for_repo_includes_matching_group_secrets_only() {
        let dir = temp_dir("resolve-group");
        let mut vault = Vault::open(&dir).unwrap();
        vault
            .set_scoped(
                "DEPLOY_KEY",
                "prod-value",
                Scope::Group("production".into()),
            )
            .unwrap();

        // A repo in the "production" group gets it...
        let in_group = vault
            .resolve_for_repo("owner/repo-a", &["production".to_owned()])
            .unwrap();
        assert_eq!(
            in_group,
            vec![("DEPLOY_KEY".to_owned(), "prod-value".to_owned())]
        );

        // ...a repo not in that group does not.
        let not_in_group = vault
            .resolve_for_repo("owner/repo-b", &["staging".to_owned()])
            .unwrap();
        assert!(not_in_group.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_for_repo_excludes_other_repos_secrets() {
        let dir = temp_dir("resolve-repo-isolation");
        let mut vault = Vault::open(&dir).unwrap();
        vault
            .set_scoped("SECRET", "repo-a-value", Scope::Repo("owner/repo-a".into()))
            .unwrap();
        let resolved = vault.resolve_for_repo("owner/repo-b", &[]).unwrap();
        assert!(resolved.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_for_repo_prefers_most_specific_scope_on_name_collision() {
        let dir = temp_dir("resolve-precedence");
        let mut vault = Vault::open(&dir).unwrap();
        vault
            .set_scoped("API_KEY", "global-value", Scope::Global)
            .unwrap();
        vault
            .set_scoped("API_KEY", "group-value", Scope::Group("prod".into()))
            .unwrap();
        vault
            .set_scoped("API_KEY", "repo-value", Scope::Repo("owner/repo".into()))
            .unwrap();

        // Repo scope should win over both group and global for this repo.
        let resolved = vault
            .resolve_for_repo("owner/repo", &["prod".to_owned()])
            .unwrap();
        assert_eq!(
            resolved,
            vec![("API_KEY".to_owned(), "repo-value".to_owned())]
        );

        // A different repo in the same group falls back to the group value.
        let other_repo = vault
            .resolve_for_repo("owner/other-repo", &["prod".to_owned()])
            .unwrap();
        assert_eq!(
            other_repo,
            vec![("API_KEY".to_owned(), "group-value".to_owned())]
        );

        // A repo in no matching group falls back to global.
        let no_group = vault.resolve_for_repo("owner/unrelated", &[]).unwrap();
        assert_eq!(
            no_group,
            vec![("API_KEY".to_owned(), "global-value".to_owned())]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_unscoped_records_are_read_as_global_for_compatibility() {
        // Simulates a secrets.json written before Scope existed: no "scope"
        // field at all. This must deserialize successfully with Global
        // assumed, not fail to load or silently drop the secret — losing a
        // previously-working secret on a GitRun upgrade would be a real
        // regression for anyone already using GitVault.
        let dir = temp_dir("legacy-migration");
        std::fs::create_dir_all(&dir).unwrap();
        // Bootstrap a real master key via a normal open, then hand-write a
        // pre-scope-shaped secrets.json against it.
        let mut vault = Vault::open(&dir).unwrap();
        vault.set("LEGACY_TOKEN", "legacy-value").unwrap(); // written as Global via today's code
        drop(vault);

        // Rewrite the persisted JSON to strip the "scope" field, simulating
        // what an old version of this file looked like before the field
        // existed, while keeping the same nonce/ciphertext (still valid,
        // since Global's storage key format is unchanged: "global\u{1}NAME").
        let secrets_path = dir.join(SECRETS_FILE);
        let raw = std::fs::read_to_string(&secrets_path).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        if let Some(secrets) = value.get_mut("secrets").and_then(|s| s.as_object_mut()) {
            for (_, secret) in secrets.iter_mut() {
                if let Some(obj) = secret.as_object_mut() {
                    obj.remove("scope");
                }
            }
        }
        std::fs::write(&secrets_path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

        let reloaded = Vault::open(&dir).unwrap();
        assert_eq!(reloaded.get("LEGACY_TOKEN").unwrap(), "legacy-value");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn root_reopens_a_user_owned_vault_lock_as_the_directory_owner() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::MetadataExt;

        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let dir = temp_dir("root-reopen-user-vault-lock");
        std::fs::create_dir_all(&dir).unwrap();
        let lock_path = dir.join(TRANSACTION_LOCK_FILE);
        std::fs::write(&lock_path, b"").unwrap();
        let directory = CString::new(dir.as_os_str().as_bytes()).unwrap();
        assert_eq!(
            unsafe { libc::chown(directory.as_ptr(), 65_534, 65_534) },
            0
        );

        let lock = VaultTransactionLock::acquire(&dir).unwrap();
        assert_eq!(std::fs::metadata(&lock_path).unwrap().uid(), 65_534);
        drop(lock);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn transaction_lock_owner_matches_vault_directory_owner() {
        use std::os::unix::fs::MetadataExt;
        let dir = temp_dir("transaction-lock-owner");
        let _vault = Vault::open(&dir).unwrap();
        let directory_owner = fs::metadata(&dir).unwrap().uid();
        let lock_owner = fs::metadata(dir.join(TRANSACTION_LOCK_FILE)).unwrap().uid();
        assert_eq!(lock_owner, directory_owner);
        drop(_vault);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn master_key_file_has_owner_only_permissions() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = temp_dir("perms");
            let _vault = Vault::open(&dir).unwrap();
            let meta = fs::metadata(dir.join(MASTER_KEY_FILE)).unwrap();
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn decryption_failure_notifies_the_event_sink() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        struct CountingSink(Arc<AtomicUsize>);
        impl VaultEventSink for CountingSink {
            fn on_decryption_failure(&self, _secret_name: &str) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        let dir = temp_dir("sink");
        let counter = Arc::new(AtomicUsize::new(0));
        {
            let mut vault = Vault::open(&dir).unwrap();
            vault.set("key", "value").unwrap();
        }
        // Corrupt ciphertext to force a decryption failure on next open.
        let secrets_path = dir.join(SECRETS_FILE);
        let raw = fs::read_to_string(&secrets_path).unwrap();
        let mut file: VaultFile = serde_json::from_str(&raw).unwrap();
        let secret = file.secrets.get_mut("global\u{1}key").unwrap();
        let mut bytes = base64_decode(&secret.ciphertext).unwrap();
        bytes[0] ^= 0xFF;
        secret.ciphertext = base64_encode(&bytes);
        fs::write(&secrets_path, serde_json::to_string_pretty(&file).unwrap()).unwrap();

        let vault = Vault::open_with_sink(&dir, Box::new(CountingSink(counter.clone()))).unwrap();
        let _ = vault.get("key");
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(kani)]
mod kani_verification {
    use super::{scope_component_codepoint_is_allowed, secret_name_codepoint_is_allowed};

    #[kani::proof]
    fn vault_secret_name_reserved_codepoints_are_rejected() {
        let codepoint: u32 = kani::any();
        if codepoint == 0 || codepoint == 1 || codepoint == 61 {
            assert!(!secret_name_codepoint_is_allowed(codepoint));
        } else {
            assert!(secret_name_codepoint_is_allowed(codepoint));
        }
    }

    #[kani::proof]
    fn vault_scope_components_reject_only_the_storage_separator() {
        let codepoint: u32 = kani::any();
        if codepoint == 1 {
            assert!(!scope_component_codepoint_is_allowed(codepoint));
        } else {
            assert!(scope_component_codepoint_is_allowed(codepoint));
        }
    }
}

#[cfg(verus)]
mod verus_verification {
    use super::{scope_component_codepoint_is_allowed, secret_name_codepoint_is_allowed};
    use vstd::prelude::*;

    verus! {
        proof fn vault_secret_name_reserved_codepoints_are_rejected(codepoint: u32)
            ensures
                secret_name_codepoint_is_allowed(codepoint)
                    == (codepoint != 0 && codepoint != 1 && codepoint != 61),
        {
        }

        proof fn vault_scope_components_reject_only_the_storage_separator(codepoint: u32)
            ensures scope_component_codepoint_is_allowed(codepoint) == (codepoint != 1),
        {
        }
    }

    struct ReentrantVaultEventSink {
        dir: std::path::PathBuf,
        sender: std::sync::mpsc::Sender<bool>,
    }

    impl ReentrantVaultEventSink {
        fn verify_reentry(&self) {
            let dir = self.dir.clone();
            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = sender.send(Vault::open(dir).is_ok());
            });
            let opened = receiver
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap_or(false);
            let _ = self.sender.send(opened);
        }
    }

    impl VaultEventSink for ReentrantVaultEventSink {
        fn on_secret_write(&self, _secret_name: &str, _scope: &Scope) {
            self.verify_reentry();
        }

        fn on_secret_delete(&self, _secret_name: &str, _scope: &Scope) {
            self.verify_reentry();
        }
    }

    #[test]
    fn write_and_delete_callbacks_run_after_transaction_lock_is_released() {
        let dir = temp_vault_dir();
        let (sender, receiver) = std::sync::mpsc::channel();
        let sink = ReentrantVaultEventSink {
            dir: dir.clone(),
            sender,
        };
        let mut vault = Vault::open_with_sink(dir.clone(), Box::new(sink)).unwrap();

        vault.set("REENTRANT", "value").unwrap();
        assert!(
            receiver
                .recv_timeout(std::time::Duration::from_secs(6))
                .unwrap(),
            "write callback could not re-open the vault"
        );
        vault.delete("REENTRANT").unwrap();
        assert!(
            receiver
                .recv_timeout(std::time::Duration::from_secs(6))
                .unwrap(),
            "delete callback could not re-open the vault"
        );

        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(kani)]
#[allow(dead_code)]
fn main() {}

#[cfg(verus)]
fn main() {}
