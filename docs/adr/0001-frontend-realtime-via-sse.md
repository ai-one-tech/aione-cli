# ADR 0001: Frontend Realtime via SSE

- **Status**: accepted
- **Date**: 2026-08-14
- **Deciders**: Aione CLI maintainers
- **Source change**: `openspec/changes/add-frontend-realtime-via-sse`

## Context

Aione CLI 控制中心的 4 个模块（action-runs / pm2-processes / term-grid-actions / runs）原本通过前端 React Query 的 `refetchInterval`（2s / 3s 轮询）维持"近实时" UI。问题：

- **实时性体验不够好** — 状态变更后最多等 2-3 秒才反映到 UI（动作启动、PM2 进程重启等场景下感知明显）。
- **冗余请求浪费带宽** — 即使无任何变化也每 N 秒发一次请求。
- **外部变化完全感知不到** — PM2 进程被外部 kill / OOM / 系统重启 / pm2 自己 reload、`.tg` 文件被外部编辑器修改时，前端只能在用户主动刷新时看到。

仓库后端已有良好的 SSE 基础设施（`probe_events_stream`、`pm2_log_stream` 等使用 `axum::response::sse` + tokio `broadcast` channel + cookie 鉴权 + `withCredentials`），而 `ActionRunManager`、`ProbeEventManager`、`SessionManager` 都已经持有 `broadcast::Sender` 与 `subscribe()` 方法。

## Decision

把前端 4 个轮询全部改为 SSE 推送，5 个 Phase 路线图：

1. **Phase 1 — ActionRun SSE**：扩展 `ActionRunManager` 加 `all_sender`；新增 `/api/action-runs/stream`；前端 `useTypedEventSource` 删除 `runsQuery.refetchInterval`。
2. **Phase 2 — Pm2 SSE**：引入 `Pm2Manager` 抽象（与 `ActionRunManager` 对齐）；`Pm2Manager` 内部 spawn 一个 30s jlist 兜底轮询以覆盖外部 kill；新增 `/api/pm2/processes/stream`；删除 `pm2Query.refetchInterval`。
3. **Phase 3 — TermGrid SSE**：引入 `TermGridManager` 抽象；`TermGridManager` 内部 spawn 一个 10s `.tg` 文件兜底轮询；新增 `/api/term-grid/actions/stream`；删除 `termGridActionsQuery.refetchInterval`。
4. **Phase 4 — Runs SSE**：新增 `RunsManager` + `runs_event.rs`；`ActionRunManager` 在 `finish_persist_run` 成功后发 `RunsEvent::Added(record)`；新增 `/api/runs/stream`；删除 `actionHistoryQuery.refetchInterval`。
5. **Phase 5 — 收尾**：本 ADR、`AppSettings.pm2_poll_interval_secs` (默认 30) 与 `term_grid_poll_interval_secs` (默认 10)、前端导航栏 SSE 全局连接状态指示器（聚合 4 个 SSE，anyDisconnected 时显示红点 + popover 列出各端点状态）。

每个 PR 自洽、可独立 review 与回滚。

## Alternatives Considered

### SSE vs WebSocket

- **WebSocket 优点**：全双工，可服务端主动推 + 客户端反向发送。
- **WebSocket 缺点**：axum `WebSocketUpgrade` 鉴权需要单独处理；连接管理更复杂（心跳、协议 upgrade）；与现有 cookie 鉴权 + `withCredentials` 的对齐成本高。
- **决策**：本场景为**单向推送**（服务端 → 客户端），SSE 足够了。WS 的全双工能力我们不需要，反而徒增复杂度。

按模块分 vs 总流（一个 SSE 服务所有模块）

- **总流优点**：单连接、节省 TCP 握手。
- **总流缺点**：后端需要按"模块"路由事件到同一 stream；前端需要按 `event` 字段分发；一个模块的"高扇出"会拖慢所有模块；权限边界模糊（一个 cookie 拿到所有数据，安全模型变弱）。
- **决策**：按模块分 4 个独立端点，与现有 `/api/probe/events/stream`、`/api/action-runs/:id/events`、`/api/pm2/processes/:id/logs/events` 的 per-resource 模式保持一致；前端用同一 `useTypedEventSource` 抽象抹平差异。

### Manager 抽象 vs 全局 sender

