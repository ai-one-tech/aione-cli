//! Agent ↔ Provider 绑定 + 应用到文件系统。
//!
//! 一键切换（`apply_binding`）的核心路径：
//! 1. 读 binding 请求 (provider_id, default_model_id)
//! 2. 读 agent 所有 configs + 当前 provider
//! 3. 对每个 config：先备份原内容（reason='switch'）→ 渲染占位符 →
//!    落盘到 builtin 路径 → 更新 db content（同步状态）
//! 4. UPSERT `ap_agent_provider_bindings`
//!
//! `current_binding_renders` 给 `backups.rs` 的每日定时循环复用：
//! 重新计算所有 binding 当前应渲染的内容，存档 reason='scheduled'。
//!
//! builtin agent 的目标路径写在 [`builtin_target_paths`]，与 cc-switch /
//! aione-cli 习惯一致；`target_path_for` 是为未来"自定义路径"留的钩子。
//!
//! 路径解析的形态有三种，**按调用场景选**：
//! - [`builtin_target_paths`] — 写**当前用户**的 home（`dirs::home_dir()`）。
//!   单用户流（API 落盘、daily backup）用这个。
//! - [`builtin_target_paths_unix`] / [`builtin_target_paths_windows`] —
//!   接受一个 `&Path` 作为 home 根，PR1 引入，给 per-user 流复用。
//! - [`target_path_for_user`] — 直接传用户名，内部走
//!   [`crate::agent_provider::os_users::resolve_home_dir`]，
//!   给出多用户 apply 的入口。

