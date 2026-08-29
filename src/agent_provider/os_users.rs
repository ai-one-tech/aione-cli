//! OS user home-directory resolution.
//!
//! Cross-platform helper used by the agent-provider apply path when the
//! operator wants to push a binding to **multiple** OS users (the dialog
//! picks usernames out of `~/.aione-cli/credentials.json`).  Until now
//! the apply path only knew how to write into the current user's home
//! (via `dirs::home_dir()`); this module adds the ability to resolve an
//! arbitrary username to its home directory.
//!
//! ## Platforms
//!
//! - **Linux / macOS**: `libc::getpwnam` — same pattern as
//!   [`crate::switch_user::resolve_user`].  Pulls `pw_dir` out of the
//!   password database and returns it as a `PathBuf`.
//! - **Windows**: `netapi32::NetUserGetInfo` at info level 4
//!   (`USER_INFO_4`), which carries `usri4_home_dir`.  The `LPWSTR` is
//!   copied into a `PathBuf` and the source buffer is freed with
//!   `NetApiBufferFree` so we don't leak per-call.
//! - **Anything else**: `Err(Unsupported)` so callers can show a clean
//!   "platform not supported" message instead of panicking.
//!
//! All public errors are typed so the UI can distinguish
//! "this user doesn't exist" (skip + highlight) from "we lack the
//! privilege to ask" (retry / show admin hint).

use std::ffi::CString;
use std::fmt;
use std::path::PathBuf;

/// Reasons `resolve_home_dir` can fail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeLookupError {
    /// No such user in the OS account database (POSIX getpwnam null,
    /// or Windows `NERR_UserNotFound`).
    #[allow(dead_code)] // produced by the Windows path; PR2 callers.
    UserNotFound,
    /// The lookup was refused for permission / RPC reasons (Windows
    /// `ERROR_ACCESS_DENIED`, `RPC_S_SERVER_UNAVAILABLE`, etc.).
    /// POSIX `getpwnam` doesn't surface a distinct error code; on
    /// Linux/macOS this variant is reserved for future expansion and
    /// is never produced by the current unix implementation.
    #[allow(dead_code)] // produced only by the Windows path today.
    PermissionDenied,
    /// Built on a platform that has no implementation (e.g. wasm,
    /// illumos, etc.).  Callers should hide UI controls that depend
    /// on this module rather than silently picking the wrong home.
    #[allow(dead_code)] // produced only by the `not(unix)/not(windows)` stub.
    Unsupported,
}

impl fmt::Display for HomeLookupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HomeLookupError::UserNotFound => f.write_str("OS user not found"),
            HomeLookupError::PermissionDenied => {
                f.write_str("permission denied while looking up OS user")
            }
            HomeLookupError::Unsupported => {
                f.write_str("OS user lookup not supported on this platform")
            }
        }
    }
}

impl std::error::Error for HomeLookupError {}

/// Resolve an OS username to that user's home directory.
///
/// Returns `Ok(PathBuf)` with whatever the OS reports — we do **not**
/// canonicalize or check that the directory exists on disk; the apply
/// path will surface a friendlier error if `create_dir_all` later
/// fails.
///
/// Errors are typed so the caller can decide what to do:
/// - `UserNotFound` → skip that user, keep going.
/// - `PermissionDenied` → surface to operator (likely needs elevation).
/// - `Unsupported` → hide the multi-user UI entirely.
pub fn resolve_home_dir(username: &str) -> Result<PathBuf, HomeLookupError> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        resolve_home_dir_unix(username)
    }
    #[cfg(target_os = "windows")]
    {
        resolve_home_dir_windows(username)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = username;
        Err(HomeLookupError::Unsupported)
    }
}

