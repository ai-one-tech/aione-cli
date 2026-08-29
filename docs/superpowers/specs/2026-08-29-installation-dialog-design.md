# 安装日志弹窗 + 跨刷新持久化 设计

**Date**: 2026-08-29
**Status**: Approved
**Scope**: agent-provider 模块的 install/upgrade 流程

---

## 目标

让用户能直观地看到安装/升级的实时进度，并把"安装中"这个状态做成服务端权威的、可跨页面刷新恢复的状态。

具体行为：
1. 点击「安装」或「升级」按钮 → 立刻弹出 dialog，dialog 内实时显示后台子进程的 stdout/stderr。
2. 同一 agent 在 install/upgrade 尚未结束时，重复点击按钮不会启动第二个进程。
3. 页面刷新后，按钮仍显示「安装中」（从服务端权威状态恢复）。
4. 安装/升级完成后，按钮自动切回「升级」（安装成功的）/ 显示失败标识（升级失败）；dialog 也自动更新状态徽标。
5. dialog 提供「停止安装」按钮（已存在 `POST /api/action-runs/:id/stop`）。
6. 同一时刻只允许一个安装 dialog。

---

## 设计

### 一、Backend（Rust）

#### 1. `src/agent_provider/installations.rs`

**`trigger_install` 改造**：
- 在执行 `runs.run` 之前，先查 `ap_installations` 是否已有同 `agent_id` + `kind` 且 `status='running'` 的记录
  - 如果有，**直接返回该记录**（同时把已有的 `action_run_id` 带回来），不再调用 `runs.run`，避免多份 `npm install -g` 并行
- spawn 一个 `tokio::spawn` 后台 task `status_watcher`：
  - 每 1s 轮询 `runs.get(action_run_id).await.meta.status`
  - 当 status 进入终态（Exited/Failed/Stopped/Abandoned）时：
    - 调用 `mark_finished(db, installation_id, status_string, finished_at)`
    - 在 `ap_installations` 表写入 `status` 与 `finished_at`
  - 退出 task
- `mark_finished` 是新公开函数，写 `update ap_installations set status=?2, finished_at=?3 where id=?1`

**新增 `list_installations(db, agent_id)`**（已存在但路由未挂），按 `started_at desc` 返回该 agent 全部 installation（含历史）。

#### 2. `src/agent_provider/api.rs`

新增两个路由：

**(a) GET 列表（与 SSE 共用 path，前缀不同）**

```rust
.route("/api/agent-provider/agents/:id/installations", get(list_installations))
.route(
    "/api/agent-provider/installations/:installation_id/logs/events",
    get(stream_installation_logs),
)
```

handler：

```rust
async fn list_installations(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<Installation>>, StatusCode> {
    installations::list_installations(&s.inner.db, &id)
        .map(Json)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
```

**(b) GET SSE 日志流（专用端点，不走现有 `/api/realtime` WebSocket）**

