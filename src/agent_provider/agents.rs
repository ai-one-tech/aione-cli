//! 本地智能体管理。
//!
//! - `AGENT_REGISTRY` 是内置 agent 注册表（claude-code / codex / gemini-cli / hermes）。
//! - `scan_and_persist_agent_versions()` 由定时器 / 手动刷新触发：对每个
//!   builtin agent 并发做本地 probe + 远端拉取 + 算 upgrade_available + 写库。
//! - `list_agents()` 直接从 DB 读（含已写入的 latest_version / upgrade_available），
//!   由前端消费。
//!
//! 本文件的公开 API（[`list_agents`] / [`sync_registry_to_db`] /
//! [`scan_and_persist_agent_versions`] / [`compute_upgrade_available`]）将在
//! 后续任务（HTTP API、agent 绑定、一键切换 Provider）中接入生产路径；当前仅
//! 单元测试引用，每个函数单独标 `#[allow(dead_code)]` 以抑制 rustc 噪声。

use crate::agent_provider::latest_version::{fetch_github_latest, fetch_npm_latest};
use crate::db::Database;
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use std::process::Command;
use std::time::Duration;
use uuid::Uuid;

use crate::agent_provider::configs::ConfigFormat;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Agent {
    pub id: String,
    pub display_name: String,
    pub binary_name: String,
    pub version_arg: String,
    pub website: Option<String>,
    /// 本地安装版本：定时器跑 `binary --version` 探测得到。失败 / 未装时 NULL。
    pub installed_version: Option<String>,
    /// 远端最新版本（按 builtin spec 的 latest_version_source 拉取）。失败时
    /// 保留上一次成功值（never clear on transient error 语义）。
    pub latest_version: Option<String>,
    /// 上次成功拉取 latest_version 的时间（RFC3339）。仅后端 observability 用，
    /// 前端不展示。失败时也写（"检查尝试发生过"）。
    pub latest_version_checked_at: Option<String>,
    /// latest_version 拉取失败时的错误信息；成功 / 未尝试 时为 None。
    pub latest_version_error: Option<String>,
    /// 后端算好的"是否需要升级"布尔派生值。前端只判断 true/false：
    /// - true → 显示升级按钮
    /// - false → 不显示升级按钮（已最新 / 信息不全 / 解析失败 都走这一路）
    pub upgrade_available: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// 远端"最新版本"的来源。claude-code/codex/gemini-cli 都发 npm 包；hermes 走
/// GitHub releases（它没有 npm 包，安装来自 curl | bash）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LatestVersionSource {
    /// 从 npm registry 取 `dist-tags.latest`。`pkg` 是完整 npm 包名（含 scope）。
    Npm(&'static str),
    /// 从 GitHub releases 取 `tag_name`。`owner` / `repo` 是 GitHub repo 坐标。
    Github {
        owner: &'static str,
        repo: &'static str,
    },
}

/// 内置 agent 静态注册表（命令清单在安装时使用）。
pub struct AgentSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub binary_name: &'static str,
    // Wired in Task 10: install/upgrade via action_runs.
    #[allow(dead_code)]
    pub install_cmd: &'static [&'static str],
    pub latest_version_source: LatestVersionSource,
    pub website: &'static str,
}

pub const AGENT_REGISTRY: &[AgentSpec] = &[
    AgentSpec {
        id: "claude-code",
        display_name: "Claude Code",
        binary_name: "claude",
        install_cmd: &["npm", "install", "-g", "@anthropic-ai/claude-code"],
        latest_version_source: LatestVersionSource::Npm("@anthropic-ai/claude-code"),
        website: "https://docs.claude.com/en/docs/claude-code",
    },
    AgentSpec {
        id: "codex",
        display_name: "Codex CLI",
        binary_name: "codex",
        install_cmd: &["npm", "install", "-g", "@openai/codex"],
        latest_version_source: LatestVersionSource::Npm("@openai/codex"),
        website: "https://github.com/openai/codex",
    },
    AgentSpec {
        id: "gemini-cli",
        display_name: "Gemini CLI",
        binary_name: "gemini",
        install_cmd: &["npm", "install", "-g", "@google/gemini-cli"],
        latest_version_source: LatestVersionSource::Npm("@google/gemini-cli"),
        website: "https://github.com/google-gemini/gemini-cli",
    },
    AgentSpec {
        id: "hermes",
        display_name: "Hermes",
        binary_name: "hermes",
        // curl | bash 走 bash -lc 自然解析管道, 等同于官方一行安装命令
        install_cmd: &[
            "curl",
            "-fsSL",
            "https://hermes-agent.nousresearch.com/install.sh",
            "|",
            "bash",
        ],
        latest_version_source: LatestVersionSource::Github {
            owner: "NousResearch",
            repo: "hermes-agent",
        },
        website: "https://github.com/NousResearch/hermes-agent",
    },
];

