//! Server-level lifecycle utilities:
//! - [`cluster`]: multi-process worker management (fork, signal, restart)
//! - [`reuseport`]: `SO_REUSEPORT`-enabled TCP listener builder
//!
//! The platform-specific service install path lives in `crate::service`.
// 多进程 worker / SO_REUSEPORT 依赖 POSIX 信号与 fd，仅 Unix 可用；
// Windows 始终以单进程运行。
#[cfg(unix)]
pub mod cluster;
#[cfg(unix)]
pub mod reuseport;