use crate::agent_provider::backups::{record_backup, NewBackup};
use crate::agent_provider::configs::{
    hash_content, list_configs, render, upsert_config, ConfigFormat, UpsertConfig,
};
use crate::agent_provider::mappings::{list_mappings, mappings_to_lookup};
use crate::agent_provider::providers::get_provider;
use crate::db::Database;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Binding {
    pub agent_id: String,
    pub provider_id: String,
    pub default_model_id: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
// Wired in Task 11: HTTP API layer (apply binding request body).
#[allow(dead_code)]
pub struct ApplyBindingRequest {
    pub provider_id: String,
    pub default_model_id: String,
}

#[derive(Debug, Clone, Serialize)]
// Wired in Task 11: HTTP API layer (apply binding response body).
#[allow(dead_code)]
pub struct ApplyBindingResult {
    pub binding: Binding,
    pub rendered_files: Vec<RenderedFile>,
}

#[derive(Debug, Clone, Serialize)]
// Wired in Task 11: HTTP API layer (rendered file preview in apply response).
// `content` is populated by `apply_binding` (for the response payload) and by
// `preview::render_configs` (for the dry-run preview endpoint); both paths
// guarantee the field is set so serde consumers can rely on it being present.
#[allow(dead_code)]
pub struct RenderedFile {
    pub role: String,
    pub path: String,
    /// Rendered file content (after `{{KEY}}` substitution). Included so the
    /// front-end can show an inline preview without a second request. The
    /// apply path stores this in `ap_agent_configs.content`; the preview path
    /// computes it without touching disk.
    pub content: String,
    pub content_hash: String,
}

// Wired in Task 11: HTTP API layer (single binding lookup).
#[allow(dead_code)]
pub fn get_binding(db: &Database, agent_id: &str) -> anyhow::Result<Option<Binding>> {
    let conn = db.conn()?;
    let res = conn
        .query_row(
            "select agent_id, provider_id, default_model_id, updated_at \
             from ap_agent_provider_bindings where agent_id = ?1",
            [agent_id],
            |r| {
                Ok(Binding {
                    agent_id: r.get(0)?,
                    provider_id: r.get(1)?,
                    default_model_id: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            },
        )
        .ok();
    Ok(res)
}

/// 计算"当前每个 binding 对应 (agent, role) 应渲染出来的内容"。
/// 给 `backups::run_scheduled_backup` 复用：定时备份就是把这里的结果写表。
///
/// JOIN 路径：`ap_agent_provider_bindings` × `ap_agent_configs` × `ap_providers`，
/// 对每个 (agent, role) 构造 ctx（BASE_URL / API_KEY / MODEL = default_model_id）
/// 并 `render`。
// Wired in Task 8: backups scheduled loop (already called).
#[allow(dead_code)]
pub fn current_binding_renders(
    db: &Database,
) -> anyhow::Result<Vec<(String, String, ConfigFormat, String)>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select b.agent_id, c.role, c.format, c.content, p.base_url, p.api_key, b.default_model_id \
         from ap_agent_provider_bindings b \
         join ap_agent_configs c on c.agent_id = b.agent_id \
         join ap_providers p on p.id = b.provider_id",
    )?;
    let rows = stmt.query_map([], |r| {
        let format: String = r.get(2)?;
        let parsed = ConfigFormat::parse(&format).map_err(|e| {
            rusqlite::Error::ToSqlConversionFailure(
                format!("invalid format in ap_agent_configs row: {e}").into(),
            )
        })?;
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            parsed,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (agent_id, role, format, content, base_url, api_key, default_model) = row?;
        let mut ctx = std::collections::HashMap::new();
        ctx.insert("BASE_URL", base_url.as_str());
        ctx.insert("API_KEY", api_key.as_str());
        ctx.insert("MODEL", default_model.as_str());
        let rendered = render(&content, &ctx);
        out.push((agent_id, role, format, rendered));
    }
    Ok(out)
}

/// 一键切换：渲染 + 备份 + 落盘 + 更新 binding。
///
/// 流程：
/// 1. 读 provider（base_url / api_key）
/// 2. 读 agent 所有 configs + 所有 mappings
/// 3. 对每个 config：
///    - 备份原内容（reason='switch'，同日幂等）
///    - 解析 default_model_id：若 mappings 里有 (source_model == default_model_id)，
///      使用映射的 target_model；否则直接用 default_model_id
///    - 构造 ctx（BASE_URL / API_KEY / MODEL）→ render → hash
///    - 通过 `target_path_for` 找 builtin 路径 → 创建父目录 → 写文件
///    - `upsert_config` 同步 db content
///    - 追加一条 RenderedFile
/// 4. UPSERT binding 表
///
/// 若 agent 没有 builtin 路径（`target_path_for` 返回 None），当前 cfg 报错
/// 短路返回；调用方负责先配好 AGENT_REGISTRY。
// Wired in Task 11: HTTP API layer (POST apply binding endpoint).
#[allow(dead_code)]
pub fn apply_binding(
    db: &Database,
    agent_id: &str,
    req: ApplyBindingRequest,
) -> anyhow::Result<ApplyBindingResult> {
    let provider = get_provider(db, &req.provider_id)?;
    let configs = list_configs(db, agent_id)?;
    let mappings = list_mappings(db, agent_id)?;
    let lookup = mappings_to_lookup(&mappings);

    let mut rendered_files = Vec::new();
    for cfg in &configs {
        // 备份切换前的内容（record_backup 内同日幂等）
        let _ = record_backup(
            db,
            NewBackup {
                agent_id: cfg.agent_id.clone(),
                role: cfg.role.clone(),
                format: cfg.format.clone(),
                content: cfg.content.clone(),
                reason: "switch".into(),
                target_user: None,
            },
        )?;

        // 模型解析：mapping source 命中 → 用 target；否则原样
        let (resolved_model, _extra) = lookup
            .get(&req.default_model_id)
            .cloned()
            .unwrap_or_else(|| (req.default_model_id.clone(), None));

        let mut ctx = std::collections::HashMap::new();
        ctx.insert("BASE_URL", provider.base_url.as_str());
        ctx.insert("API_KEY", provider.api_key.as_str());
        ctx.insert("MODEL", resolved_model.as_str());
        let rendered = render(&cfg.content, &ctx);
        let content_hash = hash_content(&rendered);

        // 落盘（builtin 路径由 `target_path_for` 解析）
        let path = target_path_for(agent_id, &cfg.role).ok_or_else(|| {
            anyhow::anyhow!(
                "no filesystem path configured for agent '{agent_id}' role '{}'",
                cfg.role
            )
        })?;
        if let Some(parent) = std::path::Path::new(&path).parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, &rendered)?;

        // 同步 db（保持 content 与磁盘一致）
        upsert_config(
            db,
            agent_id,
            UpsertConfig {
                role: cfg.role.clone(),
                format: cfg.format.as_str().into(),
                content: rendered.clone(),
                expected_version: None,
            },
        )?;

        rendered_files.push(RenderedFile {
            role: cfg.role.clone(),
            path,
            content: rendered,
            content_hash,
        });
    }

    // UPSERT binding
    let now = chrono::Utc::now().to_rfc3339();
    db.conn()?.execute(
        "insert into ap_agent_provider_bindings (agent_id, provider_id, default_model_id, updated_at) \
         values (?1, ?2, ?3, ?4) \
         on conflict(agent_id) do update set provider_id = excluded.provider_id, \
         default_model_id = excluded.default_model_id, updated_at = excluded.updated_at",
        rusqlite::params![agent_id, req.provider_id, req.default_model_id, now],
    )?;

    Ok(ApplyBindingResult {
        binding: Binding {
            agent_id: agent_id.into(),
            provider_id: req.provider_id,
            default_model_id: req.default_model_id,
            updated_at: now,
        },
        rendered_files,
    })
}

/// builtin agent 的文件系统路径约定。
/// 本期 hard-code（与 cc-switch / aione-cli 习惯一致）：
/// - claude-code: ~/.claude/settings.json
/// - codex:        ~/.codex/auth.json + ~/.codex/config.toml
/// - gemini-cli:   ~/.gemini/settings.json
/// - hermes:       ~/.hermes/config.json
///
/// 使用 `dirs::home_dir()` 解析 `~`，尊重 `$HOME`（测试可通过 `set_var("HOME", tmp)`
/// 隔离落盘路径）。
///
/// 平台分支是**实现细节**：返回值与 OS 约定一致（`/` on unix，`\` on
/// windows）；调用方永远拿字符串。
// Wired in Task 11: HTTP API layer (path preview for UI).
#[allow(dead_code)]
pub fn builtin_target_paths(agent_id: &str, role: &str) -> Option<String> {
    let home = dirs::home_dir()?;
    builtin_target_paths_for(agent_id, role, &home)
}

/// Resolve `(agent_id, role)` against a caller-provided home directory.
/// Unix builds use `/` separators; Windows builds use `\`. The
/// `(agent_id, role) → relative-suffix` table is the same on both
/// platforms — only the join separator changes.
#[allow(dead_code)] // consumed by PR2's multi-user apply path.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn builtin_target_paths_unix(
    agent_id: &str,
    role: &str,
    user_home: &Path,
) -> Option<String> {
    let rel = builtin_target_relpath(agent_id, role)?;
    let home = user_home.to_str()?;
    Some(format!("{home}/{rel}"))
}