```rust
use axum::response::sse::{Sse, Event, KeepAlive};
use std::convert::Infallible;
use std::time::Duration;
use tokio_stream::StreamExt;

async fn stream_installation_logs(
    State(s): State<AppState>,
    Path(installation_id): Path<String>,
) -> Result<Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>>, ApiError> {
    // 1. 查 installation → 拿 action_run_id（404 如果 installation 不存在）
    let installation = installations::get_installation(&s.inner.db, &installation_id)?;
    let action_run_id = installation
        .action_run_id
        .ok_or_else(|| ApiError::not_found("installation has no action_run_id yet"))?;

    // 2. 订阅 action_runs 内部 broadcast channel
    let mut rx = s.inner.action_runs.subscribe_all();
    let db = s.inner.db.clone();

    let stream = async_stream::stream! {
        // 初始快照：拉全部 chunks + 当前 status
        let initial_slice = match db.load_run_logs(&action_run_id, None, 5000) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!(error = %e, "SSE initial snapshot failed");
                return;
            }
        };
        let initial_status = match db.get_run_meta(&action_run_id) {
            Ok(m) => status_to_ap_status(&m.status),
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

        // 终态后主动结束流
        if is_terminal_status(&current_status) {
            return;
        }

        loop {
            // 等 broadcast，超时也重读一次防止 missed event
            match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
                Ok(Ok(snapshots)) => {
                    // 过滤到当前 run
                    let matched = snapshots.into_iter()
                        .find(|s| s.meta.id == action_run_id);
                    let Some(snap) = matched else { continue };

                    // 拉新 chunks（diff via total_lines）
                    if let Ok(slice) = db.load_run_logs(&action_run_id, None, 5000) {
                        if slice.total_lines > last_total {
                            // 取 last_total 之后的行；实现上重读全量再 skip N
                            // 简化：返回全量，前端按 seq 去重
                            let new_payload = serde_json::json!({
                                "slice": slice,
                            });
                            yield Ok(Event::default()
                                .event("log")
                                .data(new_payload.to_string()));
                            last_total = slice.total_lines;
                        }
                    }

                    let new_status = status_to_ap_status(&snap.meta.status);
                    if new_status != current_status {
                        current_status = new_status.clone();
                        yield Ok(Event::default()
                            .event("status")
                            .data(serde_json::json!({"status": current_status}).to_string()));
                        if is_terminal_status(&current_status) {
                            // 终态 → flush mark_finished → 关流
                            let _ = installations::mark_finished(
                                &db,
                                &installation_id,
                                &current_status,
                                &chrono::Utc::now().to_rfc3339(),
                            );
                            return;
                        }
                    }
                }
                Ok(Err(_recv_err)) => {
                    // broadcast lagged/closed：继续轮询 DB
                }
                Err(_timeout) => {
                    // 5s 没事件 → 主动检查 status 兜底（防止 broadcast miss）
                    if let Ok(m) = db.get_run_meta(&action_run_id) {
                        let new_status = status_to_ap_status(&m.status);
                        if new_status != current_status {
                            current_status = new_status.clone();
                            yield Ok(Event::default()
                                .event("status")
                                .data(serde_json::json!({"status": current_status}).to_string()));
                            if is_terminal_status(&current_status) {
                                let _ = installations::mark_finished(
                                    &db,
                                    &installation_id,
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

    Ok(Sse::new(stream).keep_alive(
        KeepAlive::new().interval(Duration::from_secs(15))
    ))
}

// ActionRunStatus → ap_installations.status 字符串
fn status_to_ap_status(s: &ActionRunStatus) -> String {
    match s {
        ActionRunStatus::Running | ActionRunStatus::Stopping => "running".into(),
        ActionRunStatus::Exited => "success".into(),
        ActionRunStatus::Failed => "failed".into(),
        ActionRunStatus::Stopped => "stopped".into(),
        ActionRunStatus::Abandoned => "failed".into(),
    }
}

fn is_terminal_status(s: &str) -> bool {
    matches!(s, "success" | "failed" | "stopped")
}
```

**事件类型**（3 种 SSE 事件名）：
- `snapshot` —— 包含 `{ slice: RunLogSlice, status: string }`，连接成功立即发一次
- `log` —— `{ slice: RunLogSlice }`，含自上次 snapshot/log 以来新增的所有行；前端按 seq 全量替换去重
- `status` —— `{ status: 'running' | 'success' | 'failed' | 'stopped' }`，状态变化时发；终态时是最后一帧

**实现要点**：
- SSE 是单独的端点，**不**复用现有 `/api/realtime` WebSocket
- 用 axum 0.7 的 `axum::response::sse::Sse` + `async_stream`（项目 Cargo.toml 需确认有这俩；如缺则补 `async-stream = "1"`）
- 鉴权：和现有 SSE 一致，handler 在 `protected` router 后面
- 客户端断开：SSE 流随 request 自动 drop，无需显式 cancel

#### 3. 数据契约

- 后端写入 `ap_installations.status` 的合法值：`running | success | failed | stopped`
- `finished_at` 仅在终态写入（仍可为 null 表示 running）
- SSE 事件 schema：见上面 `snapshot/log/status` 定义，前端用强类型 `InstallationLogEvent` 表达

---

### 二、Frontend（React）

#### 1. `web/src/features/agent-provider/types.ts`

扩展 `Installation.status`：

```ts
status: 'running' | 'success' | 'failed' | 'stopped'
```

（去掉原先的注释 "Rust only writes 'running'"）

#### 2. `web/src/features/agent-provider/api.ts`

新增：

```ts
listInstallations: (agentId: string) =>
  api<Installation[]>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/installations`),
