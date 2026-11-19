//! Build a TCP listener with `SO_REUSEPORT` so multiple worker processes
//! can bind the same address simultaneously.
//!
//! Without this crate pulling in `socket2`, we drive `libc::socket` /
//! `setsockopt` / `bind` / `listen` directly. The resulting fd is wrapped
//! in `std::net::TcpListener` (and then handed to tokio at the call site).
//!
//! If `SO_REUSEPORT` is unavailable (kernel < 3.9 or some BSD variants)
//! the bind is allowed to succeed once but subsequent workers will fail.
//! Callers should detect that situation and degrade to a single worker.

use std::io;
use std::mem;
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::os::unix::io::FromRawFd;

/// Build a TCP listener bound to `addr` with `SO_REUSEPORT` and
/// `SO_REUSEADDR` enabled. Returns the ready-to-listen std descriptor;
/// callers wrap it in `tokio::net::TcpListener::from_std`.
pub fn build_reuseport_listener(addr: SocketAddr) -> io::Result<TcpListener> {
    let fd = unsafe { create_socket(addr)? };
    unsafe {
        set_socket_option(fd, libc::SOL_SOCKET, libc::SO_REUSEPORT)?;
        set_socket_option(fd, libc::SOL_SOCKET, libc::SO_REUSEADDR)?;
        bind_socket(fd, addr)?;
    }
    // backlog of 128 matches the value axum's `TcpListener::bind` would
    // request on Linux.
    let rc = unsafe { libc::listen(fd, 128) };
    if rc < 0 {
        let err = io::Error::last_os_error();
        unsafe {
            libc::close(fd);
        }
        return Err(err);
    }
    Ok(unsafe { TcpListener::from_raw_fd(fd) })
}

/// Create the underlying socket file descriptor.
unsafe fn create_socket(addr: SocketAddr) -> io::Result<i32> {
    let domain = match addr.ip() {
        IpAddr::V4(_) => libc::AF_INET,
        IpAddr::V6(_) => libc::AF_INET6,
    };
    // SOCK_NONBLOCK / SOCK_CLOEXEC are Linux-only (libc has no SOCK_NONBLOCK on
    // macOS), so both flags are applied via fcntl after socket() for portability.
    let fd = libc::socket(domain, libc::SOCK_STREAM, 0);
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // Set FD_CLOEXEC so child processes don't inherit this socket.
    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
    let flags = libc::fcntl(fd, libc::F_GETFL);
    if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
        let err = io::Error::last_os_error();
        libc::close(fd);
        return Err(err);
    }
    Ok(fd)
}

unsafe fn set_socket_option(fd: i32, level: libc::c_int, optname: libc::c_int) -> io::Result<()> {
    let optval: libc::c_int = 1;
    let rc = libc::setsockopt(
        fd,
        level,
        optname,
        &optval as *const _ as *const libc::c_void,
        mem::size_of::<libc::c_int>() as libc::socklen_t,
    );
    if rc < 0 {
        let err = io::Error::last_os_error();
        libc::close(fd);
        return Err(err);
    }
    Ok(())
}

/// Bind the freshly created socket to `addr`. Supports both IPv4 and IPv6.
unsafe fn bind_socket(fd: i32, addr: SocketAddr) -> io::Result<()> {
    match addr {
        SocketAddr::V4(v4) => {
            // `sin_len` only exists on BSD-derived stacks (macOS, the
            // BSDs); glibc/musl on Linux omit it, so the field is gated
            // by cfg to keep the build green across both targets.
            let sin = libc::sockaddr_in {
                sin_family: libc::AF_INET as libc::sa_family_t,
                sin_port: v4.port().to_be(),
                sin_addr: libc::in_addr {
                    s_addr: u32::from_ne_bytes(v4.ip().octets()),
                },
                sin_zero: [0; 8],
                #[cfg(any(
                    target_os = "macos",
                    target_os = "ios",
                    target_os = "tvos",
                    target_os = "watchos",
                    target_os = "freebsd",
                    target_os = "dragonfly",
                    target_os = "openbsd",
                    target_os = "netbsd"
                ))]
                sin_len: 0,
            };
            let rc = libc::bind(
                fd,
                &sin as *const _ as *const libc::sockaddr,
                mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
            );
            if rc < 0 {
                let err = io::Error::last_os_error();
                libc::close(fd);
                return Err(err);
            }
            Ok(())
        }
        SocketAddr::V6(v6) => {
            // `sin6_len` mirrors the BSD-only `sin_len` above; see the
            // matching comment in the V4 branch for the rationale.
            let sin6 = libc::sockaddr_in6 {
                sin6_family: libc::AF_INET6 as libc::sa_family_t,
                sin6_port: v6.port().to_be(),
                sin6_flowinfo: 0,
                sin6_addr: libc::in6_addr {
                    s6_addr: v6.ip().octets(),
                },
                sin6_scope_id: v6.scope_id(),
                #[cfg(any(
                    target_os = "macos",
                    target_os = "ios",
                    target_os = "tvos",
                    target_os = "watchos",
                    target_os = "freebsd",
                    target_os = "dragonfly",
                    target_os = "openbsd",
                    target_os = "netbsd"
                ))]
                sin6_len: 0,
            };
            let rc = libc::bind(
                fd,
                &sin6 as *const _ as *const libc::sockaddr,
                mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t,
            );
            if rc < 0 {
                let err = io::Error::last_os_error();
                libc::close(fd);
                return Err(err);
            }
            Ok(())
        }
    }
}