#[allow(dead_code)] // consumed by PR2's multi-user apply path.
#[cfg(target_os = "windows")]
pub fn builtin_target_paths_windows(
    agent_id: &str,
    role: &str,
    user_home: &Path,
) -> Option<String> {
    let rel = builtin_target_relpath(agent_id, role)?;
    let home = user_home.to_str()?;
    Some(format!("{home}\\{rel}"))
}

/// `(agent_id, role) → relative-path-suffix` mapping. Single source
/// of truth used by every variant of `builtin_target_paths*`. The
/// platform-specific variants append either `/` (POSIX) or `\`
/// (Win32) when joining the home directory and this suffix.
fn builtin_target_relpath(agent_id: &str, role: &str) -> Option<&'static str> {
    match (agent_id, role) {
        ("claude-code", "settings") => Some(".claude/settings.json"),
        ("codex", "auth") => Some(".codex/auth.json"),
        ("codex", "config") => Some(".codex/config.toml"),
        ("gemini-cli", "settings") => Some(".gemini/settings.json"),
        ("hermes", "config") => Some(".hermes/config.json"),
        _ => None,
    }
}

/// Single dispatch point for `builtin_target_paths` and the per-OS
/// per-home helpers. Keeps the cfg-branching in one place so adding a
/// new OS later is a one-liner.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn builtin_target_paths_for(agent_id: &str, role: &str, home: &Path) -> Option<String> {
    builtin_target_paths_unix(agent_id, role, home)
}

