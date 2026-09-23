//! agent_provider 模块入口。
//!
//! 本模块实现本地智能体扫描/安装、LLM Provider 管理、agent 配置 + 模型映射、
//! 一键切换 Provider 与自动备份。所有变更通过 HTTP API 触发；不引入 WebSocket。

pub mod agents;
pub mod api;
pub mod backups;
pub mod baseline_refresh;
pub mod bindings;
pub mod configs;
pub mod installations;
pub mod latest_version;
pub mod mappings;
pub mod merge;
pub mod multi_user_apply;
pub mod official;
pub mod os_users;
pub mod preview;
pub mod provider_models;
pub mod providers;
pub mod rig_provider;
pub mod scheduler;
pub mod test_runner;

#[cfg(test)]
mod tests;
