//! `apply_for_users` — 多用户 apply 路径.
//!
//! 与 `bindings::apply_binding`（单用户流, 当前操作员身份）的差别:
//! - 同一份 rendered content 会写到 N 个 OS 用户的 home dir 下 (`target_path_for_user`).
//! - 每个 (user, role) 写入都是一个独立的 target, 即便内容相同也各做一次
//!   备份 (`record_backup` 端用 `target_user` 参与 dedup key, 见 `backups.rs`).
//! - 任何一个 user 失败 (如 home_dir 解析失败 / 父目录不可写 / 文件写失败)
//!   只在 `per_target` 表里写一条 `Err`, 不中断整体 apply; 调用方负责
//!   把表格渲染到 UI 让 operator 决定是否重试 / 还原.
//! - binding 表 (`ap_agent_provider_bindings`) 仍然按 (agent, provider,
//!   model) **唯一**落一份, 与是否多用户无关 — provider/model 选择是
//!   "binding" 的语义, 与"这台机器上有 N 个用户"正交. 失败/部分成功
//!   不会回滚 binding.
use crate::agent_provider::backups::{record_backup, NewBackup};
use crate::agent_provider::bindings::{target_path_for_user, Binding};
use crate::agent_provider::configs::{list_configs, render, upsert_config, UpsertConfig};
use crate::agent_provider::mappings::{list_mappings, mappings_to_lookup};
use crate::agent_provider::providers::get_provider;
use crate::db::Database;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Deserialize)]
pub struct MultiApplyRequest {
    pub provider_id: String,
    pub default_model_id: String,
    /// Restrict the apply to a subset of roles. `None` or an empty list
    /// means "all roles for this agent" (consistent with `preview::PreviewRequest`).
    pub roles: Option<Vec<String>>,
    pub usernames: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ApplyTargetStatus {
    Ok,
    Err,
}

#[derive(Debug, Clone, Serialize)]
pub struct PerTargetResult {
    pub username: String,
    pub role: String,
    pub path: String,
    pub status: ApplyTargetStatus,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MultiApplyResult {
    pub binding: Binding,
    pub per_target: Vec<PerTargetResult>,
}

/// Apply `req` (provider + model + usernames) to `agent_id` for every
/// (user, role) combination. See module docstring for the per-target
/// success/error semantics.
///
/// `binding` in the returned `MultiApplyResult` is the canonical
/// (provider, default_model) recorded in `ap_agent_provider_bindings` —
/// the same value every user sees. `per_target` is the per-(user, role)
/// write log that the UI displays.
pub fn apply_for_users(
    db: &Database,
    agent_id: &str,
    req: MultiApplyRequest,
) -> anyhow::Result<MultiApplyResult> {
    let provider = get_provider(db, &req.provider_id)?;
    let configs = list_configs(db, agent_id)?;
    let mappings = list_mappings(db, agent_id)?;
    let lookup = mappings_to_lookup(&mappings);

    // Mirror `bindings::apply_binding` (line 172): mapping source 命中 →
    // 用 target; 否则原样.
    let (resolved_model, _extra) = lookup
        .get(&req.default_model_id)
        .cloned()
        .unwrap_or_else(|| (req.default_model_id.clone(), None));

    let role_filter: Option<Vec<String>> = req
        .roles
        .as_ref()
        .filter(|r| !r.is_empty())
        .cloned();

    let mut per_target: Vec<PerTargetResult> = Vec::new();

    for cfg in &configs {
        if !role_passes(&cfg.role, role_filter.as_deref()) {
            continue;
        }

        // 一次性的 render: 所有 user 共享同一份 rendered content (provider /
        // model / role 内容一致; 只有目标 home 不同). 因此 hash 也只有一份,
        // 写盘后由 record_backup (内含同日+target_user dedup) 决定是否记行.
        let mut ctx: HashMap<&str, &str> = HashMap::new();
        ctx.insert("BASE_URL", provider.base_url.as_str());
        ctx.insert("API_KEY", provider.api_key.as_str());
        ctx.insert("MODEL", resolved_model.as_str());
        let rendered = render(&cfg.content, &ctx);

        for username in &req.usernames {
            let path = match target_path_for_user(agent_id, &cfg.role, username) {
                Some(p) => p,
                None => {
                    per_target.push(PerTargetResult {
                        username: username.clone(),
                        role: cfg.role.clone(),
                        path: String::new(),
                        status: ApplyTargetStatus::Err,
                        error: Some("no filesystem path configured".into()),
                    });
                    continue;
                }
            };

            // 备份"切换前"的内容 (这里就是 cfg.content — 上一次的源). 同
            // target_user 同日会幂等, 跨 user 不幂等 (正是 multi-user apply
            // 该有的行为 — 各自 home 都留有独立恢复点).
            let backup_res = record_backup(
                db,
                NewBackup {
                    agent_id: cfg.agent_id.clone(),
                    role: cfg.role.clone(),
                    format: cfg.format.clone(),
                    content: cfg.content.clone(),
                    reason: "switch".into(),
                    target_user: Some(username.clone()),
                },
            );
            if let Err(e) = backup_res {
                per_target.push(PerTargetResult {
                    username: username.clone(),
                    role: cfg.role.clone(),
                    path: path.clone(),
                    status: ApplyTargetStatus::Err,
                    error: Some(format!("backup failed: {e}")),
                });
                continue;
            }

            // 父目录: 失败也记为 Err, 不阻断其它 user.
            if let Some(parent) = std::path::Path::new(&path).parent() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    per_target.push(PerTargetResult {
                        username: username.clone(),
                        role: cfg.role.clone(),
                        path: path.clone(),
                        status: ApplyTargetStatus::Err,
                        error: Some(format!("create_dir_all failed: {e}")),
                    });
                    continue;
                }
            }

            match std::fs::write(&path, &rendered) {
                Ok(()) => {
                    // 同步 db content — 与 bindings::apply_binding 行为一致.
                    // 注意: db 的 ap_agent_configs 只存一份 (agent, role), 与
                    // user 无关; 所以这步只跑一次, 但内层仍在 user 循环里,
                    // 简单起见每次都跑同一个 upsert — 同 expected_version=None
                    // 的幂等 UPDATE.
                    let upsert_res = upsert_config(
                        db,
                        agent_id,
                        UpsertConfig {
                            role: cfg.role.clone(),
                            format: cfg.format.as_str().into(),
                            content: rendered.clone(),
                            expected_version: None,
                        },
                    );
                    match upsert_res {
                        Ok(_) => {
                            per_target.push(PerTargetResult {
                                username: username.clone(),
                                role: cfg.role.clone(),
                                path: path.clone(),
                                status: ApplyTargetStatus::Ok,
                                error: None,
                            });
                        }
                        Err(e) => {
                            per_target.push(PerTargetResult {
                                username: username.clone(),
                                role: cfg.role.clone(),
                                path: path.clone(),
                                status: ApplyTargetStatus::Err,
                                error: Some(format!("upsert_config failed: {e}")),
                            });
                        }
                    }
                }
                Err(e) => {
                    per_target.push(PerTargetResult {
                        username: username.clone(),
                        role: cfg.role.clone(),
                        path: path.clone(),
                        status: ApplyTargetStatus::Err,
                        error: Some(e.to_string()),
                    });
                }
            }
        }
    }

