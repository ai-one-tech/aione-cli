//! OS-user credential storage & verification.
//!
//! The credentials file lives at `<home>/credentials.json` (resolved by
//! `config::Paths::resolve`) and stores the OS usernames + passwords that
//! Actions may be configured to run as. The file is intentionally separate
//! from `config.yaml` so it can be locked down to mode 0600 without
//! affecting the rest of the configuration.
//!
//! ## POSIX-only behaviour
//!
//! On Linux / macOS the service **must** be running as root (uid 0) for the
//! credential file to be honoured — see `main::serve` for the startup
//! check. The verification helpers here delegate to `su` (Linux) or
//! `dscl . -authonly` (macOS) and assume a root caller.
//!
//! On Windows the file is not read; `verify` returns a deterministic
//! `unsupported on this platform` error so callers can hide the UI.

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::{timeout, Duration};

/// File format version. Bumped only when we make a backwards-incompatible
/// change to `CredentialsFile`; readers must reject unknown versions.
pub const CREDENTIALS_FILE_VERSION: u32 = 1;

/// Hard timeout for a single verify attempt. `su` should return in <100ms
/// when the password is correct; 5s is generous enough for slow systems
/// without letting a hung PAM stack block the API indefinitely.
pub const VERIFY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Credential {
    /// UUID v4. Generated server-side when a credential is created via the
    /// UI and never edited by hand. Used as the stable link between
    /// `CommandDefinition.user_credential_id` and this entry.
    pub id: String,
    /// OS username to switch to at Action spawn time.
    pub username: String,
    /// Plain-text password. Stored verbatim on disk; the file is locked
    /// down to mode 0600. The verify path never echoes this back — list
    /// responses surface `password_set: bool` instead.
    pub password: String,
    /// Optional human-readable label (e.g. "prod-deploy"). The Web UI
    /// prefers this over `username` when set.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Unix seconds; written by the server on a successful verify call.
    /// PUT requests that set this field are silently reset to `None` —
    /// see `CredentialsFile::load_for_update`.
    #[serde(default)]
    pub last_verified_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CredentialsFile {
    pub version: u32,
    pub credentials: Vec<Credential>,
}

impl Default for CredentialsFile {
    fn default() -> Self {
        Self {
            version: CREDENTIALS_FILE_VERSION,
            credentials: Vec::new(),
        }
    }
}

impl CredentialsFile {
    /// Load and parse the credentials file. Returns `Ok(None)` when the
    /// file does not exist yet (first run, or the feature was never
    /// enabled). Returns `Err(_)` for parse failures — the caller decides
    /// whether that's fatal.
    ///
    /// If the file's permissions are wider than 0600 we tighten them and
    /// emit a warning via `tracing::warn!` so the operator notices. We do
    /// not refuse to load an over-permissive file; locking down silently
    /// is safer than blocking startup.
    pub fn load(path: &Path) -> anyhow::Result<Option<Self>> {
        if !path.exists() {
            return Ok(None);
        }
        let content = fs::read_to_string(path)
            .with_context(|| format!("reading credentials file {}", path.display()))?;
        let parsed: CredentialsFile = serde_json::from_str(&content)
            .with_context(|| format!("parsing credentials file {}", path.display()))?;
        if parsed.version != CREDENTIALS_FILE_VERSION {
            return Err(anyhow!(
                "unsupported credentials file version {} (expected {})",
                parsed.version,
                CREDENTIALS_FILE_VERSION
            ));
        }
        if let Ok(meta) = fs::metadata(path) {
            let mode = meta.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                tracing::warn!(
                    mode = format!("{mode:o}"),
                    path = %path.display(),
                    "credentials file is group/world readable; tightening to 0600"
                );
                let mut perms = meta.permissions();
                perms.set_mode(0o600);
                let _ = fs::set_permissions(path, perms);
            }
        }
        Ok(Some(parsed))
    }

    /// Atomically persist this credentials file. Writes to a sibling
    /// `*.tmp` first, fsync's, then renames over the target so a crash
    /// mid-write cannot corrupt the live file. Sets mode 0600 on the
    /// resulting file regardless of any prior umask.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("creating parent dir for {}", path.display()))?;
        }
        let tmp = tmp_path(path);
        let body = serde_json::to_vec_pretty(self).context("serialising credentials file")?;
        {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&tmp)
                .with_context(|| format!("opening temp file {}", tmp.display()))?;
            f.write_all(&body)?;
            f.sync_all().context("fsync credentials temp file")?;
        }
        fs::rename(&tmp, path)
            .with_context(|| format!("renaming {} -> {}", tmp.display(), path.display()))?;
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(0o600);
        fs::set_permissions(path, perms).with_context(|| {
            format!("setting 0600 permissions on {}", path.display())
        })?;
        Ok(())
    }

    /// Lookup a credential by id; returns `None` if not found.
    pub fn find<'a>(&'a self, id: &str) -> Option<&'a Credential> {
        self.credentials.iter().find(|c| c.id == id)
    }

    /// Drop the entry with the given id. Returns `true` when something
    /// was removed, `false` when the id was unknown.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.credentials.len();
        self.credentials.retain(|c| c.id != id);
        self.credentials.len() != before
    }

    /// Strip any `last_verified_at` values that the client tried to forge.
    /// Called before persisting a PUT body so the server is the only writer
    /// for that field.
    pub fn sanitise_for_update(&mut self) {
        for c in &mut self.credentials {
            c.last_verified_at = None;
        }
    }

    /// Update the `last_verified_at` of a single entry in place; no-op if
    /// the id is unknown.
    pub fn mark_verified(&mut self, id: &str, unix_secs: u64) {
        if let Some(c) = self.credentials.iter_mut().find(|c| c.id == id) {
            c.last_verified_at = Some(unix_secs);
        }
    }
}

