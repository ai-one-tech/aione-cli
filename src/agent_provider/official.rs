//! 官方提供商：让 agent 恢复到该 CLI 工具的出厂默认配置。
//!
//! 注册表是 `&'static` 常量。两类用法：
//!
//! - **种子数据**：`seed_official_providers`（在 [`crate::agent_provider::providers`]
//!   与 [`crate::db`] 的 migrate 路径里）遍历
//!   [`OFFICIAL_PROVIDER_REGISTRY`] 把 4 条官方 provider upsert 到
//!   `ap_providers`。DB 是 providers 的单一来源 —— `list_providers` /
//!   `get_provider` 不再做虚拟行注入。
//! - **apply 渲染**：`apply_binding` / `multi_user_apply` / `preview` 在
//!   `provider.kind == Official` 时调用 [`render_official_config`]
//!   得到落盘内容（最小化配置 / 删除文件 / 不支持）。这条路径不查
//!   DB 行的 `base_url` / `api_key`，因此即使前端编辑过官方行的
//!   base_url，apply 仍写 `OFFICIAL_DEFAULT_*` 字面量 —— 这与
//!   「恢复官方 = 出厂默认」语义一致。
//!
//! 各 agent「官方」策略（与 cc-switch 的 `isOfficial: true` 预设同款行为）：
//!
//! - `claude-code/settings` → `Write("{\"env\":{}}", Json)`：保留文件、清空 env
//! - `codex/config`         → `Write("", Toml)`：空 TOML（codex CLI 用 OAuth/自家登录）
//! - `codex/auth`           → `Write("{\"OPENAI_API_KEY\":\"\",\"auth_mode\":\"apikey\"}", Json)`
//! - `gemini-cli/settings`  → `Delete`：FAQ 明确「恢复官方 = 删除 settings.json」
//! - `hermes/config`        → `Write("{}", Json)`
//! - 其它                   → `Unsupported`（apply 时跳过 + per_target.status="skipped"）

use crate::agent_provider::configs::ConfigFormat;
use crate::agent_provider::providers::Protocol;

// --- 官方默认配置字面量（refresh seed 与官方 render 策略共享同一份字符串）---
//
// 这些常量是「单一字面量源」：refresh 端点用它们把 builtin agent 的官方默认
// seed 进 `ap_agent_configs`；`render_official_config` 在「恢复官方」切换时
// 也用同一份字面量。两处必须保持同步（任何一边改了会让另一边的语义漂移），
// 所以放在 `pub const` 里集中管理。

/// claude-code/settings 的官方默认内容（保留文件、清空 env）。
pub const OFFICIAL_DEFAULT_CLAUDE_SETTINGS: &str = r#"{"env":{}}"#;

/// codex/auth 的官方默认内容（空 api_key + apikey 模式占位）。
pub const OFFICIAL_DEFAULT_CODEX_AUTH: &str = r#"{"OPENAI_API_KEY":"","auth_mode":"apikey"}"#;

/// codex/config 的官方默认内容（空 TOML —— codex CLI 用 OAuth/自家登录）。
pub const OFFICIAL_DEFAULT_CODEX_CONFIG: &str = "";

/// gemini-cli/settings 的官方默认内容（空 JSON object；apply 走 Delete 分支）。
pub const OFFICIAL_DEFAULT_GEMINI_SETTINGS: &str = "{}";

/// hermes/config 的官方默认内容（空 JSON object）。
pub const OFFICIAL_DEFAULT_HERMES_CONFIG: &str = "{}";

/// 官方 provider 的静态描述（不入 DB，列表接口按需注入）。
// Wired in Task 3: providers 列表注入虚拟行；Task 4: binding apply 解析 agent/protocol.
#[allow(dead_code)]
pub struct OfficialProviderSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub agent_id: &'static str,
    pub protocol: Protocol,
    pub website: &'static str,
}

/// 四个内置 agent 各对应一个官方 provider，id 以 `official:` 前缀与自定义
/// provider 的 UUID 区分。
// Wired in Task 3: providers 列表注入 + 写路径守卫.
#[allow(dead_code)]
pub const OFFICIAL_PROVIDER_REGISTRY: &[OfficialProviderSpec] = &[
    OfficialProviderSpec {
        id: "official:claude-code",
        display_name: "Claude Code Official",
        agent_id: "claude-code",
        protocol: Protocol::Anthropic,
        website: "https://www.anthropic.com/claude-code",
    },
    OfficialProviderSpec {
        id: "official:codex",
        display_name: "Codex Official",
        agent_id: "codex",
        protocol: Protocol::Openai,
        website: "https://chatgpt.com/codex",
    },
    OfficialProviderSpec {
        id: "official:gemini-cli",
        display_name: "Gemini CLI Official",
        agent_id: "gemini-cli",
        protocol: Protocol::Gemini,
        website: "https://github.com/google-gemini/gemini-cli",
    },
    OfficialProviderSpec {
        id: "official:hermes",
        display_name: "Hermes Official",
        agent_id: "hermes",
        protocol: Protocol::Custom,
        website: "",
    },
];