/// 探测单个 binary 的版本（调用 `binary --version` 并提取首段合法版本号）。
///
/// 不同 binary 的 `--version` 输出形态差异很大，例如：
/// - `claude --version`        → `"2.1.205 (Claude Code)"`
/// - `codex --version`         → `"codex-cli 0.144.6"`
/// - `gemini --version`        → `"0.53.0"`
/// - 某些工具会带 `v` 前缀   → `"v1.2.3"`
///
/// 这里不能简单 trim 后整行塞进 DB —— 后续 `compute_upgrade_available` 用严格
/// `semver::Version::parse` 比对，"2.1.205 (Claude Code)" / "codex-cli 0.144.6"
/// 这种带后缀/前缀的字符串会解析失败，导致 `upgrade_available` 永远 false，
/// 升级按钮永远不亮。
///
/// 解析策略：
/// 1. 行首剥掉可选 `v`/`V` 前缀。
/// 2. 按"合法 semver 字符"切出首段连续子串（`is_semver_char` 包含 `-` 是因为
///    pre-release / build metadata 需要它，但**主版本号必须以数字开头**，因
///    此把 `-` 放在字符集里没问题，但切词时第一段不能是 "codex-cli" 之类的
///    字母+连写）。切出后立即 `semver::Version::parse` 校验。
/// 3. 校验失败（例如 "codex-cli 0.144.6" 的首段是 "codex-cli"，parse 不过）：
///    按空白拆 token，跳过空 token，对每个 token 重新跑同一提取逻辑。第一个
///    解析成功的 token 胜出；都失败返回 None（输出里确实没有合法版本号，
///    此时不应把垃圾塞进 DB）。
fn extract_semver_from_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    // 允许带可选的 `v` / `V` 前缀。
    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    // semver 合法字符：[0-9] . - + ASCII alnum（pre-release / build metadata 用）。
    // 按"首段连续合法字符"截取，避免 "codex-cli 0.144.6" 里的 "codex" 被吞。
    let end = without_v
        .find(|c: char| !is_semver_char(c))
        .unwrap_or(without_v.len());
    let candidate = without_v[..end].trim();
    if !candidate.is_empty() {
        if let Ok(v) = semver::Version::parse(candidate) {
            return Some(v.to_string());
        }
    }
    // Fallback：首段 parse 失败（典型："codex-cli 0.144.6" 切出 "codex-cli"，
    // 不是合法 semver）。按空白拆 token 挨个试，第一个能解析的胜出。
    for token in without_v.split_whitespace() {
        let t = token
            .strip_prefix('v')
            .or_else(|| token.strip_prefix('V'))
            .unwrap_or(token);
        let t_end = t.find(|c: char| !is_semver_char(c)).unwrap_or(t.len());
        let t_candidate = t[..t_end].trim();
        if t_candidate.is_empty() {
            continue;
        }
        if let Ok(v) = semver::Version::parse(t_candidate) {
            return Some(v.to_string());
        }
    }
    None
}

fn is_semver_char(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'A'..='Z' | 'a'..='z')
}

/// 探测单个 binary 的版本（调用 `binary --version` 并取首段合法 semver）。
///
/// 返回 `Some(version)` 表示成功解析出 semver 字符串（写库后能直接进
/// `compute_upgrade_available` 比对）；返回 `None` 表示探测失败 / 输出无
/// 合法版本号 —— 此时 DB 写 NULL，下游走"信息不全"分支，不冒险升级。
pub fn probe_version(binary: &str, version_arg: &str) -> Option<String> {
    let out = Command::new(binary).arg(version_arg).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout.lines().next()?.trim();
    extract_semver_from_line(line)
}