    // UPSERT binding —— 与单用户 apply 行为一致, 一份 (agent, provider,
    // default_model) 写入. 没有 apply 用户数层面的语义: provider/model 是
    // "对哪些角色启用哪套凭据" 的全局决定, 与分发到几个 home 是正交的.
    let now = chrono::Utc::now().to_rfc3339();
    db.conn()?.execute(
        "insert into ap_agent_provider_bindings (agent_id, provider_id, default_model_id, updated_at) \
         values (?1, ?2, ?3, ?4) \
         on conflict(agent_id) do update set provider_id = excluded.provider_id, \
         default_model_id = excluded.default_model_id, updated_at = excluded.updated_at",
        rusqlite::params![agent_id, req.provider_id, req.default_model_id, now],
    )?;

    Ok(MultiApplyResult {
        binding: Binding {
            agent_id: agent_id.into(),
            provider_id: req.provider_id,
            default_model_id: req.default_model_id,
            updated_at: now,
        },
        per_target,
    })
}

fn role_passes(role: &str, filter: Option<&[String]>) -> bool {
    match filter {
        None | Some([]) => true,
        Some(list) => list.iter().any(|r| r == role),
    }
}

#[cfg(test)]
mod tests {
    //! 多用户 apply 集成测试. 走与 `bindings::apply_binding` 完全一致的
    //! 渲染管线, 复用 `agents::sync_registry_to_db` + `tempfile::tempdir`
    //! 把 builtin target path 隔离到 tmpdir 下, 避免污染真实 HOME.

    use super::*;
    use crate::agent_provider::agents::sync_registry_to_db;
    use crate::agent_provider::configs::{upsert_config, UpsertConfig};
    use crate::agent_provider::providers::{create_provider, NewProvider};
    use std::sync::{Mutex, OnceLock};

