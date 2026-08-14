# 提案：把前端 4 个轮询改为 SSE 推送

## Why

当前前端通过 `web/src/App.tsx` 中的 4 处 `refetchInterval`（2000ms / 3000ms）轮询后端：

- `action-runs`（action 状态机） — 2s
- `pm2-processes`（PM2 进程列表） — 3s
- `term-grid-actions`（TermGrid 文件关联的 actions） — 3s
- `runs`（action 历史记录） — 2s

造成两类问题：

1. **实时性体验不够好** — 状态变更后最多等 2-3 秒才反映到 UI，动作启动、PM2 进程重启等场景下感知明显。
2. **冗余请求浪费带宽** — 即使无任何变化也每 N 秒发一次请求。

调研后确认仓库后端已存在良好的 SSE 基础设施（`probe_events_stream`、`pm2_log_stream` 等使用 `axum::response::sse` + tokio `broadcast` channel + cookie 鉴权 + `withCredentials`），而 `ActionRunManager`、`ProbeEventManager`、`SessionManager` 都已经持有 `broadcast::Sender` 与 `subscribe()` 方法。因此本次改造**复用现有模式**，不引入新框架。

注意：调研中发现用户的初始认知与实际有偏差 —— "coding tools 用 websocket" 实际是 **MCP（HTTP+JSON-RPC）** 与 **SSE**（不是 WebSocket）。全仓 grep `websocket` 零结果。这影响最初"复用现有 ws 实现"的设想，但 SSE 反而让改造更顺畅。

## What Changes

通过 5 个 Phase、8 个独立 PR 完成改造。每个 PR 自洽、可独立 review 与回滚。

### Phase 1 — ActionRun SSE（2 子 commit）

- **1a** 在 `ActionRunManager` 中新增 `all_sender: broadcast::Sender<ActionRunEvent>` 字段；新增 `subscribe_all()` 方法。每个 `ManagedActionRun.sender.send(event)` 之后也调用 `self.all_sender.send(event)`（在 spawn 的 task 内）。**不动 SSE handler、不动前端**。
- **1b** 新增 SSE handler `GET /api/action-runs/stream`，订阅 `ActionRunManager.subscribe_all()`，snapshot 帧 = 当前所有 runs metadata（`runs.values().map(|r| r.meta.clone()).collect()`），delta 帧 = 全局 channel 接收。前端 `web/src/App.tsx` 引入 `useTypedEventSource` 订阅该端点，删除 `runsQuery.refetchInterval`。**不动其它 3 个模块**。

### Phase 2 — Pm2 SSE（2 子 commit）

- **2a** 引入 `Pm2Manager` 结构（与 `ActionRunManager` 对齐），把 `crate::pm2::start_process` 等 module-level functions 迁移到 `Pm2Manager` 方法。`AppState` 持有 `Pm2Manager`，handler 改为 `state.inner.pm2.start_process(req)`。**无 broadcast、无 SSE、无前端改动**。
- **2b** `Pm2Manager` 内部新增 `broadcast::Sender<Pm2Event>`，在每个 mutate 方法（start/stop/restart/reload/create/delete）后 send 一条完整 payload 事件。新增 SSE handler `GET /api/pm2/processes/stream`，snapshot = `pm2::list_processes()` 结果，delta = 全局 channel 接收。前端订阅 + 删 refetchInterval。新增**外部变化兜底**：在 `Pm2Manager` 内部启 tokio interval（间隔从 `AppSettings.pm2_poll_interval_secs` 读取，默认 30s），每次调 `pm2 jlist` 与 in-memory 缓存 diff，有变化就 broadcast 一条 delta。覆盖 PM2 进程被外部 kill / OOM / 系统重启 / pm2 自己 reload 等场景。

### Phase 3 — TermGrid SSE（2 子 commit）

- **3a** 引入 `TermGridManager` 结构，迁移 module-level functions 到方法。**无 broadcast、无 SSE、无前端改动**。
- **3b** `TermGridManager` 内部新增 `broadcast::Sender<TermGridEvent>`，在 `link_create / link_edit / link_delete` 等 mutate 方法后 send。新增 SSE handler `GET /api/term-grid/actions/stream`，snapshot = `actions_for_links(state.config.term_grid_links)` 结果，delta = channel 接收。前端订阅 + 删 refetchInterval。新增**外部变化兜底**：在 `TermGridManager` 内部启 tokio interval（间隔从 `AppSettings.term_grid_poll_interval_secs` 读取，默认 10s），对每个 link path 重新 `actions_for_link`，与 in-memory diff，有变化就 broadcast。覆盖 `.tg` 文件在外部编辑器被修改的场景。