- **全局 sender 优点**：架构更简单，没有 Manager 概念。
- **全局 sender 缺点**：与外部状态源（pm2、`.tg` 文件）耦合；不能封装"外部变化兜底"逻辑（pm2 进程被外部 kill 需要周期 jlist diff）；未来加缓存/限流/订阅过滤无处下手。
- **决策**：Manager 抽象（`Pm2Manager` / `TermGridManager`），与 `ActionRunManager` / `ProbeEventManager` / `SessionManager` 对齐，统一 aione-cli 后端的"领域对象持有 broadcast + 状态 + 兜底逻辑"模式。

### 定时 poll vs fsnotify（TermGrid）

- **fsnotify 优点**：毫秒级响应，零冗余扫描。
- **fsnotify 缺点**：inotify 在 macOS 上 FSEvents 行为差异；需要处理 editor "save then rename" 模式（vim 等）；增加一个 native 依赖。
- **决策**：10s 定时 poll。对 term-grid 这种"配置偶尔改"的使用场景足够简单；用户主动保存后最迟 10s 看到。如果未来需要毫秒级，再加 fsnotify。

### 定时 poll vs PM2 daemon IPC（PM2）

- **PM2 IPC 优点**：零延迟。
- **PM2 IPC 缺点**：PM2 不暴露事件订阅 API（grep `pm2 events` 文档，仅有 godbus / axum 不友好的方案）；向后兼容 PM2 各版本成本高。
- **决策**：30s 定时 jlist diff。PM2 进程被外部 kill 后 30s 内同步是合理的"最坏情况"，对调试/运维体验影响可接受。

## Consequences

### Positive

- 实时性体验提升（动作启动、PM2 状态变化即时反映，外部变化最多 30s 同步）。
- 减少冗余请求（只在确实有变化时推）。
- Manager 抽象为未来扩展（缓存、限流、订阅过滤）留口子。
- 与现有 `/api/probe/events/stream` / `/api/action-runs/:id/events` / `/api/pm2/processes/:id/logs/events` 风格一致。

### Negative

- 长连接：需要 KeepAlive（已用 15s 注释帧）+ 重连（浏览器 EventSource 内建）。
- 后端资源：每个 SSE 连接持有一个 broadcast Receiver，100 个客户端 = 100 个 receiver。pm2 / term-grid broadcast channel 容量 1024，超过则 Lagged 警告。
- 前端复杂度：增加一个 `useTypedEventSource` hook；前端 4 处 `useQuery` 改造。
- 调试困难：连接错误不像 fetch 那样容易看，需要观察 network panel 的 EventSource。

### Mitigations

- 三层防御（spec Requirement: 失败处理三层防御）：
  1. 后端 `manager.sender.send` Lagged/NoReceivers → `tracing::warn!`，**不阻塞**主业务。
  2. SSE handler `async_stream!` 出错 → 关闭 stream → 浏览器 EventSource 自动重连 → 重连时服务端重新 push snapshot。
  3. 前端 SSE 连接错误 → `connectionState='closed'` → 导航栏指示器红点 + popover；GET 首屏数据仍能渲染。
- 全局 SSE 状态指示器：用户能在断线时看到（导航栏右侧绿/红点 + popover 详情）。
- 兜底轮询间隔设置化：用户可调大以减少 CPU/带宽，调小以更快同步。

## Validation

每 Phase 自带端到端 QA 清单（运行服务后人工验证）：

- **Phase 1**：点 start 后 < 1s 看到 running；停止 action 后 < 1s 看到 exited；刷新页面后立即看到当前状态。
- **Phase 2**：点 PM2 restart 后 < 1s 看到状态变化；外部 `kill -9` 一个 pm2 进程，30s 内前端 cache 更新。
- **Phase 3**：link create 后 < 1s 看到；外部编辑器改 `.tg` 文件，10s 内前端 cache 更新。
- **Phase 4**：打开 history dialog 后新 run 记录 < 1s 出现。
- **Phase 5**：4 个 SSE 全 open 时绿点；强制 kill 一个 SSE 连接（断网）后看到红点 + popover；恢复网络后自动回绿。

## References

- `openspec/specs/realtime-push/spec.md`（常驻规范）
- `openspec/changes/add-frontend-realtime-via-sse/{proposal.md,spec-delta.md,tasks.json,DEVELOPMENT_PROGRESS.md}`
- 现有 SSE 端点：`src/api.rs` 中的 `probe_events_stream`、`action_run_events`、`pm2_log_events`、`session_events`