/// Validate a PUT body before we hand it to `CredentialsFile::save`.
///
/// Rules:
/// * each id is a non-empty string
/// * each `username` is non-empty after trimming
/// * each `password` is non-empty
/// * ids are unique within the list
///
/// Validate a batch of credentials before persisting them.
///
/// `existing_ids` is the set of credential ids already on file. Credentials
/// whose id is **not** in `existing_ids` are treated as brand-new and must
/// carry a non-empty password. Credentials whose id **is** in `existing_ids`
/// are treated as updates — an empty password means "keep the previously
/// stored password" (see `put_users` in `src/api.rs`), so it is allowed.
///
/// On failure returns a human-readable error that the API layer surfaces
/// verbatim via `ApiError::bad_request`.
pub fn validate_credentials(
    creds: &[Credential],
    existing_ids: &HashSet<String>,
) -> anyhow::Result<()> {
    let mut seen: HashSet<&str> = HashSet::new();
    for (idx, c) in creds.iter().enumerate() {
        if c.id.trim().is_empty() {
            return Err(anyhow!("credentials[{idx}].id must not be empty"));
        }
        if !seen.insert(c.id.as_str()) {
            return Err(anyhow!("duplicate credential id: {}", c.id));
        }
        if c.username.trim().is_empty() {
            return Err(anyhow!("credentials[{idx}].username must not be empty"));
        }
        if c.password.is_empty() && !existing_ids.contains(&c.id) {
            return Err(anyhow!("credentials[{idx}].password must not be empty"));
        }
    }
    Ok(())
}

/// Result of a single verify call.
#[derive(Debug, Clone, Serialize)]
pub struct VerifyResult {
    pub ok: bool,
    /// Short, human-readable failure reason; `null` on success.
    pub reason: Option<String>,
    /// Unix seconds when the call completed; only meaningful on success.
    pub verified_at: Option<u64>,
}

/// Public entry point. Spawns the platform-appropriate verifier and
/// enforces a hard timeout. On unsupported platforms returns an
/// `ok: false` result rather than panicking.
pub async fn verify_credential(username: &str, password: &str) -> VerifyResult {
    if username.is_empty() {
        return VerifyResult {
            ok: false,
            reason: Some("username must not be empty".to_string()),
            verified_at: None,
        };
    }
    if password.is_empty() {
        return VerifyResult {
            ok: false,
            reason: Some("password must not be empty".to_string()),
            verified_at: None,
        };
    }
    let now = unix_now_secs();
    let outcome = timeout(VERIFY_TIMEOUT, run_verify(username, password)).await;
    match outcome {
        Ok(Ok(())) => VerifyResult {
            ok: true,
            reason: None,
            verified_at: Some(now),
        },
        Ok(Err(reason)) => VerifyResult {
            ok: false,
            reason: Some(reason),
            verified_at: None,
        },
        Err(_) => VerifyResult {
            ok: false,
            reason: Some("verification timeout".to_string()),
            verified_at: None,
        },
    }
}

#[cfg(unix)]
async fn run_verify(username: &str, password: &str) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        verify_macos(username, password).await
    } else {
        verify_linux_su(username, password).await
    }
}

#[cfg(not(unix))]
async fn run_verify(_username: &str, _password: &str) -> Result<(), String> {
    Err("user credential verification is not supported on this platform".to_string())
}