### Phase 4 — Runs SSE（1 commit）

- 新增 SSE handler `GET /api/runs/stream`，snapshot = `Database::list_runs(limit=200)` 结果，delta 通过新增 `runs_sender: broadcast::Sender<RunsEvent>` 在 `record_run` 等写入点 send。前端订阅 + 删 `runsQuery.refetchInterval`（仅当 historyAction 打开时的那条 refetchInterval）。

### Phase 5 — 收尾（1 commit）

- 写 ADR `docs/adr/0001-frontend-realtime-via-sse.md`，总结这次架构决策、8 个 Phase 拆分、各 Phase 验收清单、相关权衡。
- 新增 `AppSettings` 字段：`pm2_poll_interval_secs: u64`（默认 30）、`term_grid_poll_interval_secs: u64`（默认 10）。前端 settings UI 加两行 input 允许修改。
- 在 `web/src/App.tsx` 顶部导航栏新增一个全局 SSE 连接状态指示器（聚合 4 个 `useTypedEventSource` 的 `connectionState`），点击展开 popover 列出 4 个 SSE 各自状态。

## Impact

### 受影响的规范

新增常驻规范 `openspec/specs/realtime-push/spec.md`，覆盖以下能力：

- SSE 端点契约（URL、SSE event type、鉴权、payload schema）
- 服务端 push snapshot 语义
- Manager 内部 broadcast 封装约定
- 外部变化兜底机制（Pm2 / TermGrid）
- 前端 `useTypedEventSource` hook 形态
- 前端 SSE 连接状态指示器 UI
- Pm2 / TermGrid poll interval 设置化
- 失败处理三层防御

详细 EARS 需求与场景见 `openspec/changes/add-frontend-realtime-via-sse/specs/realtime-push/spec-delta.md`。

### 受影响的代码

| 模块 | 改动 |
|---|---|
| `src/action.rs` | ActionRunManager 加 `all_sender` / `subscribe_all()` |
| `src/pm2.rs` | 引入 Pm2Manager，迁移 module-level functions，加 broadcast + 30s jlist poll |
| `src/term_grid.rs` | 引入 TermGridManager，迁移 module-level functions，加 broadcast + 10s file poll |
| `src/api.rs` | 新增 4 个 SSE handler：`/api/action-runs/stream`、`/api/pm2/processes/stream`、`/api/term-grid/actions/stream`、`/api/runs/stream`；新增 runs broadcast sender |
| `src/db.rs` | `record_run` 等写入点 send broadcast event |
| `src/config.rs` | AppSettings 加 `pm2_poll_interval_secs` / `term_grid_poll_interval_secs` |
| `src/main.rs` | AppState 持有新增的 Managers |
| `web/src/App.tsx` | 引入 `useTypedEventSource` 订阅 4 个端点；删 4 处 `refetchInterval`；新增 SSE 状态指示器 |
| `web/src/lib/` | 新增 `useTypedEventSource.ts` hook |
| `web/src/components/` | 新增 SSE 状态指示器组件（含 popover） |
| `web/src/features/settings/` | 新增 2 个 setting 输入项 |

### 受影响的 API

**新增**：
- `GET /api/action-runs/stream` — SSE，鉴权 cookie
- `GET /api/pm2/processes/stream` — SSE，鉴权 cookie
- `GET /api/term-grid/actions/stream` — SSE，鉴权 cookie
- `GET /api/runs/stream` — SSE，鉴权 cookie

**不变**：所有现有 GET / POST / DELETE endpoint 保留（首次加载仍走 GET；mutate endpoint 不变）。`/api/action-runs/:id/events`、`/api/pm2/processes/:id/logs/events`、`/api/probe/events/stream` 等现有 SSE 端点**完全不动**。

### 受影响的用户

- **前端用户**：实时性体验提升（动作启动、PM2 状态变化即时反映），无配置成本。导航栏 SSE 状态指示器让用户在断线时能看到。
- **仓库维护者**：4 个模块引入 Manager 抽象（与 ActionRun 对齐），未来可承载缓存、限流、订阅过滤等扩展。
- **运维**：可选地调整 Pm2 / TermGrid poll interval（如调试 PM2 时调短、TermGrid 配置文件大时调长）。