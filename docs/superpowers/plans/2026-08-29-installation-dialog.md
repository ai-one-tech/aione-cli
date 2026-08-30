# 安装日志弹窗 + 跨刷新持久化 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 让用户能直观看到安装/升级的实时进度，"安装中"状态可跨页面刷新恢复，且同一 agent 重复触发不会启动多个进程。

**Architecture:**
- **后端**：复用现有 `ActionRunManager::run` 启动子进程，新增 `ap_installations.status` 写入逻辑（幂等检查 + status worker），并新增 SSE 端点 `/api/agent-provider/installations/:id/logs/events` 流式推送日志与状态变化。
- **前端**：按钮三态（"安装" / "安装中" / "升级"），点击弹出 `<InstallationDialog>` 用原生 `EventSource` 订阅后端 SSE；同一时刻单例弹窗。

**Tech Stack:**
- 后端：Rust + axum 0.7（已含 `macros`、`ws`，SSE 不需额外 feature）+ `async-stream 0.3`（已在 deps）+ `tokio` + `rusqlite`
- 前端：React 18 + `@tanstack/react-query 5` + 原生 `EventSource` + `Dialog` from `web/src/components/ui/dialog.tsx`

**Spec:** `docs/superpowers/specs/2026-08-29-installation-dialog-design.md`

---

## File Structure

### New files
- `web/src/features/agent-provider/InstallationDialog.tsx` —— SSE 订阅 + 日志渲染的弹窗组件
- `docs/superpowers/plans/2026-08-29-installation-dialog.md` —— 本计划文件

### Modified files
- `src/agent_provider/installations.rs` —— 加 `get_installation`、`mark_finished`、`list_installations`（已存在），改 `trigger_install`（幂等 + spawn status worker）
- `src/agent_provider/api.rs` —— 新增 `list_installations` handler + 路由、新增 `stream_installation_logs` SSE handler + 路由
- `web/src/features/agent-provider/types.ts` —— `Installation.status` union 扩展
- `web/src/features/agent-provider/api.ts` —— 新增 `listInstallations`
- `web/src/features/agent-provider/hooks/useAgents.ts` —— 新增 `useInstallations` + `agentKeys.installations`
- `web/src/features/agent-provider/AgentsPanel.tsx` —— 按钮三态 + 单例 dialog state + 渲染 `InstallationDialog`
- `web/src/i18n/locales/zh-CN/agent-provider.json` —— 新增 i18n key

### Test files
- `src/agent_provider/installations.rs::tests` —— 在现有 `#[cfg(test)] mod tests` 块内追加

---

## Task 1: 后端 `mark_finished` 函数

**Files:**
- Modify: `src/agent_provider/installations.rs`（在文件末尾、`#[cfg(test)] mod tests` 之前追加 `mark_finished` 与 `get_installation`）
- Test: 同文件 `tests` 模块

- [ ] **Step 1: 写失败测试**

在 `src/agent_provider/installations.rs` 的 `mod tests` 末尾追加：

```rust
    #[test]
    fn mark_finished_writes_status_and_finished_at() {
        let (_d, db) = db_with_agent();
        // 先插一行 running installation
        let inst_id = "inst-1".to_string();
        db.conn().unwrap().execute(
            "insert into ap_installations (id, agent_id, kind, action_run_id, status, started_at) \
             values (?1, 'claude-code', 'install', 'run-1', 'running', '2026-08-29T00:00:00Z')",
            rusqlite::params![inst_id],
        ).unwrap();

        mark_finished(&db, &inst_id, "success", "2026-08-29T00:01:00Z").unwrap();

        let (status, finished_at): (String, Option<String>) = db.conn().unwrap()
            .query_row(
                "select status, finished_at from ap_installations where id = ?1",
                rusqlite::params![inst_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(status, "success");
        assert_eq!(finished_at.as_deref(), Some("2026-08-29T00:01:00Z"));
    }
```

- [ ] **Step 2: 运行测试，验证失败**

Run: `cargo test --bin aione-cli agent_provider::installations::tests::mark_finished_writes_status_and_finished_at 2>&1 | tail -20`
Expected: error[E0425]: cannot find function `mark_finished`

- [ ] **Step 3: 实现 `mark_finished`**

在 `src/agent_provider/installations.rs` 的 `list_installations` 之后（`#[cfg(test)]` 之前）追加：

```rust
pub fn mark_finished(
    db: &Database,
    installation_id: &str,
    status: &str,
    finished_at: &str,
) -> anyhow::Result<()> {
    let conn = db.conn()?;
    // 只更新 status='running' 的行，避免 status_watcher 与 SSE handler
    // 同时写终态时的 last-write-wins：第二次调用 n=0 直接 bail。
    let n = conn.execute(
        "update ap_installations set status = ?2, finished_at = ?3 \
         where id = ?1 and status = 'running'",
        rusqlite::params![installation_id, status, finished_at],
    )?;
    if n == 0 {
        anyhow::bail!(
            "installation '{installation_id}' not found or already terminal"
        );
    }
    Ok(())
}
```

- [ ] **Step 4: 再跑测试，验证通过**

Run: `cargo test --bin aione-cli agent_provider::installations::tests::mark_finished_writes_status_and_finished_at 2>&1 | tail -10`
Expected: `1 passed; 0 failed`

- [ ] **Step 5: Commit**