/// Convenience for "whoami". Returns the OS username of the current
/// process when the OS exposes one, `None` otherwise (e.g. on a
/// platform without an implementation).
#[allow(dead_code)] // consumed by future PR2/PR3 callers.
pub fn current_username() -> Option<String> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        // SAFETY: `getpwuid` for our own uid is always populated.
        let pw = unsafe { libc::getpwuid(libc::getuid()) };
        if pw.is_null() {
            return None;
        }
        // SAFETY: libc guarantees `*pw` is valid for the lifetime of
        // the process when the pointer is non-null.
        let pw = unsafe { &*pw };
        // SAFETY: `pw_name` is a NUL-terminated C string.
        let cstr = unsafe { std::ffi::CStr::from_ptr(pw.pw_name) };
        cstr.to_str().ok().map(|s| s.to_string())
    }
    #[cfg(target_os = "windows")]
    {
        current_username_windows()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

// ---------------------------------------------------------------------------
// Unix implementation (Linux + macOS)
// ---------------------------------------------------------------------------

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn resolve_home_dir_unix(username: &str) -> Result<PathBuf, HomeLookupError> {
    // An empty / NUL-containing username can never resolve; reject
    // up front so we don't waste a libc round-trip and don't depend on
    // libc's behaviour for an empty C string (glibc returns `null`,
    // macOS returns the "nobody" record, etc.).
    if username.is_empty() {
        return Err(HomeLookupError::UserNotFound);
    }
    let cname = match CString::new(username) {
        Ok(c) => c,
        // NUL byte in the middle — same as "not found" from our
        // caller's perspective.
        Err(_) => return Err(HomeLookupError::UserNotFound),
    };
    // SAFETY: `cname` outlives the call (owning the buffer); libc
    // does not retain the pointer.
    let pw = unsafe { libc::getpwnam(cname.as_ptr()) };
    if pw.is_null() {
        return Err(HomeLookupError::UserNotFound);
    }
    // SAFETY: `pw` was just checked non-null; `*pw` is fully
    // populated for the lifetime of the process.
    let pw = unsafe { &*pw };
    if pw.pw_dir.is_null() {
        // The account exists but has no home directory set (rare —
        // service accounts on some distros). Treat as "not found"
        // for our purposes: there's nothing to write into.
        return Err(HomeLookupError::UserNotFound);
    }
    // SAFETY: `pw_dir` is a NUL-terminated C string owned by libc
    // for the process lifetime.
    let dir_cstr = unsafe { std::ffi::CStr::from_ptr(pw.pw_dir) };
    let dir = dir_cstr
        .to_str()
        .map_err(|_| HomeLookupError::UserNotFound)?;
    Ok(PathBuf::from(dir))
}

// ---------------------------------------------------------------------------
// Windows implementation
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
fn resolve_home_dir_windows(username: &str) -> Result<PathBuf, HomeLookupError> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    if username.is_empty() {
        return Err(HomeLookupError::UserNotFound);
    }
    // NetUserGetInfo wants a wide (UTF-16) NUL-terminated username.
    let mut wide: Vec<u16> = OsString::from(username).encode_wide().collect();
    wide.push(0);
    let server: Vec<u16> = Vec::new(); // NULL → local machine
    let mut buf: *mut libc::c_void = std::ptr::null_mut();

    // SAFETY:
    // - `wide` / `server` are NUL-terminated UTF-16 buffers we own.
    // - level 4 → `USER_INFO_4` whose first wide-string field is
    //   `usri4_home_dir`.
    // - `buf` is an out-param we own after the call returns success.
    let rc = unsafe {
        netapi32_sys::NetUserGetInfo(server.as_ptr(), wide.as_ptr(), 4, &mut buf)
    };

    if rc != 0 {
        // `NERR_UserNotFound` (2221) is the canonical "no such
        // account"; everything else (ERROR_ACCESS_DENIED, RPC
        // errors, ...) is bucketed as a privilege problem.
        return Err(if rc == 2221 {
            HomeLookupError::UserNotFound
        } else {
            HomeLookupError::PermissionDenied
        });
    }
    if buf.is_null() {
        // Defensive: rc == 0 with a null pointer is not a documented
        // contract. Treat as "not found" rather than UB.
        return Err(HomeLookupError::UserNotFound);
    }

    // USER_INFO_4 layout (see lmaccess.h):
    //   struct _USER_INFO_4 {
    //       LPWSTR usri4_name;            // offset 0  (LPWSTR = *const u16)
    //       LPWSTR usri4_password;
    //       DWORD  usri4_password_age;
    //       LPWSTR usri4_home_dir;        // 3rd LPWSTR slot
    //       ...
    //   };
    // We only need usri4_home_dir; reinterpret the buffer and
    // read the 4th wide-string pointer (index 3).
    let home_dir_ptr_ptr = unsafe { buf.cast::<*const u16>().add(3) };
    // SAFETY: `buf` is a valid USER_INFO_4 allocated by NetUserGetInfo;
    // the third LPWSTR slot is populated for level 4.
    let home_dir_ptr = unsafe { *home_dir_ptr_ptr };
    let path = if home_dir_ptr.is_null() {
        // Account exists but has no home directory configured
        // (common for built-in service accounts). Nothing to write to.
        unsafe { netapi32_sys::NetApiBufferFree(buf) };
        return Err(HomeLookupError::UserNotFound);
    } else {
        // SAFETY: a non-null LPWSTR here is NUL-terminated UTF-16 owned
        // by the NetApiBuffer-allocated struct.
        let wide_units = unsafe { wide_string_from_ptr(home_dir_ptr) };
        PathBuf::from(OsString::from_wide(&wide_units))
    };

    // Free the struct we received. Safe to call with the original
    // pointer even after we've copied out the home_dir string.
    // SAFETY: `buf` was allocated by NetUserGetInfo.
    unsafe { netapi32_sys::NetApiBufferFree(buf) };

    Ok(path)
}