#[cfg(target_os = "linux")]
async fn verify_linux_su(username: &str, password: &str) -> Result<(), String> {
    // `su --login <user> -c '<cmd>'` reads the password from stdin when its
    // controlling tty is not a TTY (piped stdin). The marker `AIONE_OK_`
    // plus a random nonce lets us be sure stdout came from us, not from
    // the user's own shell rc files.
    // Use a UUID-based nonce so we don't need a separate `rand` dep and so
    // markers are unlikely to collide with anything a user's shell rc file
    // might happen to print.
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let marker = format!("AIONE_OK_{nonce}");
    let script = format!("printf '%s\\n' '{marker}'");

    let mut child = Command::new("su")
        .args(["--login", username, "-c", &script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            tracing::warn!(error = %err, username, "failed to spawn `su`");
            format!("failed to spawn `su`: {err}")
        })?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(password.as_bytes())
            .await
            .map_err(|err| format!("failed to write password to su: {err}"))?;
        // `su` reads until newline on piped stdin.
        stdin
            .write_all(b"\n")
            .await
            .map_err(|err| format!("failed to flush password: {err}"))?;
        // Close stdin so `su` knows the password has ended.
        drop(stdin);
    }

    let output = child
        .wait_with_output()
        .await
        .map_err(|err| format!("failed waiting on `su`: {err}"))?;

    if !output.status.success() {
        let stderr_summary = summarise_stderr(&output.stderr);
        return Err(match stderr_summary {
            Some(msg) => format!("Authentication failed: {msg}"),
            None => "Authentication failed".to_string(),
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    if stdout.contains(&marker) {
        Ok(())
    } else {
        Err("Authentication succeeded but marker missing".to_string())
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
async fn verify_linux_su(_username: &str, _password: &str) -> Result<(), String> {
    Err("Linux-style su verify is only available on Linux".to_string())
}

#[cfg(target_os = "macos")]
async fn verify_macos(username: &str, password: &str) -> Result<(), String> {
    // `dscl . -authonly <user> <password>` exits 0 on success and 256
    // with "Authentication failed" on stderr when the password is wrong.
    // Passing the password as a CLI argument is unavoidable — `dscl` has
    // no stdin variant.
    let output = Command::new("dscl")
        .args([".", "-authonly", username, password])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|err| format!("failed to spawn `dscl`: {err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let snippet = summarise_stderr(stderr.as_bytes()).unwrap_or_default();
        if snippet.is_empty() {
            Err("Authentication failed".to_string())
        } else {
            Err(snippet)
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
async fn verify_macos(_username: &str, _password: &str) -> Result<(), String> {
    Err("macOS-style dscl verify is only available on macOS".to_string())
}

/// Take the first non-empty line of stderr and trim it to a sane length
/// so the API response never echoes megabytes of PAM debug output.
fn summarise_stderr(stderr: &[u8]) -> Option<String> {
    let s = String::from_utf8_lossy(stderr);
    for line in s.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            if trimmed.len() > 256 {
                return Some(format!("{}…", &trimmed[..256]));
            }
            return Some(trimmed.to_string());
        }
    }
    None
}

fn tmp_path(target: &Path) -> PathBuf {
    let mut name = target.as_os_str().to_owned();
    name.push(".tmp");
    PathBuf::from(name)
}

pub fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cred(id: &str, user: &str, pass: &str) -> Credential {
        Credential {
            id: id.into(),
            username: user.into(),
            password: pass.into(),
            display_name: None,
            last_verified_at: None,
        }
    }

    fn empty_existing() -> HashSet<String> {
        HashSet::new()
    }

    #[test]
    fn validate_rejects_empty_username() {
        let err = validate_credentials(&[cred("a", "", "x")], &empty_existing()).unwrap_err();
        assert!(err.to_string().contains("username"));
    }

    #[test]
    fn validate_rejects_empty_password_for_new_credential() {
        let err = validate_credentials(&[cred("a", "u", "")], &empty_existing()).unwrap_err();
        assert!(err.to_string().contains("password"));
    }

    #[test]
    fn validate_rejects_duplicate_id() {
        let err = validate_credentials(
            &[cred("dup", "u1", "p"), cred("dup", "u2", "p")],
            &empty_existing(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("duplicate"));
    }

    #[test]
    fn validate_accepts_unique() {
        validate_credentials(
            &[cred("a", "u1", "p"), cred("b", "u2", "p")],
            &empty_existing(),
        )
        .unwrap();
    }

    #[test]
    fn validate_allows_existing_credential_without_password() {
        // An entry whose id is already on file may omit its password so the
        // operator does not have to retype it on every round-trip edit.
        let mut existing = HashSet::new();
        existing.insert("a".to_string());
        validate_credentials(&[cred("a", "u1", "")], &existing).unwrap();
    }

    #[test]
    fn validate_mixes_new_and_existing() {
        let mut existing = HashSet::new();
        existing.insert("a".to_string());
        validate_credentials(
            &[cred("a", "u1", ""), cred("b", "u2", "p")],
            &existing,
        )
        .unwrap();
    }

    #[test]
    fn sanitise_strips_last_verified_at() {
        let mut file = CredentialsFile {
            version: 1,
            credentials: vec![Credential {
                id: "a".into(),
                username: "u".into(),
                password: "p".into(),
                display_name: None,
                last_verified_at: Some(1234),
            }],
        };
        file.sanitise_for_update();
        assert_eq!(file.credentials[0].last_verified_at, None);
    }

    #[test]
    fn mark_verified_updates_existing() {
        let mut file = CredentialsFile {
            version: 1,
            credentials: vec![cred("a", "u", "p")],
        };
        file.mark_verified("a", 9999);
        assert_eq!(file.credentials[0].last_verified_at, Some(9999));
    }

    #[test]
    fn mark_verified_is_noop_for_unknown() {
        let mut file = CredentialsFile {
            version: 1,
            credentials: vec![cred("a", "u", "p")],
        };
        file.mark_verified("missing", 9999);
        assert_eq!(file.credentials[0].last_verified_at, None);
    }
}