```bash
git add src/agent_provider/installations.rs
git commit -m "feat(agent-provider): add mark_finished for installation status updates"
```

---

## Task 2: 后端 `get_installation` 函数

**Files:**
- Modify: `src/agent_provider/installations.rs`

- [ ] **Step 1: 写失败测试**

追加：

```rust
    #[test]
    fn get_installation_returns_row_or_none() {
        let (_d, db) = db_with_agent();
        // 不存在
        assert!(get_installation(&db, "missing").unwrap().is_none());

        // 插入后能查到
        db.conn().unwrap().execute(
            "insert into ap_installations (id, agent_id, kind, action_run_id, status, started_at) \
             values ('inst-x', 'claude-code', 'install', 'run-x', 'running', '2026-08-29T00:00:00Z')",
            [],
        ).unwrap();

        let got = get_installation(&db, "inst-x").unwrap().unwrap();
        assert_eq!(got.id, "inst-x");
        assert_eq!(got.status, "running");
        assert_eq!(got.action_run_id.as_deref(), Some("run-x"));
    }
```

- [ ] **Step 2: 运行测试，验证失败**

Run: `cargo test --bin aione-cli agent_provider::installations::tests::get_installation_returns_row_or_none 2>&1 | tail -10`
Expected: error[E0425]: cannot find function `get_installation`

- [ ] **Step 3: 实现 `get_installation`**

在 `list_installations` 之后追加：

```rust
pub fn get_installation(db: &Database, installation_id: &str) -> anyhow::Result<Option<Installation>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, agent_id, kind, action_run_id, status, started_at, finished_at \
         from ap_installations where id = ?1",
    )?;
    let mut rows = stmt.query([installation_id])?;
    let Some(row) = rows.next()? else { return Ok(None); };
    Ok(Some(Installation {
        id: row.get(0)?,
        agent_id: row.get(1)?,
        kind: row.get(2)?,
        action_run_id: row.get(3)?,
        status: row.get(4)?,
        started_at: row.get(5)?,
        finished_at: row.get(6)?,
    }))
}
```

- [ ] **Step 4: 再跑测试，验证通过**

Run: `cargo test --bin aione-cli agent_provider::installations::tests::get_installation_returns_row_or_none 2>&1 | tail -10`
Expected: `1 passed; 0 failed`

- [ ] **Step 5: Commit**

```bash
git add src/agent_provider/installations.rs
git commit -m "feat(agent-provider): add get_installation helper"
```

---

## Task 3: 后端 `trigger_install` 幂等性

**Files:**
- Modify: `src/agent_provider/installations.rs`（改 `trigger_install` 顶部加幂等检查）

- [ ] **Step 1: 写失败测试**

追加：

```rust
    #[tokio::test]
    async fn trigger_install_is_idempotent_when_running() {
        use crate::action::{ActionRunManager, LogRetention};

        let (_d, db) = db_with_agent();
        let runs = ActionRunManager::new(db.clone(), LogRetention::default());

        // 第一次触发
        let first = trigger_install(
            &db,
            &runs,
            "claude-code",
            InstallRequest { kind: InstallKind::Install },
        ).await.unwrap();
        assert_eq!(first.status, "running");
        let first_run_id = first.action_run_id.clone().unwrap();

        // 第二次触发：应复用同一条 running 记录
        let second = trigger_install(
            &db,
            &runs,
            "claude-code",
            InstallRequest { kind: InstallKind::Install },
        ).await.unwrap();
        assert_eq!(second.id, first.id, "应当返回同一条 installation");
        assert_eq!(second.action_run_id, Some(first_run_id.clone()), "action_run_id 不变");
    }
```

> 注意：本测试会真实启动一个 `ActionRunManager::run`，需要 agent_registry 里 `claude-code` 的 `install_cmd` 在测试环境不阻塞。现有 `trigger_install` 已通过 `runs.run(def, ...)` 执行；为了让测试不挂，`AGENT_REGISTRY` 中的 `install_cmd` 是真命令（如 `npm install -g ...`），可能没装。
>
> 简化方案：把 `trigger_install` 的幂等检查放在 `runs.run` 调用**之前**，这样测试可断言"没启动第二次 run"而不必等真命令退出。下面 Step 3 的实现直接走这条路。

- [ ] **Step 2: 运行测试，验证失败（应编译失败或行为不对）**

Run: `cargo test --bin aione-cli agent_provider::installations::tests::trigger_install_is_idempotent_when_running 2>&1 | tail -15`
Expected: 当前 `trigger_install` 没幂等检查，第二次调用会启动新 run，断言 `second.id == first.id` 失败。

- [ ] **Step 3: 改 `trigger_install` 加幂等检查**

把 `src/agent_provider/installations.rs` 的 `trigger_install` 函数体改为：

