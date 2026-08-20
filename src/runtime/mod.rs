//! Runtime-internal subsystems that live outside the request/response
//! cycle: periodic sampling for diagnostics, future hooks for cross-cutting
//! concerns.
pub mod sampler;