/// 恢复官方配置时对单个目标文件的处置方式。
// Wired in Task 4-7: binding apply / preview / multi-user apply.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq)]
pub enum OfficialRender {
    /// 落盘最小化内容（覆盖现有文件）
    Write(String, ConfigFormat),
    /// 删除目标文件
    Delete,
    /// (agent, role) 组合无官方策略 → apply 时跳过
    Unsupported,
}

/// 按 (agent_id, role) 解析官方策略。未覆盖的组合返回
/// [`OfficialRender::Unsupported`]，由调用方跳过而非报错。
///
/// 字面量引用 [`OFFICIAL_DEFAULT_*`] 常量 —— 与 refresh seed 路径共享同一份
/// 字符串源，避免两处漂移。
// Wired in Task 4-7: binding apply / preview / multi-user apply.
#[allow(dead_code)]
pub fn render_official_config(agent_id: &str, role: &str) -> OfficialRender {
    match (agent_id, role) {
        ("claude-code", "settings") => OfficialRender::Write(
            OFFICIAL_DEFAULT_CLAUDE_SETTINGS.to_string(),
            ConfigFormat::Json,
        ),
        ("codex", "config") => OfficialRender::Write(
            OFFICIAL_DEFAULT_CODEX_CONFIG.to_string(),
            ConfigFormat::Toml,
        ),
        ("codex", "auth") => OfficialRender::Write(
            OFFICIAL_DEFAULT_CODEX_AUTH.to_string(),
            ConfigFormat::Json,
        ),
        ("gemini-cli", "settings") => OfficialRender::Delete,
        ("hermes", "config") => OfficialRender::Write(
            OFFICIAL_DEFAULT_HERMES_CONFIG.to_string(),
            ConfigFormat::Json,
        ),
        _ => OfficialRender::Unsupported,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_provider::configs::ConfigFormat;

    #[test]
    fn render_claude_settings_clears_env() {
        let r = render_official_config("claude-code", "settings");
        match r {
            OfficialRender::Write(content, ConfigFormat::Json) => {
                assert_eq!(content, r#"{"env":{}}"#);
            }
            _ => panic!("expected Write Json"),
        }
    }

    #[test]
    fn render_codex_config_is_empty_string() {
        let r = render_official_config("codex", "config");
        match r {
            OfficialRender::Write(content, ConfigFormat::Toml) => {
                assert_eq!(content, "");
            }
            _ => panic!("expected Write empty Toml"),
        }
    }

    #[test]
    fn render_codex_auth_writes_empty_template() {
        let r = render_official_config("codex", "auth");
        match r {
            OfficialRender::Write(content, ConfigFormat::Json) => {
                let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
                assert_eq!(parsed["OPENAI_API_KEY"], "");
                assert_eq!(parsed["auth_mode"], "apikey");
            }
            _ => panic!("expected Write Json"),
        }
    }

    #[test]
    fn render_gemini_settings_is_delete() {
        let r = render_official_config("gemini-cli", "settings");
        assert!(matches!(r, OfficialRender::Delete));
    }

    #[test]
    fn render_hermes_config_writes_empty_json() {
        let r = render_official_config("hermes", "config");
        match r {
            OfficialRender::Write(content, ConfigFormat::Json) => assert_eq!(content, "{}"),
            _ => panic!("expected Write Json"),
        }
    }

    #[test]
    fn render_unknown_combination_is_unsupported() {
        assert!(matches!(
            render_official_config("claude-code", "auth"),
            OfficialRender::Unsupported
        ));
        assert!(matches!(
            render_official_config("unknown", "settings"),
            OfficialRender::Unsupported
        ));
    }

    #[test]
    fn registry_has_four_official_providers() {
        assert_eq!(OFFICIAL_PROVIDER_REGISTRY.len(), 4);
        let ids: Vec<&str> = OFFICIAL_PROVIDER_REGISTRY.iter().map(|s| s.id).collect();
        assert!(ids.contains(&"official:claude-code"));
        assert!(ids.contains(&"official:codex"));
        assert!(ids.contains(&"official:gemini-cli"));
        assert!(ids.contains(&"official:hermes"));
    }
}