```rust
pub async fn trigger_install(
    db: &Database,
    runs: &ActionRunManager,
    agent_id: &str,
    req: InstallRequest,
) -> anyhow::Result<Installation> {
    let spec = spec_for(agent_id).ok_or_else(|| anyhow::anyhow!("unknown agent '{agent_id}'"))?;
    let kind_str = match req.kind {
        InstallKind::Install => "install",
        InstallKind::Upgrade => "upgrade",
    };

    // 幂等检查：同 agent_id + kind 已有 running → 直接返回
    if let Some(existing) = find_running_installation(db, agent_id, kind_str)? {
        return Ok(existing);
    }

    let def = command_def_for(spec);
    let started = runs.run(def, ActionRunRequest::default()).await?;

    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    db.conn()?.execute(
        "insert into ap_installations (id, agent_id, kind, action_run_id, status, started_at) \
         values (?1, ?2, ?3, ?4, 'running', ?5)",
        rusqlite::params![id, agent_id, kind_str, started.meta.id, now],
    )?;

    // status worker
    let installation_id = id.clone();
    let runs_clone = runs.clone();
    let db_clone = db.clone();
    let run_id = started.meta.id.clone();
    tokio::spawn(async move {
        status_watcher(runs_clone, db_clone, run_id, installation_id).await;
    });

    Ok(Installation {
        id,
        agent_id: agent_id.into(),
        kind: kind_str.into(),
        action_run_id: Some(started.meta.id),
        status: "running".into(),
        started_at: now,
        finished_at: None,
    })
}
```

并在 `list_installations` 之后追加两个新函数：

```rust
fn find_running_installation(
    db: &Database,
    agent_id: &str,
    kind: &str,
) -> anyhow::Result<Option<Installation>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, agent_id, kind, action_run_id, status, started_at, finished_at \
         from ap_installations \
         where agent_id = ?1 and kind = ?2 and status = 'running' \
         order by started_at desc limit 1",
    )?;
    let mut rows = stmt.query(rusqlite::params![agent_id, kind])?;
    let Some(row) = rows.next()? else { return Ok(None); };
    Ok(Some(Installation {
        id: row.get(0)?,
        agent_id: row.get(1)?,
        kind: row.get(2)?,
        action_run_id: row.get(3)?,
        status: row.get(4)?,
        started_at: row.get(5)?,
        finished_at: row.get(6)?,
    }))
}

async fn status_watcher(
    runs: ActionRunManager,
    db: Database,
    run_id: String,
    installation_id: String,
) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let Some(snap) = runs.get(&run_id, crate::action::LogInclusion::None).await else {
            // run 已不在内存（可能被清掉），break 让 SSE handler 兜底
            break;
        };
        use crate::action::ActionRunStatus;
        let ap_status = match snap.meta.status {
            ActionRunStatus::Running | ActionRunStatus::Stopping => continue,
            ActionRunStatus::Exited => "success",
            ActionRunStatus::Failed => "failed",
            ActionRunStatus::Stopped => "stopped",
            ActionRunStatus::Abandoned => "failed",
        };
        let now = chrono::Utc::now().to_rfc3339();
        if let Err(e) = mark_finished(&db, &installation_id, ap_status, &now) {
            tracing::warn!(error = %e, installation_id = %installation_id, "status_watcher mark_finished failed");
        }
        break;
    }
}
```

- [ ] **Step 4: 跑测试验证通过**

Run: `cargo test --bin aione-cli agent_provider::installations::tests::trigger_install_is_idempotent_when_running 2>&1 | tail -15`
Expected: `1 passed; 0 failed`

- [ ] **Step 5: 跑所有 installations 测试，确保没破坏**

Run: `cargo test --bin aione-cli agent_provider::installations 2>&1 | tail -15`
Expected: 所有 `installations::tests::*` 通过

- [ ] **Step 6: Commit**

```bash
git add src/agent_provider/installations.rs
git commit -m "feat(agent-provider): trigger_install idempotent + spawn status worker"
```

---

## Task 4: 后端 `list_installations` HTTP handler + 路由

**Files:**
- Modify: `src/agent_provider/api.rs`（在文件 `agents` 区域追加 handler + 在 `router()` 注册路由）

- [ ] **Step 1: 注册新路由**

在 `src/agent_provider/api.rs` 的 `router()` 函数（已存在的 `.route("/api/agent-provider/agents/:id/install", ...)` 行之后）追加：

```rust
        .route(
            "/api/agent-provider/agents/:id/installations",
            get(list_installations),
        )
```

- [ ] **Step 2: 添加 handler**

在 `src/agent_provider/api.rs` 的 `refresh_agents` 函数之后追加：

```rust
async fn list_installations(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<agent_provider::installations::Installation>>, axum::http::StatusCode> {
    agent_provider::installations::list_installations(&s.inner.db, &id)
        .map(Json)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}
```

- [ ] **Step 3: 编译验证**

Run: `cargo build 2>&1 | tail -10`
Expected: 无 error（可能 1 个 warning 提示 `list_installations` 是新代码）

- [ ] **Step 4: 手测端点**

Run:
```bash
# 假设 aione-cli 已起来；用 dev token 登录（按项目实际流程），然后：
curl -s -b cookies.txt http://127.0.0.1:37891/api/agent-provider/agents/claude-code/installations | head -c 500
```
Expected: 返回 JSON 数组（可能是 `[]`，取决于 DB）

- [ ] **Step 5: Commit**

```bash
git add src/agent_provider/api.rs
git commit -m "feat(agent-provider): GET /agents/:id/installations endpoint"
```

---

## Task 5: 后端 SSE handler `stream_installation_logs`

**Files:**
- Modify: `src/agent_provider/api.rs`

- [ ] **Step 1: 在文件顶部加 use**

在 `src/agent_provider/api.rs` 的 `use` 区域追加：

```rust
use axum::response::sse::{Event, KeepAlive, Sse};
use std::convert::Infallible;
use std::time::Duration;
use tokio_stream::StreamExt;
```

> 如果项目里已有这些 import，跳过。