/// 计算"是否需要升级"。
///
/// 规则：
/// - 任一版本为 None → false（信息不全，不冒险升级）
/// - 任一版本无法 parse 为 semver → false（不知道哪个新）
/// - 解析成功且 installed < latest → true
/// - 其他情况（installed == latest / installed > latest / installed 解析成功但 latest 解析失败）→ false
pub fn compute_upgrade_available(installed: Option<&str>, latest: Option<&str>) -> bool {
    let (Some(i), Some(l)) = (installed, latest) else {
        return false;
    };
    let (Ok(iv), Ok(lv)) = (semver::Version::parse(i.trim()), semver::Version::parse(l.trim())) else {
        return false;
    };
    iv < lv
}

/// 根据 agent_id 在内置注册表里查 spec。找不到返回 None。
/// 公开后给 api.rs 的 SSE handler 做「install 进程退出后再 probe 一次」用。
pub fn spec_for(agent_id: &str) -> Option<&'static AgentSpec> {
    AGENT_REGISTRY.iter().find(|s| s.id == agent_id)
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn sync_registry_to_db(db: &Database) -> anyhow::Result<()> {
    let conn = db.conn()?;
    let now = chrono::Utc::now().to_rfc3339();
    for spec in AGENT_REGISTRY {
        conn.execute(
            "insert into ap_agents (id, display_name, kind, binary_name, version_arg, website, created_at, updated_at) \
             values (?1, ?2, 'builtin', ?3, '--version', ?4, ?5, ?5) \
             on conflict(id) do update set display_name=excluded.display_name, binary_name=excluded.binary_name, website=excluded.website, updated_at=excluded.updated_at",
            rusqlite::params![spec.id, spec.display_name, spec.binary_name, spec.website, now],
        )?;
    }
    Ok(())
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn list_agents(db: &Database) -> anyhow::Result<Vec<Agent>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, display_name, binary_name, version_arg, website, \
                installed_version, latest_version, latest_version_checked_at, \
                latest_version_error, upgrade_available, \
                created_at, updated_at \
         from ap_agents order by display_name asc",
    )?;
    let rows = stmt.query_map([], |r| {
        let upgrade_available_int: i64 = r.get(9)?;
        Ok(Agent {
            id: r.get(0)?,
            display_name: r.get(1)?,
            binary_name: r.get(2)?,
            version_arg: r.get(3)?,
            website: r.get(4)?,
            installed_version: r.get(5)?,
            latest_version: r.get(6)?,
            latest_version_checked_at: r.get(7)?,
            latest_version_error: r.get(8)?,
            upgrade_available: upgrade_available_int != 0,
            created_at: r.get(10)?,
            updated_at: r.get(11)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 对每个 builtin agent 做：
/// 1) 本地 `probe_version`（spawn_blocking 跑 `binary --version`）
/// 2) 远端拉取（按 spec 的 `latest_version_source` 走 npm / GitHub）
/// 3) 计算 `upgrade_available`（semver < 比较）
/// 4) UPDATE ap_agents 写 5 列：installed_version / latest_version /
///    latest_version_checked_at / latest_version_error / upgrade_available
///
/// 并发而非串行（之前串行 4×5s 最坏 20s，挂死时无 fallback）：
/// 4 个 builtin 用 `futures_util::future::join_all` 并发跑，最坏 wall-time ≈
/// `PER_REQUEST_TIMEOUT` + 一点 spawn 开销 ≈ 5s（启动期/手动 refresh 体感
/// 从"20s"降到"≤6s"）。`futures-util` 已在 Cargo.toml 依赖里，无新增 crate。
/// 整体 deadline ≤ 6s 且 ≤ refresh_agents handler 的 REFRESH_HANDLER_DEADLINE
/// （8s），确保 scan 永远在 handler 之前结束 —— 否则 handler 会先超时返回
/// stale 快照，留下一条 scan 警告噪音。超时返回 `Ok(())` + warn，前端不再
/// spinner 永久。
///
/// 失败语义（Q19 锁定）：
/// - 远端拉取失败 → **保留** `latest_version` 上一次成功值（不写 NULL）；
///   `latest_version_error` 记错误字符串便于排查；`upgrade_available` 保持
///   上轮值（installed / latest 都未变）。
/// - 本地 probe 失败 → `installed_version` 写 NULL（覆盖上次的探测结果，
///   因为 binary 可能被卸载）。
///
/// 单条 agent 失败不影响其他三条；整体返回 `Ok(())` 即使部分失败。
pub async fn scan_and_persist_agent_versions(
    db: &Database,
    http_client: &reqwest::Client,
    registry_url: &str,
    github_token: Option<&str>,
    per_request_timeout: Duration,
) -> anyhow::Result<()> {
    // 整体 deadline：单条超时 + 1s 缓冲（并发下最坏 1 条拖到底 + DB 写库）。
    // 关键：必须 ≤ refresh_agents handler 的 REFRESH_HANDLER_DEADLINE（8s），
    // 否则 handler 会先超时返回 stale 快照，留下一条 scan deadline 警告噪音。
    // 这里用 `min(per_request_timeout + 1s, 6s)` 双保险，将来调大单条超时也
    // 不会反过来盖过 handler。
    let deadline = std::cmp::min(
        per_request_timeout + Duration::from_secs(1),
        Duration::from_secs(6),
    );
    let db = db.clone();
    let http_client = http_client.clone();
    let registry_url = registry_url.to_string();
    let github_token = github_token.map(|s| s.to_string());

    let scan_futures = AGENT_REGISTRY.iter().map(|spec| {
        let db = db.clone();
        let http_client = http_client.clone();
        let registry_url = registry_url.clone();
        let github_token = github_token.clone();
        async move {
            scan_one_agent(
                &db,
                &http_client,
                spec,
                &registry_url,
                github_token.as_deref(),
                per_request_timeout,
            )
            .await
            .map_err(|err| (spec.id, err))
        }
    });

    match tokio::time::timeout(deadline, join_all(scan_futures)).await {
        Ok(results) => {
            // 收集所有失败项：`Result<(), (id, err)>` → 仅保留 Err 的 tuple。
            // 直接用 `flatten()` 会因为 `Result` 实现了 `Try` 而被解构成 `()`，
            // 丢弃 `Ok` 之外的元素 —— 这里我们需要 Err 里携带的 `(id, err)`。
            for (agent_id, err) in results.into_iter().filter_map(|r| r.err()) {
                tracing::warn!(
                    agent_id,
                    error = %err,
                    "scan_and_persist_agent_versions: single agent failed; continuing"
                );
            }
        }
        Err(_elapsed) => {
            tracing::warn!(
                timeout_ms = deadline.as_millis() as u64,
                "scan_and_persist_agent_versions: overall deadline elapsed; \
                 partial results (those that finished in time) already written to DB"
            );
        }
    }
    Ok(())
}

/// 单个 spec 的探测 + 拉取 + 写库全流程。
async fn scan_one_agent(
    db: &Database,
    http_client: &reqwest::Client,
    spec: &AgentSpec,
    registry_url: &str,
    github_token: Option<&str>,
    per_request_timeout: Duration,
) -> anyhow::Result<()> {
    // 1) 本地探测 —— 同步阻塞操作走 spawn_blocking 避免阻塞 tokio worker。
    let binary_name = spec.binary_name.to_string();
    let version_arg = "--version".to_string();
    let installed_version: Option<String> = tokio::task::spawn_blocking(move || {
        probe_version(&binary_name, &version_arg)
    })
    .await
    .unwrap_or(None);

    // 2) 远端拉取。
    let now = chrono::Utc::now().to_rfc3339();
    let (latest_outcome, latest_checked_at, latest_error) = match spec.latest_version_source {
        LatestVersionSource::Npm(pkg) => {
            let outcome =
                fetch_npm_latest(http_client, registry_url, pkg, per_request_timeout).await;
            outcome_to_persisted(outcome, now)
        }
        LatestVersionSource::Github { owner, repo } => {
            let outcome =
                fetch_github_latest(http_client, owner, repo, github_token, per_request_timeout)
                    .await;
            outcome_to_persisted(outcome, now)
        }
    };

    // 失败 → 保留 DB 现存 latest_version。query_row 在 row 不存在时返回 Err，
    // 用 .ok() 把 Err 转成 None，让"行不存在"和"上次 latest_version 真是 NULL"
    // 走同一路径（语义都是"用 None 覆盖"）。
    let prev_latest: Option<String> = db
        .conn()?
        .query_row(
            "select latest_version from ap_agents where id = ?1",
            rusqlite::params![spec.id],
            |r| r.get(0),
        )
        .ok()
        .flatten();
    let final_latest = match latest_outcome {
        Some(v) => Some(v),
        None => prev_latest, // 拉取失败 → 保留上次
    };

    // 3) 算 upgrade_available
    let upgrade_available =
        compute_upgrade_available(installed_version.as_deref(), final_latest.as_deref());

    // 4) UPDATE 写库（5 列）
    db.conn()?.execute(
        "update ap_agents set \
            installed_version = ?2, \
            latest_version = ?3, \
            latest_version_checked_at = ?4, \
            latest_version_error = ?5, \
            upgrade_available = ?6 \
         where id = ?1",
        rusqlite::params![
            spec.id,
            installed_version,
            final_latest,
            latest_checked_at,
            latest_error,
            if upgrade_available { 1i64 } else { 0i64 },
        ],
    )?;
    Ok(())
}

/// 把 fetch 函数的 `Result<Option<String>>` 转成 UPDATE 用的三元组
/// `(fetched_value, checked_at, error)`。**不**负责 fallback 到旧值（由调用方决定）。
///
/// - `Ok(Some(v))` → 成功拉取；error 为 None
/// - `Ok(None)`    → 远端返回 404（包不存在 / release 不存在）；error 写明
/// - `Err(e)`      → 网络/解析失败；error 写错误字符串
///
/// 三个分支的 `checked_at` 都写当前时间 —— "检查尝试发生过" 是事实，无论
/// 结果成功与否。
fn outcome_to_persisted(
    outcome: anyhow::Result<Option<String>>,
    now: String,
) -> (Option<String>, String, Option<String>) {
    match outcome {
        Ok(Some(v)) => (Some(v), now, None),
        Ok(None) => (
            None,
            now,
            Some("registry returned 404 (no release/version)".to_string()),
        ),
        Err(e) => (None, now, Some(e.to_string())),
    }
}

/// 返回 builtin agent 的官方默认 (content, format) 元组。
///
/// 与 [`crate::agent_provider::official::render_official_config`] 共享同一份
/// 字符串字面量（[`OFFICIAL_DEFAULT_*`](crate::agent_provider::official) 常量）；
/// seed 路径只关心「写 DB 时的初始 content + format」，所以直接返回
/// `(String, ConfigFormat)` 而不是 `OfficialRender` 枚举 —— 后者还会携带
/// Delete / Unsupported 分支，与 seed 语义不符。
///
/// 未覆盖的 (agent_id, role) 返回 `None`。
pub fn builtin_default_content(
    agent_id: &str,
    role: &str,
) -> Option<(String, ConfigFormat)> {
    use crate::agent_provider::official;
    match (agent_id, role) {
        ("claude-code", "settings") => Some((
            official::OFFICIAL_DEFAULT_CLAUDE_SETTINGS.to_string(),
            ConfigFormat::Json,
        )),
        ("codex", "auth") => Some((
            official::OFFICIAL_DEFAULT_CODEX_AUTH.to_string(),
            ConfigFormat::Json,
        )),
        ("codex", "config") => Some((
            official::OFFICIAL_DEFAULT_CODEX_CONFIG.to_string(),
            ConfigFormat::Toml,
        )),
        ("gemini-cli", "settings") => Some((
            official::OFFICIAL_DEFAULT_GEMINI_SETTINGS.to_string(),
            ConfigFormat::Json,
        )),
        ("hermes", "config") => Some((
            official::OFFICIAL_DEFAULT_HERMES_CONFIG.to_string(),
            ConfigFormat::Json,
        )),
        _ => None,
    }
}

/// 把 builtin agent 的官方默认配置 seed 到 `ap_agent_configs`。
///
/// 行为契约：
/// - 只 seed **不存在**的 `(agent_id, role)` 行 —— 用户的修改是 source of truth，
///   任何已有行 MUST NOT 被修改（由 `Scenario: Refresh skips configs that already exist`
///   强制）。
/// - 遍历 [`AGENT_REGISTRY`] 的每个 builtin spec。
/// - 用 `bindings::builtin_roles_for_agent` 解析 (role, format)；通过
///   [`builtin_default_content`] 取官方默认字符串。
/// - 失败路径走 `tracing::warn!` + 继续 —— seed 失败不允许阻塞 refresh 响应。
/// - **只 INSERT 不存在行,绝不动已有行**(`already_exists` 检查)。即使已有
///   行的 content 是空 `{}`(用户从磁盘 refresh-baseline 后清空过),这里
///   也不会再覆盖 —— 用户已有的基线是 source of truth。
/// - 与 apply 路径(mark_touched / upsert_config)正交: apply 只翻
///   `is_user_baseline` 标记, 不动 content。
///
/// 返回成功 seed 的行数（仅供日志/调试；HTTP 响应体不需要）。
pub fn seed_builtin_configs(db: &Database) -> anyhow::Result<usize> {
    use crate::agent_provider::bindings;
    use crate::agent_provider::configs::hash_content;

    let now = chrono::Utc::now().to_rfc3339();
    let mut inserted = 0usize;

    for spec in AGENT_REGISTRY {
        let agent_id = spec.id;
        // 防御性：DB 里也许还没有 ap_agents 行（极端：手动 truncate 表的场景）。
        // 用 INSERT-or-not-exists 写法跳过；后续 sync_registry_to_db 会兜底。
        let roles = bindings::builtin_roles_for_agent(agent_id);
        for (role, _format) in roles {
            // 只 seed 不存在行 —— 用 SQLite RETURNING 一步拿「目标行是否存在」。
            // 若存在 → existing 行为；不存在 → INSERT 后回读新行。
            let already_exists: bool = db.conn()?.query_row(
                "select exists(select 1 from ap_agent_configs where agent_id = ?1 and role = ?2)",
                rusqlite::params![agent_id, &role],
                |r| r.get(0),
            )?;
            if already_exists {
                continue;
            }
            let Some((content, fmt)) = builtin_default_content(agent_id, &role) else {
                tracing::warn!(
                    agent_id,
                    role,
                    "builtin_default_content returned None for a registered role; skipping seed"
                );
                continue;
            };
            let new_id = Uuid::new_v4().to_string();
            let content_hash = hash_content(&content);
            // seed 出来的行永远是 "出厂 seed 默认", flag = false。
            // 一旦被用户编辑 / apply / restore 触碰, upsert_config 会把它翻成 true。
            let result = db.conn()?.execute(
                "insert into ap_agent_configs \
                 (id, agent_id, role, format, content, content_hash, version, updated_at, is_user_baseline) \
                 values (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, 0)",
                rusqlite::params![
                    new_id,
                    agent_id,
                    &role,
                    fmt.as_str(),
                    content,
                    content_hash,
                    now
                ],
            );
            match result {
                Ok(_) => {
                    tracing::info!(
                        agent_id,
                        role,
                        "seeded builtin config from official default"
                    );
                    inserted += 1;
                }
                Err(err) => {
                    // 单行失败不阻塞 —— warn 后继续后续 (agent, role)。
                    // 可能的失败场景：unique constraint 冲突（理论不会，already_exists 已
                    // 检查过；可能是并发 refresh）、磁盘临时不可用（ap_agent_configs 不
                    // 涉及磁盘，纯 DB 失败可能是事务冲突）。这里不返回 Err，让 refresh
                    // 整体继续。
                    tracing::warn!(
                        agent_id,
                        role,
                        error = %err,
                        "failed to seed builtin config; continuing"
                    );
                }
            }
        }
    }

    Ok(inserted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        (dir, db)
    }

    #[test]
    fn agent_registry_has_four_builtins() {
        assert_eq!(AGENT_REGISTRY.len(), 4);
        assert!(AGENT_REGISTRY.iter().any(|a| a.id == "claude-code"));
        assert!(AGENT_REGISTRY.iter().any(|a| a.id == "codex"));
        assert!(AGENT_REGISTRY.iter().any(|a| a.id == "gemini-cli"));
        assert!(AGENT_REGISTRY.iter().any(|a| a.id == "hermes"));
    }

    #[test]
    fn probe_version_returns_none_for_missing_binary() {
        assert!(probe_version("definitely_not_a_real_binary_xyz_123", "--version").is_none());
    }

    #[test]
    fn probe_version_reads_stdout_first_line() {
        // `sh --version` 在多数系统存在
        if let Some(v) = probe_version("sh", "--version") {
            assert!(!v.is_empty());
        }
    }

    #[test]
    fn extract_semver_strips_claude_code_suffix() {
        // claude --version 实际输出："2.1.205 (Claude Code)"
        assert_eq!(
            extract_semver_from_line("2.1.205 (Claude Code)"),
            Some("2.1.205".to_string())
        );
    }

    #[test]
    fn extract_semver_strips_codex_cli_prefix() {
        // codex --version 实际输出："codex-cli 0.144.6"
        assert_eq!(
            extract_semver_from_line("codex-cli 0.144.6"),
            Some("0.144.6".to_string())
        );
    }

    #[test]
    fn extract_semver_handles_word_then_version_layout() {
        // 防御性覆盖：很多 CLI 的输出形态是 "<word> <version>"（如
        // `git version 2.53.0`、`codex-cli 0.144.6`）。前面是单词 + 数字段
        // 看似合法但 parse 失败时，必须能找到后面那个真正的 semver 段。
        assert_eq!(
            extract_semver_from_line("git version 2.53.0"),
            Some("2.53.0".to_string())
        );
        // codex 真实输出（带连字符的 binary 名 + 版本号）
        assert_eq!(
            extract_semver_from_line("codex-cli 0.144.6"),
            Some("0.144.6".to_string())
        );
        // 多余尾随 token 不影响
        assert_eq!(
            extract_semver_from_line("codex-cli 0.144.6 release"),
            Some("0.144.6".to_string())
        );
    }

    #[test]
    fn extract_semver_returns_none_when_no_numeric_token() {
        // 整行没有以数字开头的 token → None（不能把单词塞进 DB）
        assert_eq!(extract_semver_from_line("no version here"), None);
        assert_eq!(extract_semver_from_line("just-some-word"), None);
    }

    #[test]
    fn extract_semver_accepts_v_prefix() {
        assert_eq!(
            extract_semver_from_line("v1.2.3"),
            Some("1.2.3".to_string())
        );
        assert_eq!(
            extract_semver_from_line("V1.2.3"),
            Some("1.2.3".to_string())
        );
    }

    #[test]
    fn extract_semver_returns_none_when_no_version() {
        assert_eq!(extract_semver_from_line("no version here"), None);
        assert_eq!(extract_semver_from_line(""), None);
        assert_eq!(extract_semver_from_line("   "), None);
    }

    #[test]
    fn extract_semver_rejects_invalid_semver() {
        // 含合法字符前缀但整体不是合法 semver（如 "1.2" 缺 patch）→ None
        assert_eq!(extract_semver_from_line("1.2"), None);
    }

    #[test]
    fn extract_semver_handles_pre_release_and_build_metadata() {
        assert_eq!(
            extract_semver_from_line("1.2.3-beta.1+build.5"),
            Some("1.2.3-beta.1+build.5".to_string())
        );
    }

    #[test]
    fn sync_registry_to_db_creates_four_rows() {
        let (_d, db) = test_db();
        sync_registry_to_db(&db).unwrap();
        let agents = list_agents(&db).unwrap();
        assert_eq!(agents.len(), 4);
        assert!(agents.iter().all(|a| AGENT_REGISTRY.iter().any(|s| s.id == a.id)));
    }

    #[test]
    fn builtin_default_content_covers_all_registered_roles() {
        // builtin_roles_for_agent 的每个 (role, format) 都 MUST 命中 builtin_default_content。
        // 防止 AGENT_REGISTRY / builtin_roles_for_agent / builtin_default_content 三处漂移。
        for spec in AGENT_REGISTRY {
            let roles = crate::agent_provider::bindings::builtin_roles_for_agent(spec.id);
            for (role, _fmt) in &roles {
                let got = builtin_default_content(spec.id, role);
                assert!(
                    got.is_some(),
                    "builtin_default_content missing for {}/{}",
                    spec.id,
                    role
                );
            }
        }
    }

    #[test]
    fn seed_builtin_configs_only_seeds_missing_rows() {
        let (_d, db) = test_db();
        sync_registry_to_db(&db).unwrap();

        let inserted = seed_builtin_configs(&db).unwrap();
        // 首次 seed: claude(settings) + codex(auth, config) + gemini(settings) + hermes(config) = 5
        assert_eq!(inserted, 5);

        // 关键断言: seed 出来的 5 行 is_user_baseline 都应为 false (= 出厂默认)。
        let configs = crate::agent_provider::configs::list_configs(&db, "claude-code").unwrap();
        assert_eq!(configs.len(), 1);
        assert!(!configs[0].is_user_baseline);
        let codex_configs = crate::agent_provider::configs::list_configs(&db, "codex").unwrap();
        assert_eq!(codex_configs.len(), 2);
        assert!(codex_configs.iter().all(|c| !c.is_user_baseline));

        // 第二次 seed MUST NOT 再插任何行（虽然 refreshed_at 已更新）
        let inserted_again = seed_builtin_configs(&db).unwrap();
        assert_eq!(inserted_again, 0);
    }

    #[test]
    fn seed_builtin_configs_does_not_overwrite_user_edited_configs() {
        let (_d, db) = test_db();
        sync_registry_to_db(&db).unwrap();
        seed_builtin_configs(&db).unwrap();

        // 用户编辑了 claude-code/settings
        let user_content = r#"{"env":{"MY_KEY":"abc"}}"#;
        crate::agent_provider::configs::upsert_config(
            &db,
            "claude-code",
            crate::agent_provider::configs::UpsertConfig {
                role: "settings".into(),
                format: "json".into(),
                content: user_content.into(),
                expected_version: Some(1),
            },
            false,
        )
        .unwrap();

        // 再次 refresh → seed MUST NOT 覆盖用户内容, 且 flag 保持 true。
        let _ = seed_builtin_configs(&db).unwrap();

        let cfg = crate::agent_provider::configs::get_config(&db, "claude-code", "settings").unwrap();
        assert_eq!(cfg.content, user_content);
        assert_eq!(cfg.version, 2, "version was bumped by upsert, not reset by seed");
        assert!(
            cfg.is_user_baseline,
            "用户编辑后 is_user_baseline 应为 true, seed 不应翻回 false"
        );
    }

    #[test]
    fn compute_upgrade_available_cases() {
        // 1. installed < latest → true
        assert!(compute_upgrade_available(Some("1.2.3"), Some("1.2.4")));
        // 2. installed == latest → false
        assert!(!compute_upgrade_available(Some("1.2.3"), Some("1.2.3")));
        // 3. installed > latest → false（用户降级过）
        assert!(!compute_upgrade_available(Some("2.0.0"), Some("1.9.9")));
        // 4. installed 为 None → false
        assert!(!compute_upgrade_available(None, Some("1.2.4")));
        // 5. latest 为 None → false
        assert!(!compute_upgrade_available(Some("1.2.3"), None));
        // 6. installed 解析失败 → false
        assert!(!compute_upgrade_available(Some("not-a-version"), Some("1.2.4")));
        // 7. latest 解析失败 → false
        assert!(!compute_upgrade_available(Some("1.2.3"), Some("latest")));
        // 8. 前后空格 trim → true
        assert!(compute_upgrade_available(Some(" 1.2.3 "), Some("1.2.4")));
    }
}
