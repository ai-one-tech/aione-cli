//! Spawn-time user switching for Action shell children.
//!
//! All logic in this module is POSIX-only. On Windows the helper
//! compiles to a stub that returns an "unsupported" error so the call
//! sites stay straightforward.
//!
//! ## Threat model
//!
//! We deliberately refuse to switch to uid 0 — even a typo in the
//! credentials file must not be able to silently run an Action as root.
//! The startup root check in `main::serve` already gates the whole
//! feature on the service running as uid 0; refusing to *target* root
//! keeps the blast radius of any frontend compromise to non-root users
//! the operator explicitly listed in `credentials.json`.

#[cfg(unix)]
use std::ffi::CString;

use anyhow::anyhow;

/// Minimal subset of the resolved OS user that callers need in order to
/// spawn a child (just the uid and a label for logging). Home/shell are
/// resolved lazily by the spawn path when (and if) they become
/// necessary; we don't pay for them here.
#[derive(Debug, Clone)]
pub struct ResolvedUser {
    pub username: String,
    #[cfg(unix)]
    pub uid: libc::uid_t,
    #[cfg(not(unix))]
    pub uid: u32,
}

/// Lookup an OS user by name. Returns a precise error so the run
/// endpoint can surface "user foo not found" verbatim.
#[cfg(unix)]
pub fn resolve_user(username: &str) -> anyhow::Result<ResolvedUser> {
    let cname = CString::new(username)
        .map_err(|_| anyhow!("invalid username (contains NUL): {username:?}"))?;
    let pw = unsafe { libc::getpwnam(cname.as_ptr()) };
    if pw.is_null() {
        return Err(anyhow!("user {username} not found"));
    }
    // SAFETY: `pw` was just checked non-null; libc guarantees
    // `*pw` is fully populated for the lifetime of the process.
    let pw = unsafe { &*pw };
    if pw.pw_uid == 0 {
        return Err(anyhow!("switching to root is not allowed"));
    }
    Ok(ResolvedUser {
        username: username.to_string(),
        uid: pw.pw_uid,
    })
}

/// On non-unix platforms `resolve_user` is a stub. The run path in
/// `action::run` checks these errors and short-circuits without
/// touching the spawn call.
#[cfg(not(unix))]
pub fn resolve_user(_username: &str) -> anyhow::Result<ResolvedUser> {
    Err(anyhow!("user switching is not supported on this platform"))
}