- [ ] **Step 2: 注册 SSE 路由**

在 `list_installations` 路由行之后追加：

```rust
        .route(
            "/api/agent-provider/installations/:installation_id/logs/events",
            get(stream_installation_logs),
        )
```

- [ ] **Step 3: 实现 handler**

在 `list_installations` handler 之后追加：

```rust
async fn stream_installation_logs(
    State(s): State<AppState>,
    Path(installation_id): Path<String>,
) -> Result<
    Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>>,
    axum::http::StatusCode,
> {
    let installation = match agent_provider::installations::get_installation(&s.inner.db, &installation_id) {
        Ok(Some(i)) => i,
        Ok(None) => return Err(axum::http::StatusCode::NOT_FOUND),
        Err(_) => return Err(axum::http::StatusCode::INTERNAL_SERVER_ERROR),
    };
    let action_run_id = match installation.action_run_id {
        Some(id) => id,
        None => return Err(axum::http::StatusCode::NOT_FOUND),
    };

    let mut rx = s.inner.action_runs.subscribe_all();
    let db = s.inner.db.clone();
    let installation_id_for_stream = installation_id.clone();

    let stream = async_stream::stream! {
        // 初始 snapshot
        let initial_slice = match db.load_run_logs(&action_run_id, None, 5000) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!(error = %e, "SSE initial snapshot failed");
                return;
            }
        };
        let initial_status = match db.get_run_meta(&action_run_id) {
            Ok(m) => status_to_ap_status(&m.status).to_string(),
            Err(_) => "running".to_string(),
        };
        yield Ok(Event::default()
            .event("snapshot")
            .data(serde_json::json!({
                "slice": initial_slice,
                "status": initial_status,
            }).to_string()));

        let mut last_total = initial_slice.total_lines;
        let mut current_status = initial_status;

        if is_ap_status_terminal(&current_status) {
            return;
        }

        loop {
            match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
                Ok(Ok(snapshots)) => {
                    let matched = snapshots.into_iter().find(|s| s.meta.id == action_run_id);
                    let Some(snap) = matched else { continue; };

                    if let Ok(slice) = db.load_run_logs(&action_run_id, None, 5000) {
                        if slice.total_lines > last_total {
                            yield Ok(Event::default()
                                .event("log")
                                .data(serde_json::json!({"slice": slice}).to_string()));
                            last_total = slice.total_lines;
                        }
                    }

                    let new_status = status_to_ap_status(&snap.meta.status).to_string();
                    if new_status != current_status {
                        current_status = new_status.clone();
                        yield Ok(Event::default()
                            .event("status")
                            .data(serde_json::json!({"status": current_status}).to_string()));
                        if is_ap_status_terminal(&current_status) {
                            let _ = agent_provider::installations::mark_finished(
                                &db,
                                &installation_id_for_stream,
                                &current_status,
                                &chrono::Utc::now().to_rfc3339(),
                            );
                            return;
                        }
                    }
                }
                Ok(Err(_recv_err)) => {}
                Err(_timeout) => {
                    if let Ok(m) = db.get_run_meta(&action_run_id) {
                        let new_status = status_to_ap_status(&m.status).to_string();
                        if new_status != current_status {
                            current_status = new_status.clone();
                            yield Ok(Event::default()
                                .event("status")
                                .data(serde_json::json!({"status": current_status}).to_string()));
                            if is_ap_status_terminal(&current_status) {
                                let _ = agent_provider::installations::mark_finished(
                                    &db,
                                    &installation_id_for_stream,
                                    &current_status,
                                    &chrono::Utc::now().to_rfc3339(),
                                );
                                return;
                            }
                        }
                    }
                }
            }
        }
    };

    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

fn status_to_ap_status(s: &crate::action::ActionRunStatus) -> &'static str {
    use crate::action::ActionRunStatus;
    match s {
        ActionRunStatus::Running | ActionRunStatus::Stopping => "running",
        ActionRunStatus::Exited => "success",
        ActionRunStatus::Failed => "failed",
        ActionRunStatus::Stopped => "stopped",
        ActionRunStatus::Abandoned => "failed",
    }
}

fn is_ap_status_terminal(s: &str) -> bool {
    matches!(s, "success" | "failed" | "stopped")
}
```

- [ ] **Step 4: 编译验证**

Run: `cargo build 2>&1 | tail -20`
Expected: 编译通过。`get_run_meta` 在 `Database` 上可能不存在 —— 若编译报 `no method named get_run_meta`，先看 `src/db.rs` 有没有类似方法（如 `get_run` / `run_status`）。如有同名方法，替换之。

- [ ] **Step 5: 手测 SSE 端点**

Run:
```bash
# 先触发一次 install 拿到 installation_id（参考 spec 测试计划）
curl -N -b cookies.txt \
  http://127.0.0.1:37891/api/agent-provider/installations/<installation_id>/logs/events | head -20
```
Expected: 输出 SSE 帧，第一帧 `event: snapshot`，数据为 JSON

- [ ] **Step 6: Commit**

```bash
git add src/agent_provider/api.rs
git commit -m "feat(agent-provider): SSE endpoint for installation logs"
```

---

## Task 6: 前端 `types.ts` 扩展 Installation.status

**Files:**
- Modify: `web/src/features/agent-provider/types.ts`

- [ ] **Step 1: 改 `Installation.status` 类型**