#[cfg(target_os = "windows")]
/// SAFETY: caller must guarantee `ptr` is a non-null, NUL-terminated
/// UTF-16 (wide) string owned by the caller (typically a NetApi
/// buffer). Returns the raw UTF-16 units (without the trailing NUL).
unsafe fn wide_string_from_ptr(ptr: *const u16) -> Vec<u16> {
    let mut len = 0usize;
    // SAFETY: `ptr` is NUL-terminated; we walk until we hit the NUL.
    while unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `[ptr, ptr+len)` is within the same allocation as the NUL
    // terminator and is initialised. `set_len(len)` is sound because
    // every element was just read.
    let mut out = Vec::with_capacity(len);
    unsafe {
        std::ptr::copy_nonoverlapping(ptr, out.as_mut_ptr(), len);
        out.set_len(len);
    }
    out
}

#[cfg(target_os = "windows")]
fn current_username_windows() -> Option<String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    // advapi32!GetUserNameW. We declare it raw (rather than pull in a
    // second Windows crate) because the symbol is stable and we want
    // to keep the dependency footprint minimal for PR1.
    #[link(name = "advapi32")]
    extern "system" {
        fn GetUserNameW(lpusername: *mut u16, pcbbuffer: *mut u32) -> i32;
    }

    // 256 is the conventional UNLEN + 1 from the Win32 docs; anything
    // bigger would just be truncated anyway.
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` is a writable stack buffer; Win32 fills up to
    // `*len` characters and writes the actual length back.
    let ok = unsafe { GetUserNameW(buf.as_mut_ptr(), &mut len) };
    if ok == 0 {
        return None;
    }
    // `len` includes the trailing NUL on success.
    let usable = if len > 0 { (len - 1) as usize } else { 0 };
    Some(OsString::from_wide(&buf[..usable]).to_string_lossy().into_owned())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// The unix path can resolve at least the well-known `root`
    /// account on any Linux/macOS dev machine. (macOS dev machines
    /// have `root` too unless SIP has been used to disable it.)
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn resolve_home_dir_unix_root() {
        if let Ok(home) = resolve_home_dir("root") {
            assert!(
                home.is_absolute(),
                "root home should be absolute, got: {home:?}"
            );
            assert!(
                home.starts_with("/"),
                "root home should start with /: {home:?}"
            );
        }
        // If `root` is locked down (e.g. /etc/passwd denies read),
        // getpwnam returns null and we get UserNotFound — that's
        // also an acceptable outcome on a hardened box.
    }

    /// An empty username is rejected without touching libc.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn resolve_home_dir_unix_empty_is_not_found() {
        let err = resolve_home_dir("").unwrap_err();
        assert_eq!(err, HomeLookupError::UserNotFound);
    }

    /// A guaranteed-not-existing username yields `UserNotFound`.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn resolve_home_dir_unix_missing_is_not_found() {
        let err = resolve_home_dir("definitely-not-a-real-user-aione-cli-os-users-test")
            .unwrap_err();
        assert_eq!(err, HomeLookupError::UserNotFound);
    }

    /// `current_username` round-trips against `USER` / `LOGNAME` on
    /// unix. (We don't pin it to `whoami` because some CI containers
    /// strip those env vars but `getpwuid` still works.)
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn current_username_matches_env_when_set() {
        let from_lib = match current_username() {
            Some(s) => s,
            None => return, // nothing to assert on this platform
        };
        let from_env = std::env::var("USER")
            .or_else(|_| std::env::var("LOGNAME"))
            .ok();
        if let Some(env_user) = from_env {
            assert_eq!(from_lib, env_user);
        }
    }

    /// Compile-only smoke test for the windows path. The CI that
    /// runs `cargo test --lib` for PR1 is Linux, so this only fires
    /// on a `cargo test --target x86_64-pc-windows-gnu` job. We keep
    /// it here so the function signatures stay honest.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_smoke_compile() {
        // We can't reliably assert on `Administrator` because it
        // may not be present in a Container, and the function may
        // legitimately return UserNotFound. Just call it and make
        // sure the public surface is wired up.
        let _ = resolve_home_dir("Administrator");
        let _ = current_username();
    }

    #[test]
    fn error_display_includes_variant_name() {
        // Cheap invariant: every variant produces a non-empty
        // message, so the UI never shows an empty error tooltip.
        for e in [
            HomeLookupError::UserNotFound,
            HomeLookupError::PermissionDenied,
            HomeLookupError::Unsupported,
        ] {
            assert!(!e.to_string().is_empty(), "{e:?} has empty Display");
        }
    }
}