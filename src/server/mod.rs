//! Server-level lifecycle utilities:
//! - [`cluster`]: multi-process worker management (fork, signal, restart)
//! - [`reuseport`]: `SO_REUSEPORT`-enabled TCP listener builder
//!
//! The platform-specific service install path lives in `crate::service`.
pub mod cluster;
pub mod reuseport;