找到 `web/src/features/agent-provider/types.ts` 的 `Installation` interface，替换为：

```ts
export interface Installation {
  id: string
  agent_id: string
  kind: 'install' | 'upgrade'
  action_run_id: string | null
  status: 'running' | 'success' | 'failed' | 'stopped'
  started_at: string
  finished_at: string | null
}
```

- [ ] **Step 2: 跑 typecheck**

Run: `cd web && pnpm tsc -b 2>&1 | tail -20`
Expected: 无 type error（其他文件原本只断言 `status: 'running'`，后续 task 会放宽）

- [ ] **Step 3: Commit**

```bash
git add web/src/features/agent-provider/types.ts
git commit -m "feat(agent-provider-web): extend Installation.status union"
```

---

## Task 7: 前端 `api.ts` 加 listInstallations

**Files:**
- Modify: `web/src/features/agent-provider/api.ts`

- [ ] **Step 1: 在 `agentProviderApi` 对象里追加**

找到 `installAgent` 行附近（`agents` 分组下），追加：

```ts
  listInstallations: (agentId: string) =>
    api<Installation[]>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/installations`),
```

- [ ] **Step 2: 跑 typecheck**

Run: `cd web && pnpm tsc -b 2>&1 | tail -10`
Expected: 通过

- [ ] **Step 3: Commit**

```bash
git add web/src/features/agent-provider/api.ts
git commit -m "feat(agent-provider-web): listInstallations API"
```

---

## Task 8: 前端 `useAgents.ts` 加 useInstallations

**Files:**
- Modify: `web/src/features/agent-provider/hooks/useAgents.ts`

- [ ] **Step 1: 扩展 agentKeys**

把 `agentKeys` 对象改为：

```ts
export const agentKeys = {
  all: ['agent-provider', 'agents'] as const,
  detail: (id: string) => [...agentKeys.all, id] as const,
  configs: (id: string) => [...agentKeys.all, id, 'configs'] as const,
  mappings: (id: string) => [...agentKeys.all, id, 'mappings'] as const,
  binding: (id: string) => [...agentKeys.all, id, 'binding'] as const,
  installations: (id: string) => [...agentKeys.all, id, 'installations'] as const,
}
```

- [ ] **Step 2: 追加 useInstallations**

在文件末尾追加：

```ts
export function useInstallations(agentId: string | null) {
  return useQuery({
    queryKey: agentId ? agentKeys.installations(agentId) : (['agent-provider', 'agents', 'noop'] as const),
    queryFn: () =>
      agentId ? agentProviderApi.listInstallations(agentId) : Promise.resolve([]),
    enabled: !!agentId,
    refetchInterval: (query) => {
      const data = query.state.data as Array<{ status: string }> | undefined
      return data?.some((i) => i.status === 'running') ? 2000 : false
    },
  })
}
```

- [ ] **Step 3: 跑 typecheck**

Run: `cd web && pnpm tsc -b 2>&1 | tail -10`
Expected: 通过

- [ ] **Step 4: Commit**

```bash
git add web/src/features/agent-provider/hooks/useAgents.ts
git commit -m "feat(agent-provider-web): useInstallations hook with running-state polling"
```

---

## Task 9: 前端 `AgentsPanel.tsx` 按钮三态 + 单例 dialog state

**Files:**
- Modify: `web/src/features/agent-provider/AgentsPanel.tsx`

- [ ] **Step 1: 添加 import**

把 `useState` 的 import 改为：

```tsx
import { useEffect, useMemo, useState } from 'react'
```

并在文件顶部 import 列表里追加：

```tsx
import { useAgents, useAgentConfigs, useInstallAgent, useInstallations, useRefreshAgents, useUpgradeAgent } from './hooks/useAgents'
import { InstallationDialog } from './InstallationDialog'
import type { Agent, Installation } from './types'
```

- [ ] **Step 2: 改 AgentsPanel 组件主体**

把 `AgentsPanel` 函数体替换为：

```tsx
export function AgentsPanel() {
  const { t } = useI18n()
  const { data: agents = [] } = useAgents()
  const refreshMut = useRefreshAgents()
  const installMut = useInstallAgent()
  const upgradeMut = useUpgradeAgent()
  const [activeId, setActiveId] = useState<string | null>(null)
  const { data: configs = [] } = useAgentConfigs(activeId)
  const [openInstall, setOpenInstall] = useState<{ agent: Agent; installation: Installation } | null>(null)

  // 当 install/upgrade mutation 成功时，弹出对应 dialog。
  // 用 useEffect 把 React state 更新推迟到下一拍（避免在 onSuccess 回调内 set state 的 lint warning）。
  const lastInstallationId = installMut.data?.id ?? upgradeMut.data?.id
  useEffect(() => {
    if (!lastInstallationId) return
    // 只在有 running/刚返回的 installation 且 dialog 还没打开同一 id 时才开
    setOpenInstall((prev) => {
      if (prev?.installation.id === lastInstallationId) return prev
      const inst = installMut.data?.id === lastInstallationId ? installMut.data : upgradeMut.data
      const agentId = installMut.data?.id === lastInstallationId ? installMut.variables : upgradeMut.variables
      const agent = agents.find((a) => a.id === agentId)
      if (!inst || !agent) return prev
      return { agent, installation: inst }
    })
  }, [lastInstallationId, installMut.data, upgradeMut.data, installMut.variables, upgradeMut.variables, agents])

  return (
    <section className="space-y-3">
      <div className="flex items-center justify-between">
        <h2 className="text-lg font-semibold">{t('agentProvider.agents.title')}</h2>
        <Button onClick={() => refreshMut.mutate()} disabled={refreshMut.isPending}>
          {t('agentProvider.agents.refresh')}
        </Button>
      </div>
      {agents.length === 0 && (
        <p className="text-sm text-muted-foreground">{t('agentProvider.common.empty')}</p>
      )}
      <ul className="space-y-2">
        {agents.map((a) => (
          <AgentRow
            key={a.id}
            agent={a}
            active={activeId === a.id}
            installPending={installMut.isPending}
            upgradePending={upgradeMut.isPending}
            onSelect={() => setActiveId(a.id)}
            onInstallClick={() => installMut.mutate(a.id)}
            onUpgradeClick={() => upgradeMut.mutate(a.id)}
            onOpenRunningInstall={(installation) => setOpenInstall({ agent: a, installation })}
          />
        ))}
      </ul>
      {activeId && (
        <div className="space-y-4 rounded-md border p-3">
          <h3 className="text-base font-semibold">{t('agentProvider.agents.configs')}</h3>
          <AgentConfigEditor agentId={activeId} configs={configs} />
          <h3 className="text-base font-semibold">{t('agentProvider.agents.mappings')}</h3>
          <AgentMappingsEditor agentId={activeId} />
          <AgentBindingCard agentId={activeId} />
        </div>
      )}

      <InstallationDialog
        open={openInstall !== null}
        agent={openInstall?.agent ?? null}
        installation={openInstall?.installation ?? null}
        onClose={() => setOpenInstall(null)}
      />
    </section>
  )
}
```

并在文件末尾追加子组件 `AgentRow`：

```tsx
function AgentRow({
  agent: a,
  active,
  installPending,
  upgradePending,
  onSelect,
  onInstallClick,
  onUpgradeClick,
  onOpenRunningInstall,
}: {
  agent: Agent
  active: boolean
  installPending: boolean
  upgradePending: boolean
  onSelect: () => void
  onInstallClick: () => void
  onUpgradeClick: () => void
  onOpenRunningInstall: (installation: Installation) => void
}) {
  const { t } = useI18n()
  const { data: installations = [] } = useInstallations(a.kind === 'builtin' ? a.id : null)
  const activeInstallation = installations.find((i) => i.status === 'running') ?? null

  return (
    <li
      className={`cursor-pointer rounded-md border p-3 ${active ? 'border-primary' : ''}`}
      onClick={onSelect}
    >
      <div className="flex items-start justify-between">
        <div>
          <div className="font-medium">{a.display_name}</div>
          <div className="text-xs text-muted-foreground">
            {a.binary_name} · {a.kind}
            {a.installed_version
              ? ` · ${t('agentProvider.agents.installed')}: ${a.installed_version}`
              : ` · ${t('agentProvider.agents.notInstalled')}`}
          </div>
        </div>
        {a.kind === 'builtin' && (
          <div className="flex gap-2">
            {!a.installed_version && !activeInstallation && (
              <Button
                onClick={(e) => {
                  e.stopPropagation()
                  onInstallClick()
                }}
                disabled={installPending}
              >
                {t('agentProvider.agents.install')}
              </Button>
            )}
            {!a.installed_version && activeInstallation && (
              <Button
                variant="secondary"
                onClick={(e) => {
                  e.stopPropagation()
                  onOpenRunningInstall(activeInstallation)
                }}
              >
                {t('agentProvider.agents.installing')}
              </Button>
            )}
            {a.installed_version && (
              <Button
                variant="ghost"
                onClick={(e) => {
                  e.stopPropagation()
                  onUpgradeClick()
                }}
                disabled={upgradePending}
              >
                {t('agentProvider.agents.upgrade')}
              </Button>
            )}
          </div>
        )}
      </div>
    </li>
  )
}
```

- [ ] **Step 3: 跑 typecheck（这一步会因 InstallationDialog 未建而失败，正常）**

Run: `cd web && pnpm tsc -b 2>&1 | tail -10`
Expected: 错误 `Cannot find module './InstallationDialog'` —— 下一个 task 创建

- [ ] **Step 4: 不 commit，继续下一 task**

---

## Task 10: 前端新建 `InstallationDialog.tsx`

**Files:**
- Create: `web/src/features/agent-provider/InstallationDialog.tsx`

- [ ] **Step 1: 写文件**

```tsx
// web/src/features/agent-provider/InstallationDialog.tsx
import { useEffect, useMemo, useRef, useState } from 'react'
import { Dialog } from '../../components/ui/dialog'
import { Button } from '../../components/ui/button'
import { isScrolledToBottom, scrollElementToBottom, stripAnsi } from '../../lib/logs'
import { useI18n } from '../../i18n'
import type { Agent, Installation } from './types'