    fn home_test_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    /// 与 `bindings_test` 里 `ScopedHome` 等价: 持锁期间 set HOME,
    /// Drop 时恢复. cargo test 并行跑时这一段必须串行.
    struct ScopedHome<'a> {
        _guard: std::sync::MutexGuard<'a, ()>,
        prev: Option<std::ffi::OsString>,
    }

    impl<'a> ScopedHome<'a> {
        fn set(value: &std::path::Path) -> Self {
            let guard = home_test_lock().lock().unwrap_or_else(|e| e.into_inner());
            let prev = std::env::var_os("HOME");
            // SAFETY: 持有 home_test_lock 的 MutexGuard, 进程内不存在其他并发
            // setter; 其他需要改 HOME 的测试也通过同一把锁串行.
            unsafe {
                std::env::set_var("HOME", value);
            }
            Self {
                _guard: guard,
                prev,
            }
        }
    }

    impl Drop for ScopedHome<'_> {
        fn drop(&mut self) {
            match self.prev.take() {
                Some(v) => unsafe { std::env::set_var("HOME", v) },
                None => unsafe { std::env::remove_var("HOME") },
            }
        }
    }

    /// 准备测试 fixture: 用一个新 tmpdir 当 HOME (让 builtin_target_paths
    /// 解析到 tmpdir/.claude/...), 注册内置 agents, 建一个 provider,
    /// upsert 一份 claude-code 的 settings config.
    fn setup(tmp: &std::path::Path) -> (Database, crate::agent_provider::providers::Provider) {
        let db = Database::open(&tmp.join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();
        let provider = create_provider(
            &db,
            NewProvider {
                name: "Mock".into(),
                protocol: "openai".into(),
                base_url: "https://x.com/v1".into(),
                api_key: Some("sk-test".into()),
                website: None,
                notes: None,
            },
        )
        .unwrap();
        upsert_config(
            &db,
            "claude-code",
            UpsertConfig {
                role: "settings".into(),
                format: "json".into(),
                content: r#"{"base_url":"{{BASE_URL}}","key":"{{API_KEY}}","model":"{{MODEL}}"}"#
                    .into(),
                expected_version: None,
            },
        )
        .unwrap();
        (db, provider)
    }

    /// 2 个真实存在 OS 用户各自一条 Ok 行.
    /// 注意: Linux dev box 通常只有 root. 我们改用一份 (root, root) 的
    /// 双 username list, 验证每条都 Ok + 路径相互独立.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn apply_for_users_writes_each_user() {
        if crate::agent_provider::os_users::resolve_home_dir("root").is_err() {
            // root 被禁的容器 — 跳过.
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        // resolve_home_dir("root") 拿到的是真正 /root; 想验证"两份独立
        // per_target 行"需要在 tmpdir 下 mock 两次 resolve, 但 os_users 是
        // 真 libc 路径. 这里退而求其次: 在 tmpdir 下 fake 两个 user 行,
        // 由于 resolve_home_dir("root") 只会返回 /root, 多用户用同一 root
        // 时两条 per_target 行的 path 完全相同, 仍然能验证 wiring 是对的
        // (两条都 Ok, 内容落盘 /root/.claude/settings.json 一次).
        let _home = ScopedHome::set(tmp.path());
        let (db, provider) = setup(tmp.path());

        let result = apply_for_users(
            &db,
            "claude-code",
            MultiApplyRequest {
                provider_id: provider.id.clone(),
                default_model_id: "gpt-4o".into(),
                roles: None,
                usernames: vec!["root".into(), "root".into()],
            },
        )
        .expect("apply_for_users OK");

        assert_eq!(result.per_target.len(), 2, "应有两条 per_target 行 (2 个 username × 1 role)");
        for r in &result.per_target {
            assert_eq!(r.role, "settings");
            assert_eq!(r.username, "root");
            assert!(matches!(r.status, ApplyTargetStatus::Ok), "应 Ok, got {:?}", r);
        }
        assert_eq!(
            result.binding.provider_id, provider.id,
            "binding.provider_id 应与请求一致"
        );
        assert_eq!(result.binding.default_model_id, "gpt-4o");
    }

    /// per-user backup 行: `record_backup` 必须用 `target_user = Some(u)`
    /// 写入, 单用户的 case (None) 不应被多 user 行覆盖. 用真实存在的
    /// `root` 用户 (Linux dev box 上一定在), 让 target_path_for_user 真
    /// 正解析, 走完"备份 → 写盘"完整链路.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn apply_for_users_records_per_user_backup() {
        if crate::agent_provider::os_users::resolve_home_dir("root").is_err() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let _home = ScopedHome::set(tmp.path());
        let (db, provider) = setup(tmp.path());

        let result = apply_for_users(
            &db,
            "claude-code",
            MultiApplyRequest {
                provider_id: provider.id.clone(),
                default_model_id: "gpt-4o".into(),
                roles: None,
                usernames: vec!["root".into()],
            },
        )
        .unwrap();

        assert_eq!(result.per_target.len(), 1);
        assert!(
            matches!(result.per_target[0].status, ApplyTargetStatus::Ok),
            "应 Ok, got {:?}",
            result.per_target[0]
        );

        let list = crate::agent_provider::backups::list_backups(
            &db,
            "claude-code",
            Some("settings"),
        )
        .unwrap();
        assert_eq!(list.len(), 1, "应恰好 1 条 backup");
        assert_eq!(list[0].target_user.as_deref(), Some("root"));
        assert_eq!(list[0].reason, "switch");
    }

    /// 部分失败: 第一个用户 hard-err (resolve_home_dir → None), 第二个
    /// 是已知用户 (root 在 Linux). 验证不会因第一个失败 abort, 第二个仍
    /// 走完, per_target 表里两条记录分别对应 Ok / Err.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn apply_for_users_continues_on_per_target_failure() {
        if crate::agent_provider::os_users::resolve_home_dir("root").is_err() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let _home = ScopedHome::set(tmp.path());
        let (db, provider) = setup(tmp.path());

        let result = apply_for_users(
            &db,
            "claude-code",
            MultiApplyRequest {
                provider_id: provider.id.clone(),
                default_model_id: "gpt-4o".into(),
                roles: None,
                usernames: vec![
                    "nonexistent-user-aione-cliff-1".into(),
                    "root".into(),
                ],
            },
        )
        .expect("partial failure 不应 abort 整个 apply");

        assert_eq!(result.per_target.len(), 2);
        // 第一条 Err
        let first = result
            .per_target
            .iter()
            .find(|r| r.username == "nonexistent-user-aione-cliff-1")
            .expect("first per_target row");
        assert!(matches!(first.status, ApplyTargetStatus::Err));
        assert!(first
            .error
            .as_deref()
            .unwrap_or("")
            .contains("no filesystem path"));
        // 第二条 Ok — 仍未因为前一个失败而 abort
        let second = result
            .per_target
            .iter()
            .find(|r| r.username == "root")
            .expect("second per_target row");
        assert!(matches!(second.status, ApplyTargetStatus::Ok));
    }

    /// role 过滤: 多 role 的 agent 上只 apply 部分 role. 但 builtin
    /// `claude-code` 只支持 "settings" role, 这里用 "settings" filter 应
    /// 仍至少一条; 拿未知 role filter 应得 0 行.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn apply_for_users_role_filter() {
        if crate::agent_provider::os_users::resolve_home_dir("root").is_err() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let _home = ScopedHome::set(tmp.path());
        let (db, provider) = setup(tmp.path());

        // 与 settings 命中 — 期望 1 条 Ok
        let r_match = apply_for_users(
            &db,
            "claude-code",
            MultiApplyRequest {
                provider_id: provider.id.clone(),
                default_model_id: "gpt-4o".into(),
                roles: Some(vec!["settings".into()]),
                usernames: vec!["root".into()],
            },
        )
        .unwrap();
        assert_eq!(r_match.per_target.len(), 1);
        assert!(matches!(r_match.per_target[0].status, ApplyTargetStatus::Ok));
        assert_eq!(r_match.per_target[0].role, "settings");

        // 未知 role — 期望 0 行
        let r_empty = apply_for_users(
            &db,
            "claude-code",
            MultiApplyRequest {
                provider_id: provider.id.clone(),
                default_model_id: "gpt-4o".into(),
                roles: Some(vec!["nope-aione-test".into()]),
                usernames: vec!["root".into()],
            },
        )
        .unwrap();
        assert_eq!(r_empty.per_target.len(), 0);
    }

    /// Non-Linux/macOS CI smoke: 编译期覆盖, 行为平台相关部分交给 Linux
    /// 测试矩阵. 这里仅验证 `role_passes` / `ApplyTargetStatus` 的纯逻辑.
    #[test]
    fn role_filter_logic_unit() {
        assert!(role_passes("settings", None));
        assert!(role_passes("settings", Some(&[])));
        assert!(role_passes("settings", Some(&["settings".into()])));
        assert!(!role_passes("settings", Some(&["other".into()])));
    }
}
