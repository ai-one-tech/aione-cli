//! agent_provider 模块入口。
//!
//! 本模块实现本地智能体扫描/安装、LLM Provider 管理、agent 配置 + 模型映射、
//! 一键切换 Provider 与自动备份。所有变更通过 HTTP API 触发；不引入 WebSocket。

pub mod agents;
pub mod providers;
pub mod provider_models;
pub mod configs;
pub mod bindings;
pub mod mappings;
pub mod backups;
pub mod installations;
pub mod test_runner;
pub mod api;

/// 当前支持的 agent 注册表占位 — 实际定义在 `agents::registry`。
pub const MODULE_NAME: &str = "agent_provider";

/// `Database` 的扩展 trait，提供 agent_provider 相关的便捷入口。
pub trait AgentProviderDb {
    /// 启动期清理 30 天前的 `ap_config_backups`。
    fn cleanup_old_backups(&self) -> anyhow::Result<usize>;
}

impl AgentProviderDb for crate::db::Database {
    fn cleanup_old_backups(&self) -> anyhow::Result<usize> {
        let conn = self.conn()?;
        let n = conn.execute(
            "delete from ap_config_backups where created_at < strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-30 days')",
            [],
        )?;
        Ok(n as usize)
    }
}

#[cfg(test)]
mod tests;