type ApStatus = 'running' | 'success' | 'failed' | 'stopped'

type LogLine = {
  seq: number
  created_at: string
  stream: 'stdout' | 'stderr'
  data: string
}

function eventStreamUrl(installationId: string): string {
  const base = (import.meta.env.VITE_API_BASE_URL ?? (import.meta.env.DEV ? 'http://127.0.0.1:37891' : '')).replace(/\/$/, '')
  return `${base}/api/agent-provider/installations/${encodeURIComponent(installationId)}/logs/events`
}

export function InstallationDialog({
  open,
  agent,
  installation,
  onClose,
}: {
  open: boolean
  agent: Agent | null
  installation: Installation | null
  onClose: () => void
}) {
  const { t } = useI18n()
  const [lines, setLines] = useState<LogLine[]>([])
  const [status, setStatus] = useState<ApStatus | null>(installation?.status ?? null)
  const [stopPending, setStopPending] = useState(false)
  const [stopError, setStopError] = useState<string | null>(null)
  const logRef = useRef<HTMLDivElement | null>(null)
  const stickToBottomRef = useRef(true)

  // open 变化时重置状态
  useEffect(() => {
    if (!open) return
    setLines([])
    setStatus(installation?.status ?? null)
    setStopError(null)
  }, [open, installation?.id])

  // 自动滚到底（用户向上滚时停止）
  useEffect(() => {
    const el = logRef.current
    if (!el) return
    const onScroll = () => {
      stickToBottomRef.current = isScrolledToBottom(el)
    }
    el.addEventListener('scroll', onScroll)
    return () => el.removeEventListener('scroll', onScroll)
  }, [open])

  useEffect(() => {
    if (!open) return
    const el = logRef.current
    if (el && stickToBottomRef.current) {
      scrollElementToBottom(el)
    }
  }, [lines.length, open])

  // SSE 订阅
  useEffect(() => {
    if (!open || !installation?.id) return
    const url = eventStreamUrl(installation.id)
    const es = new EventSource(url, { withCredentials: true })

    es.addEventListener('snapshot', (ev) => {
      try {
        const payload = JSON.parse((ev as MessageEvent).data) as { slice: { stdout_lines: LogLine[]; stderr_lines: LogLine[] }; status: ApStatus }
        const merged: LogLine[] = [
          ...payload.slice.stdout_lines.map((l) => ({ ...l, stream: 'stdout' as const })),
          ...payload.slice.stderr_lines.map((l) => ({ ...l, stream: 'stderr' as const })),
        ].sort((a, b) => a.seq - b.seq)
        setLines(merged)
        setStatus(payload.status)
      } catch (e) {
        console.error('snapshot parse failed', e)
      }
    })

    es.addEventListener('log', (ev) => {
      try {
        const payload = JSON.parse((ev as MessageEvent).data) as { slice: { stdout_lines: Omit<LogLine, 'stream'>[]; stderr_lines: Omit<LogLine, 'stream'>[] } }
        const incoming: LogLine[] = [
          ...payload.slice.stdout_lines.map((l) => ({ ...l, stream: 'stdout' as const })),
          ...payload.slice.stderr_lines.map((l) => ({ ...l, stream: 'stderr' as const })),
        ]
        setLines((prev) => {
          const known = new Set(prev.map((l) => l.seq))
          const fresh = incoming.filter((l) => !known.has(l.seq))
          if (fresh.length === 0) return prev
          return [...prev, ...fresh].sort((a, b) => a.seq - b.seq)
        })
      } catch (e) {
        console.error('log parse failed', e)
      }
    })

    es.addEventListener('status', (ev) => {
      try {
        const payload = JSON.parse((ev as MessageEvent).data) as { status: ApStatus }
        setStatus(payload.status)
      } catch (e) {
        console.error('status parse failed', e)
      }
    })

    es.onerror = () => {
      // 后端终态会主动关流，这里只关不重连
      es.close()
    }

    return () => {
      es.close()
    }
  }, [open, installation?.id])

  const title = useMemo(() => {
    if (!agent) return t('agentProvider.installations.title')
    const statusLabel = status ? t(`agentProvider.installations.status.${status}`) : ''
    return `${agent.display_name} · ${statusLabel}`
  }, [agent, status, t])

  async function handleStop() {
    if (!installation?.action_run_id) return
    setStopPending(true)
    setStopError(null)
    try {
      // 复用项目里现有的 stop action run API
      const mod = await import('../../lib/api')
      const stopFn = (mod as { stopActionRun?: (id: string) => Promise<unknown> }).stopActionRun
      if (!stopFn) throw new Error('stopActionRun 未在 lib/api 暴露')
      await stopFn(installation.action_run_id)
      // 状态由 SSE 推 'stopped'，此处不需要手动 setStatus
    } catch (e) {
      setStopError(e instanceof Error ? e.message : String(e))
    } finally {
      setStopPending(false)
    }
  }

  if (!open || !installation) return null

  return (
    <Dialog open={open} title={title} onClose={onClose}>
      <div className="space-y-3">
        {stopError && (
          <div className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-sm text-destructive">
            {stopError}
          </div>
        )}
        <div
          ref={logRef}
          className="max-h-[60vh] min-h-[200px] overflow-auto rounded-md border bg-muted/30 p-3 font-mono text-xs leading-5"
        >
          {lines.length === 0 ? (
            <p className="text-muted-foreground">{t('agentProvider.installations.empty')}</p>
          ) : (
            lines.map((l) => (
              <div
                key={`${l.stream}-${l.seq}`}
                className={l.stream === 'stderr' ? 'text-destructive' : 'text-foreground'}
              >
                {stripAnsi(l.data)}
              </div>
            ))
          )}
        </div>
      </div>
      <div className="mt-4 flex items-center justify-end gap-2 border-t pt-3">
        {status === 'running' && (
          <Button type="button" variant="destructive" onClick={handleStop} disabled={stopPending}>
            {stopPending ? t('common.loading') : t('agentProvider.installations.stop')}
          </Button>
        )}
        <Button type="button" variant="ghost" onClick={onClose}>
          {t('agentProvider.installations.close')}
        </Button>
      </div>
    </Dialog>
  )
}
```

- [ ] **Step 2: 验证 `stopActionRun` 实际导出**

在 `web/src/lib/api.ts` 搜索 `stopActionRun`：
Run: `grep -n "stopActionRun" web/src/lib/api.ts`

- [ ] **Step 3: 若 grep 不到，改用 fetch 直接调**

把 `handleStop` 函数体的 `import('../../lib/api')` 替换为：

```ts
      const res = await fetch(`/api/action-runs/${encodeURIComponent(installation.action_run_id)}/stop`, {
        method: 'POST',
        credentials: 'include',
      })
      if (!res.ok) {
        const text = await res.text()
        throw new Error(text || res.statusText)
      }