#[cfg(target_os = "windows")]
fn builtin_target_paths_for(agent_id: &str, role: &str, home: &Path) -> Option<String> {
    builtin_target_paths_windows(agent_id, role, home)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn builtin_target_paths_for(_agent_id: &str, _role: &str, _home: &Path) -> Option<String> {
    None
}

/// 找 (agent_id, role) 的目标路径：优先 builtin，无则返回 None。
/// 未来若加"自定义路径"，在这里合并（先查 ap_agent_config_targets 表，
/// 再 fallthrough 到 builtin）。
// Wired in Task 11: HTTP API layer (path preview for UI).
#[allow(dead_code)]
pub fn target_path_for(agent_id: &str, role: &str) -> Option<String> {
    builtin_target_paths(agent_id, role)
}

/// 找 `(agent_id, role)` 对**指定 OS 用户**的 builtin 目标路径。
///
/// 这条路径给多用户 apply 流用：操作员在前端选了 N 个 username，
/// 每个 username 都用这个函数独立解析 → 写盘。`resolve_home_dir`
/// 的错误（用户不存在 / 没权限 / 平台不支持）被合并成 `None`，由
/// 调用方决定是跳过、报错还是隐藏 UI。
///
/// 路径分隔符跟随平台（`/` on unix，`\` on windows）。
#[allow(dead_code)] // consumed by PR2's multi-user apply path.
pub fn target_path_for_user(
    agent_id: &str,
    role: &str,
    username: &str,
) -> Option<String> {
    let home = crate::agent_provider::os_users::resolve_home_dir(username).ok()?;
    builtin_target_paths_for(agent_id, role, &home)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_provider::providers::create_provider;

    /// 烟雾测试：apply_binding 在 builtin_target_paths 返回 None 时应失败。
    /// 用一个未在 AGENT_REGISTRY 注册的 fake agent（同步注册表后才存在 builtin 行）
    /// → 这里直接测 builtin_target_paths 对未知 agent 的行为，再用它驱动 apply。
    #[test]
    fn apply_binding_errors_when_no_builtin_path() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        crate::agent_provider::agents::sync_registry_to_db(&db).unwrap();

        let provider = create_provider(
            &db,
            crate::agent_provider::providers::NewProvider {
                name: "P".into(),
                protocol: "openai".into(),
                base_url: "https://x.com/v1".into(),
                api_key: Some("sk-test".into()),
                website: None,
                notes: None,
            },
        )
        .unwrap();

        // fake_agent 不在 AGENT_REGISTRY 里 → builtin_target_paths 返回 None →
        // 同步注册表后没有 fake_agent 行，先手工插入
        let now_ts = chrono::Utc::now().to_rfc3339();
        db.conn()
            .unwrap()
            .execute(
                "insert into ap_agents (id, display_name, kind, binary_name, version_arg, created_at, updated_at) \
                 values ('fake_agent', 'Fake', 'custom', 'fake', '--version', ?1, ?1)",
                rusqlite::params![now_ts],
            )
            .unwrap();
        // fake_agent 没有任何 config → configs 为空 → 走"无 cfg 短路"路径，binding 仍写入
        let res = apply_binding(
            &db,
            "fake_agent",
            ApplyBindingRequest {
                provider_id: provider.id.clone(),
                default_model_id: "gpt-4o".into(),
            },
        )
        .expect("无 config 时 apply_binding 不应失败");
        assert!(res.rendered_files.is_empty());
        assert_eq!(res.binding.provider_id, provider.id);

        // 现在加一个 config 触发 builtin_target_paths 缺失错误
        crate::agent_provider::configs::upsert_config(
            &db,
            "fake_agent",
            crate::agent_provider::configs::UpsertConfig {
                role: "settings".into(),
                format: "json".into(),
                content: "{}".into(),
                expected_version: None,
            },
        )
        .unwrap();
        let err = apply_binding(
            &db,
            "fake_agent",
            ApplyBindingRequest {
                provider_id: provider.id.clone(),
                default_model_id: "gpt-4o".into(),
            },
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("no filesystem path"),
            "应报 builtin 路径缺失错误：{err}"
        );
    }

    /// builtin_target_paths 在 HOME 下展开路径（不在 registry 的 (id, role) 返回 None）。
    #[test]
    fn builtin_target_paths_resolves_or_returns_none() {
        // 已知组合：claude-code + settings → 含 .claude/settings.json
        let p = builtin_target_paths("claude-code", "settings").unwrap();
        assert!(p.ends_with(".claude/settings.json"), "got: {p}");

        // 未知 agent → None
        assert!(builtin_target_paths("nope", "settings").is_none());
        // 已知 agent + 未知 role → None
        assert!(builtin_target_paths("claude-code", "config").is_none());
    }

    /// target_path_for 是 builtin_target_paths 的 alias（现阶段行为一致）。
    #[test]
    fn target_path_for_aliases_builtin() {
        assert_eq!(
            target_path_for("claude-code", "settings"),
            builtin_target_paths("claude-code", "settings")
        );
        assert!(target_path_for("nope", "settings").is_none());
    }

    /// per-OS per-home helper: 给一个 tmpdir 作为 "home"，把
    /// builtin 表里的每个 (agent_id, role) 都走一遍，确认路径
    /// 前缀 + 后缀的拼接正确。
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn builtin_target_paths_unix_appends_with_posix_separator() {
        let home = Path::new("/tmp/aione-cli-fake-home");
        let p = builtin_target_paths_unix("claude-code", "settings", home).unwrap();
        assert_eq!(p, "/tmp/aione-cli-fake-home/.claude/settings.json");

        let p = builtin_target_paths_unix("codex", "auth", home).unwrap();
        assert_eq!(p, "/tmp/aione-cli-fake-home/.codex/auth.json");

        // 未知组合 → None
        assert!(builtin_target_paths_unix("nope", "settings", home).is_none());
        // 已知 agent + 未知 role → None
        assert!(builtin_target_paths_unix("claude-code", "auth", home).is_none());
    }

    /// per-OS per-home helper on Windows: same shape, backslash
    /// separator.
    #[cfg(target_os = "windows")]
    #[test]
    fn builtin_target_paths_windows_appends_with_backslash() {
        let home = Path::new(r"C:\Users\fake");
        let p = builtin_target_paths_windows("claude-code", "settings", home).unwrap();
        assert_eq!(p, r"C:\Users\fake\.claude\settings.json");
    }

    /// target_path_for_user: 给一个已知存在的 OS 用户（unix 上用
    /// `root`），能解析到一个绝对路径并以正确的 builtin 后缀结尾。
    /// 不存在的用户 → None（错误被合并，不传染到 apply 路径）。
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn target_path_for_user_resolves_known_user() {
        // 先确认当前环境确实有 root（任何 Linux dev box 都该有）。
        if crate::agent_provider::os_users::resolve_home_dir("root").is_err() {
            // 容器里 root 被禁的情况——跳过。
            return;
        }
        let p = target_path_for_user("claude-code", "settings", "root").unwrap();
        assert!(
            p.ends_with("/.claude/settings.json"),
            "expected .claude/settings.json suffix, got: {p}"
        );
        assert!(p.starts_with('/'), "expected absolute path, got: {p}");

        // 不存在的用户：None 而不是 panic
        assert!(
            target_path_for_user("claude-code", "settings", "nope-aione-cli-test").is_none()
        );
        // 已知 user + 未知 (agent, role): None
        assert!(target_path_for_user("nope", "settings", "root").is_none());
    }
}
