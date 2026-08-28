//! 一键切换的端到端集成测试。
//!
//! 通过 `std::env::set_var("HOME", tmp)` 覆盖 `dirs::home_dir()`，让
//! `builtin_target_paths` 把配置写到 tmpdir 下，避免污染用户真实 HOME。
//!
//! 因为 `std::env::set_var` 是进程级共享状态，cargo 默认并行跑测试会
//! 互相覆盖 HOME；这里用一个静态 mutex 串行化"改 HOME + 跑 apply_binding"
//! 这一段。每个涉及 HOME 的测试全程持有锁，离开作用域时 Drop 自动释放。
//!
//! 覆盖路径：
//! - apply_binding 渲染（BASE_URL / API_KEY / MODEL 占位符替换）
//! - 写入 builtin 路径（~/.claude/settings.json 等）
//! - 备份 reason='switch' 落表
//! - binding UPSERT 落表
//! - get_binding 反查
//! - 模型映射生效（source_model → target_model）

use crate::agent_provider::agents::sync_registry_to_db;
use crate::agent_provider::bindings::{apply_binding, get_binding, ApplyBindingRequest};
use crate::agent_provider::configs::{upsert_config, UpsertConfig};
use crate::agent_provider::providers::{create_provider, NewProvider};
use crate::db::Database;
use std::sync::{Mutex, OnceLock};

/// 进程级 HOME 测试锁：cargo test 默认并行，必须串行化 HOME 操作。
fn home_test_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// 持有锁 + 隔离 HOME 的 RAII 包装。`Drop` 时恢复原 HOME 并释放锁。
struct ScopedHome<'a> {
    _guard: std::sync::MutexGuard<'a, ()>,
    prev: Option<std::ffi::OsString>,
}

impl<'a> ScopedHome<'a> {
    fn set(value: &std::path::Path) -> Self {
        let guard = home_test_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var_os("HOME");
        // SAFETY: 持有 home_test_lock 的 MutexGuard，进程内不存在其他并发
        // setter；其他需要改 HOME 的测试也通过同一把锁串行。
        unsafe { std::env::set_var("HOME", value); }
        Self { _guard: guard, prev }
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

#[test]
fn full_apply_writes_files_and_records_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let _home = ScopedHome::set(tmp.path());

    let db = Database::open(&tmp.path().join("test.sqlite")).unwrap();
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
            content: r#"{"base_url":"{{BASE_URL}}","key":"{{API_KEY}}","model":"{{MODEL}}"}"#.into(),
            expected_version: None,
        },
    )
    .unwrap();

    let result = apply_binding(
        &db,
        "claude-code",
        ApplyBindingRequest {
            provider_id: provider.id.clone(),
            default_model_id: "gpt-4o".into(),
        },
    )
    .unwrap();

    // 1) 渲染：占位符被替换
    assert_eq!(result.rendered_files.len(), 1);
    let path = &result.rendered_files[0].path;
    assert!(
        path.starts_with(tmp.path().to_str().unwrap()),
        "落盘路径应在 tmpdir 下：{path}"
    );
    let written = std::fs::read_to_string(path).unwrap();
    assert!(written.contains("https://x.com/v1"), "BASE_URL 未替换：{written}");
    assert!(written.contains("sk-test"), "API_KEY 未替换：{written}");
    assert!(written.contains("gpt-4o"), "MODEL 未替换：{written}");

    // 2) binding 已落库
    let b = get_binding(&db, "claude-code").unwrap().expect("binding 应存在");
    assert_eq!(b.provider_id, provider.id);
    assert_eq!(b.default_model_id, "gpt-4o");
    assert_eq!(b.agent_id, "claude-code");

    // 3) 备份已记录（reason='switch'，至少 1 条）
    let backups =
        crate::agent_provider::backups::list_backups(&db, "claude-code", Some("settings"))
            .unwrap();
    assert!(
        !backups.is_empty(),
        "切换后应至少有一条 reason='switch' 备份"
    );
    assert!(
        backups.iter().any(|b| b.reason == "switch"),
        "备份 reason 应为 switch，实际：{:?}",
        backups.iter().map(|b| &b.reason).collect::<Vec<_>>()
    );
}

#[test]
fn full_apply_uses_model_mapping_when_source_matches() {
    let tmp = tempfile::tempdir().unwrap();
    let _home = ScopedHome::set(tmp.path());

    let db = Database::open(&tmp.path().join("test.sqlite")).unwrap();
    sync_registry_to_db(&db).unwrap();

    let provider = create_provider(
        &db,
        NewProvider {
            name: "P".into(),
            protocol: "openai".into(),
            base_url: "https://x.com/v1".into(),
            api_key: Some("sk".into()),
            website: None,
            notes: None,
        },
    )
    .unwrap();

    // mapping: claude-opus-4 → gpt-4o
    crate::agent_provider::mappings::replace_mappings(
        &db,
        "claude-code",
        vec![crate::agent_provider::mappings::NewMapping {
            source_model: "claude-opus-4".into(),
            target_model: "gpt-4o".into(),
            extra_params: None,
        }],
    )
    .unwrap();

    upsert_config(
        &db,
        "claude-code",
        UpsertConfig {
            role: "settings".into(),
            format: "json".into(),
            content: r#"{"model":"{{MODEL}}"}"#.into(),
            expected_version: None,
        },
    )
    .unwrap();

    // 用 default_model_id = "claude-opus-4"，应被映射到 "gpt-4o"
    let result = apply_binding(
        &db,
        "claude-code",
        ApplyBindingRequest {
            provider_id: provider.id.clone(),
            default_model_id: "claude-opus-4".into(),
        },
    )
    .unwrap();

    let written = std::fs::read_to_string(&result.rendered_files[0].path).unwrap();
    assert!(
        written.contains("gpt-4o"),
        "mapping 应把 claude-opus-4 解析为 gpt-4o：{written}"
    );
    assert!(
        !written.contains("claude-opus-4"),
        "不应残留 source 模型名：{written}"
    );
}

#[test]
fn get_binding_returns_none_when_no_binding_exists() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(&tmp.path().join("test.sqlite")).unwrap();
    sync_registry_to_db(&db).unwrap();

    let b = get_binding(&db, "claude-code").unwrap();
    assert!(b.is_none(), "未 apply 时 binding 应为 None");
}