```

- [ ] **Step 4: 跑 typecheck**

Run: `cd web && pnpm tsc -b 2>&1 | tail -15`
Expected: 通过

- [ ] **Step 5: 跑 build**

Run: `cd web && pnpm build 2>&1 | tail -10`
Expected: vite build 成功

- [ ] **Step 6: Commit**

```bash
git add web/src/features/agent-provider/InstallationDialog.tsx
git commit -m "feat(agent-provider-web): InstallationDialog with SSE log streaming"
```

---

## Task 11: 前端 i18n 增 key

**Files:**
- Modify: `web/src/i18n/locales/zh-CN/agent-provider.json`

- [ ] **Step 1: 追加 key**

把 `"agents"` 对象改为：

```json
  "agents": {
    "title": "本地智能体",
    "refresh": "刷新扫描",
    "install": "安装",
    "installing": "安装中",
    "upgrade": "升级",
    "addCustom": "添加自定义",
    "configs": "配置文件",
    "mappings": "模型映射",
    "installed": "已安装",
    "notInstalled": "未安装"
  },
```

并在 `agentProvider` 对象顶层（紧跟 `agents` 之后）追加：

```json
  "installations": {
    "title": "安装日志",
    "status": {
      "running": "正在安装",
      "success": "安装成功",
      "failed": "安装失败",
      "stopped": "已停止"
    },
    "stop": "停止安装",
    "close": "关闭",
    "empty": "暂无日志"
  },