```

#### 3. `web/src/features/agent-provider/hooks/useAgents.ts`

新增 `useInstallations(agentId)`：
- `queryKey: agentKeys.installations(agentId)`
- `queryFn: () => agentProviderApi.listInstallations(agentId)`
- `refetchInterval` 动态：
  - 当 data 中任意 `status === 'running'` 时，每 2000ms 重拉
  - 全部进入终态后，停止轮询（react-query 的 `refetchInterval` 可以从回调返回 `false` 暂停）

派生 `useActiveInstallation(agentId)`：
- 返回 `{ installation: Installation | null }`，即 `installations.find(i => i.status === 'running')` 的最新值

`agentKeys` 增加 `installations: (id) => [...agentKeys.all, id, 'installations']`

#### 4. `web/src/features/agent-provider/AgentsPanel.tsx`

新增单例 state：

```ts
const [openInstall, setOpenInstall] = useState<{ agent: Agent; installation: Installation } | null>(null)
```

按钮三态（针对 builtin agent 且 `installed_version` 不存在时）：

| 状态条件 | 按钮文案 | 点击行为 |
|---|---|---|
| 无 `installed_version` 且无 active installation | "安装" | `installMut.mutate(a.id)`，`onSuccess(data)` 拿到后端返回的 installation 后 `setOpenInstall({ agent: a, installation: data })` |
| 无 `installed_version` 但 active installation 存在 | "安装中" | **不 mutate**，直接 `setOpenInstall({ agent: a, installation: activeInstallation })` |
| 有 `installed_version` | "升级" | `upgradeMut.mutate(a.id)`，`onSuccess` 同上打开弹窗（用 upgrade installation） |

`installMut` 与 `upgradeMut` 共用 `onSuccess` 钩子：

```ts
onSuccess: (data) => {
  // data = Installation
  qc.invalidateQueries({ queryKey: agentKeys.all })
  qc.invalidateQueries({ queryKey: agentKeys.installations(agent.id) })
  setOpenInstall({ agent, installation: data })
}
```

弹窗渲染（始终渲染，靠 `openInstall` 控制显示）：

```tsx
<InstallationDialog
  agent={openInstall?.agent}
  installation={openInstall?.installation}
  open={openInstall !== null}
  onClose={() => setOpenInstall(null)}
/>
```

#### 5. `web/src/features/agent-provider/InstallationDialog.tsx`（新文件）

Props：`{ agent: Agent; installation: Installation; open: boolean; onClose: () => void }`

**SSE 订阅**（dialog 打开期间生效）：
- 用原生 `new EventSource(url, { withCredentials: true })`，url = `/api/agent-provider/installations/${installation.id}/logs/events`
- `withCredentials: true` 与 `web/src/lib/api.ts` 的 `api()` 一致，保持 cookie 鉴权
- 监听三个事件：

| 事件名 | 处理 |
|---|---|
| `snapshot` | `setLines(buildLinesFromSlice(payload.slice))`，重置滚动到底；同时 `setStatus(payload.status)` |
| `log` | 用 `payload.slice.stdout_lines` 与 `stderr_lines` 按 seq 合并到本地 `lines`（去重：seq 已经在的不再加入） |
| `status` | `setStatus(payload.status)`；若新 status 终态，关闭 EventSource 让 dialog 进入只看历史状态 |

- `useEffect` 的 cleanup：`es.close()` 防组件卸载后泄漏
- `onerror`：EventSource 出错时尝试一次 `es.close()` 后不重连（避免后端 status worker 写库后 SSE 关流前客户端还在重试），仅显示"连接断开"提示

**渲染**：
- 用 `web/src/components/ui/dialog.tsx` 的 `Dialog` 组件
- `title` = `${agent.display_name} · ${t(statusLabel)}`
- body：scrollable `<div ref={logRef}>`，逐行渲染 `lines`：
  - stdout 用 `text-foreground`
  - stderr 用 `text-destructive`
  - 用 `web/src/lib/logs.ts` 的 `stripAnsi` 去掉 ANSI 控制符
- 自动滚到底：用 `web/src/lib/logs.ts` 的 `scrollElementToBottom` + `isScrolledToBottom`，参考 `ActionLogsDialog` 的 sticky-bottom 模式
- footer：
  - 左侧 status 徽标（running 显示 spinner，终态显示文字 + 颜色）
  - 右侧：`停止` 按钮（仅 `status === 'running'` 可见，调用 `actionRunsApi.stopActionRun(runId)`；成功后等待后端 SSE 推 `status: 'stopped'` 事件）+ `关闭` 按钮

**dialog 关闭语义**：
- 仅 `onClose()` 把 `openInstall` 置 null；安装仍在后台跑，下次点按钮还能再打开 dialog（此时 SSE 会从 snapshot 开始重连）

#### 6. `web/src/features/agent-provider/api.ts` 复用

- 停止：`actionRunsApi.stopActionRun`（已存在）
- 日志不再走 `getActionRunLogs`（统一从 SSE 流里拿，避免两套机制并存）

#### 7. i18n

`web/src/i18n/locales/zh-CN/agent-provider.json` 新增：

```json
{
  "agentProvider": {
    "agents": {
      "installing": "安装中"
    },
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
    }
  }
}
```

---

## 关键设计决策

- **幂等性靠后端守护**：用户在 button 上做了"已 running 不重复启动"的兜底，但后端 `trigger_install` 也做同样的检查，防前端被绕过（curl、MCP、外部脚本）
- **status worker 用 tokio::spawn 轮询**：保持 installations 模块不依赖 action_runs 内部事件总线；轮询 1s 在「罕见长任务」场景完全可接受（npm install -g 也就几秒到几分钟），代码简单
- **installation 列表用 2s 轮询**：是低频事件（一次安装最多一条记录），轮询开销忽略；SSE 留给日志流
- **日志走专用 SSE 端点**：不复用现有 `/api/realtime` WebSocket（用户明确要求 SSE）；新端点 `/api/agent-provider/installations/:id/logs/events` 单向推送，日志和状态合并在同一条流里
- **SSE 事件合并快照+增量**：首次连接发 `snapshot`（含全部历史），后续发 `log`（增量），状态变化发 `status`；前端按 seq 去重，无需维护游标
- **SSE 终态后主动 mark_finished + 关闭流**：避免遗留 status='running' 的 installation 行；与 status worker 形成双保险（worker 兜底，stream 即时）
- **单例弹窗**：用户已确认接受
- **dialog 重开语义**：SSE 在 dialog 重新打开时自动重连（snapshot → log → status），无需前端记忆状态

---

## 关键 API 函数引用（spec 实现阶段须沿用）

后端已有，前端通过 `web/src/lib/api.ts` 的 `actionRunsApi`（或类似聚合对象）暴露：
- `stopActionRun(runId)` → `POST /api/action-runs/:id/stop`

实现阶段以 `web/src/lib/api.ts` 实际导出名为准。日志**不**复用 `getActionRunLogs`，统一从 SSE 端点拿。

新增后端端点：
- `GET /api/agent-provider/agents/:id/installations` → `Vec<Installation>`
- `GET /api/agent-provider/installations/:id/logs/events` → SSE 流（`text/event-stream`，事件名 `snapshot`/`log`/`status`）

---

## 触及的文件清单

**Rust（2 文件）**：
- `src/agent_provider/installations.rs`
- `src/agent_provider/api.rs`

**Web（5 文件 + 1 i18n）**：
- `web/src/features/agent-provider/api.ts`
- `web/src/features/agent-provider/types.ts`
- `web/src/features/agent-provider/hooks/useAgents.ts`
- `web/src/features/agent-provider/AgentsPanel.tsx`
- `web/src/features/agent-provider/InstallationDialog.tsx`（新）
- `web/src/i18n/locales/zh-CN/agent-provider.json`

---

## 测试计划

### 后端
1. 单元测试 `trigger_install_idempotent_when_already_running`：连续两次 `trigger_install` 同一个 agent_id+kind，只产生 1 个 action run
2. 单元测试 `mark_finished_writes_status_and_finished_at`：模拟 worker 调 `mark_finished`，验证 `ap_installations.status` 写入
3. SSE 端点手测：`curl -N -b cookies.txt http://127.0.0.1:37891/api/agent-provider/installations/<id>/logs/events`，观察事件流（snapshot → log → status → 流关闭）
4. 集成测试（手测）：手动触发 install，等终态后 `sqlite3 ... 'select status, finished_at from ap_installations order by started_at desc limit 1'`

### 前端
1. UI 手测：
   - 首次点击安装 → 弹窗立即出现，看到日志流入
   - 弹窗打开时再点同一按钮 → 不重新 mutate，dialog 状态保持
   - 刷新页面 → 按钮显示「安装中」，再次点击 → 重新打开弹窗，看到完整日志
   - 弹窗内点「停止」→ 状态变 stopped，按钮恢复「安装」（无 installed_version 时）
2. 安装完成 → dialog 自动更新 status badge；下次刷新后按钮恢复原状

---

## 不在范围内

- 删除安装历史记录
- 并发安装不同 agent 的并行弹窗
- 安装失败时的自动重试
- 把 `ap_installations` 状态变化也通过 SSE 推送给其它面板（只在本 dialog 内通过 SSE 流恢复；外部 UI 靠 2s 轮询）
- 升级现有 `/api/realtime` WebSocket 体系 —— 本次保持不动，只新增专用 SSE 端点