```

- [ ] **Step 2: 跑 typecheck + build**

Run: `cd web && pnpm tsc -b && pnpm build 2>&1 | tail -10`
Expected: 通过

- [ ] **Step 3: Commit**

```bash
git add web/src/i18n/locales/zh-CN/agent-provider.json
git commit -m "feat(agent-provider-web): i18n keys for installation dialog"
```

---

## Task 12: 端到端手测清单

**Files:** 浏览器/curl

- [ ] **Step 1: 起 dev server**

Run: `cargo run --bin aione-cli -- serve --port 37891`（或项目实际启动方式）
Expected: aione-cli 监听 37891

- [ ] **Step 2: 浏览器进入 agent-provider → Agents**

操作：浏览器开 `http://127.0.0.1:37891`，进入 AI 服务商 → 智能体 tab
Expected: 看到 4 个 builtin agent

- [ ] **Step 3: 点击「安装」（以 hermes 为例）**

操作：点 hermes 的「安装」
Expected: 弹窗立刻出现，title 显示 "Hermes · 正在安装"，body 内日志实时滚动

- [ ] **Step 4: 同一按钮再点一次（dialog 已打开）**

操作：在 dialog 已打开状态下，再点页面上的「安装中」按钮（如果还有）
Expected: 不触发新 mutation；dialog 内容保持

- [ ] **Step 5: 刷新页面**

操作：F5
Expected:
- hermes 按钮显示「安装中」
- 点「安装中」→ 弹窗重新打开，能看到完整日志（从 snapshot 开始）

- [ ] **Step 6: 等安装完成**

Expected:
- dialog 内 status 变 "安装成功"
- 刷新后按钮变成「升级」（有 installed_version）
- 浏览器 DevTools 看 SSE：`event: status` 收到，最后流关闭

- [ ] **Step 7: 测「停止」**

操作：再触发一次 install（或对一个还未装的 agent），dialog 打开后点「停止」
Expected:
- status 变 "已停止"
- 流关闭
- 按钮恢复「安装」

- [ ] **Step 8: 测直接调 REST 幂等**

Run:
```bash
INSTALLATION_ID=$(curl -s -b cookies.txt -X POST http://127.0.0.1:37891/api/agent-provider/agents/codex/install | jq -r .id)
curl -s -b cookies.txt -X POST http://127.0.0.1:37891/api/agent-provider/agents/codex/install | jq .id
```
Expected: 两次返回同一个 `id`

- [ ] **Step 9: 测 SSE 端点**

Run:
```bash
curl -N -b cookies.txt \
  http://127.0.0.1:37891/api/agent-provider/installations/$INSTALLATION_ID/logs/events | head -10
```
Expected: 第一行 `event: snapshot`，第二行 `data: {…}`

- [ ] **Step 10: 全 cargo test 跑一遍**

Run: `cargo test --lib 2>&1 | tail -10`
Expected: 全部通过

---

## Done

至此所有 task 完成。前后端在 master 分支上构建并通过冒烟测试，可提交 PR。
