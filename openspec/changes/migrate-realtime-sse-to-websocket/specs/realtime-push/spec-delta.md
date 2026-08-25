# 规范差异：realtime-push（迁移到 WebSocket）

本文件是对 `openspec/specs/realtime-push/spec.md` 的二次变更：在 `add-frontend-realtime-via-sse` 已经建立的多路 SSE 基础上，把推送通道收敛为单一 WebSocket 端点。原有"5 条 SSE + 1 个 EventSource 手写订阅"的实现全部下线，历史版本不保留 fallback。

---

## MODIFIED Requirements

### Requirement: 实时推送通道

（原 `add-frontend-realtime-via-sse` 中"SSE 端点契约"被本条替代。）

WHERE 后端向前端推送实时数据，
系统 SHALL 暴露**单一** WebSocket 端点 `GET /api/realtime`：
- 协议：RFC 6455 WebSocket；
- 鉴权：复用现有 `require_auth` 中间件，cookie 在 HTTP upgrade 请求头中发送；
- 服务端订阅所有 5 个 broadcast channel（`action_runs` / `runs` / `pm2_processes` / `term_grid_actions` / `probe_events`），按 topic fan-out；
- 每条 WS 连接建立后，服务端**先**为每个 topic 推送一帧 `{type:"snapshot", topic, data}`，**再**进入 delta 循环；
- 服务端每 15 秒发送 `{type:"ping"}` 帧作为心跳（防止中间代理超时断连）。

**移除**以下 5 条 SSE 端点（不再注册，调用方应改为通过 `/api/realtime` 订阅对应 topic）：
- `/api/action-runs/stream`
- `/api/runs/stream`
- `/api/pm2/processes/stream`
- `/api/term-grid/actions/stream`
- `/api/probe/events/stream`

#### Scenario: 单一端点
GIVEN 前端 React 应用需要订阅任意实时 topic
WHEN 应用通过 `useRealtimeTopic(topic, handlers)` 订阅
THEN 浏览器仅建立 1 条 WebSocket 连接（URL `ws(s)://<origin>/api/realtime`）
AND 服务端在同一条连接上按 topic 分发 snapshot / delta 帧

#### Scenario: 鉴权与未授权
GIVEN 客户端调用 `GET /api/realtime`
WHEN 未携带有效 `aione_auth` cookie
THEN 服务端在 HTTP upgrade 阶段返回 401
AND 不建立 WebSocket 连接
WHEN cookie 有效
THEN 服务端 upgrade 成功并进入 fan-out 循环

#### Scenario: 消息帧格式
GIVEN WebSocket 连接已建立
WHEN 客户端收到文本帧
THEN 帧内容是形如 `{"type":"snapshot"|"delta"|"ping","topic":<topic>,"data":<payload>}` 的 JSON
AND `type="ping"` 不携带 topic / data 字段，前端必须忽略
AND snapshot 与 delta 的载荷结构与原 SSE `snapshot` / `delta` 事件保持一致（前端 React Query cache 写入逻辑无需修改）

---

### Requirement: subscribe 与 snapshot 的顺序

WHERE 服务端 `/api/realtime` handler 处理新连接，
系统 SHALL 在调用各 Manager 的 `subscribe()` 拿到 receiver **之后**才推送首帧 snapshot；颠倒此顺序会导致 subscribe 之前发生的事件丢失，且不可恢复，必须避免。

#### Scenario: 顺序保证
GIVEN 服务端 handler 收到 WebSocket upgrade
WHEN handler 执行流程
THEN 5 个 Manager 的 `subscribe()` 全部完成
THEN 5 个 snapshot 帧依次写回客户端
THEN handler 才进入 `tokio::select!` 主循环等待 broadcast channel 增量

---

## REMOVED Requirements

### Requirement: SSE 端点契约（原 add-frontend-realtime-via-sse）

`/api/action-runs/stream`、`/api/pm2/processes/stream`、`/api/term-grid/actions/stream`、`/api/runs/stream`、`/api/probe/events/stream` 5 条 SSE 端点不再注册。所有调用方改为通过 `/api/realtime` 的 WebSocket 订阅对应 topic。

### Requirement: 前端 useTypedEventSource hook（原 add-frontend-realtime-via-sse）

`web/src/lib/useTypedEventSource.ts` 文件不再存在。所有 `useTypedEventSource<T>(url, handlers)` 调用改造为 `useRealtimeTopic<T>(topic, handlers, enabled?)`。

---

## ADDED Requirements

### Requirement: 前端 Realtime 客户端

WHERE 前端 React 应用订阅任意实时 topic，
系统 SHALL 通过 `web/src/lib/useRealtime.ts` 暴露：
- 模块级单例 `realtime: RealtimeClient`，负责单条 WebSocket 的生命周期管理；
- `useRealtimeTopic<T>(topic, handlers, enabled?)` hook：在 enabled 为 true 时挂载一次订阅、unmount 时清理；handlers 通过 ref 转发避免因 identity 变化导致反复重新订阅；
- `useRealtimeConnectionState()` hook：通过 `useSyncExternalStore` 暴露 `'connecting' | 'open' | 'closed'`。

#### Scenario: 单例 socket
GIVEN App.tsx 在挂载期间对 5 个 topic 各调用一次 `useRealtimeTopic`
WHEN 任意一个 topic 触发首个 `subscribe()`
THEN 单例创建一条 WebSocket 连接
AND 后续 4 个 topic 的 `subscribe()` 复用同一条 socket，不再建立新连接

#### Scenario: 自动重连
GIVEN WebSocket 连接因网络中断关闭
WHEN 浏览器进入断连状态
THEN 单例以指数退避（500ms × 2^n，上限 15s）自动重连
AND 重连成功后服务端重新推送 5 个 topic 的 snapshot 帧
AND 前端 React Query cache 重新对齐，无需手动刷新

#### Scenario: hook 清理
GIVEN 组件 unmount 或 enabled 翻转为 false
WHEN `useRealtimeTopic` 的 useEffect cleanup 执行
THEN 对应 topic 的 handler 从注册表中移除
AND 该 topic 不再收到任何帧
AND 当所有 topic 的最后一个订阅者都消失时，单例仍保持 socket 开放直到显式 `realtime.stop()`（首版不主动关闭，简化重连逻辑）

#### Scenario: 连接状态聚合
GIVEN 5 个 topic 共享同一条 WebSocket
WHEN 应用需要展示连接状态
THEN 5 个 topic 的 connectionState 实际上是同一个值
AND `useRealtimeConnectionState()` 返回统一的 `connecting` / `open` / `closed`

---

### Requirement: 消息分发按 topic 路由

WHERE 单条 WebSocket 同时承载多 topic 流量，
系统 SHALL：
- 服务端在发送 snapshot / delta 时把 `topic` 字段写入帧（已包含在 `MODIFIED Requirement: 实时推送通道`）；
- 前端 `RealtimeClient` 按 `frame.topic` 字段把帧派发给对应 topic 的 handler 集合；
- 同一 topic 多个订阅者各自独立调用 `snapshot` / `delta` 回调（互不影响）。

#### Scenario: topic 路由
GIVEN `useRealtimeTopic<ActionRun[]>('action_runs', handlers1)` 与 `useRealtimeTopic<ActionRun[]>('action_runs', handlers2)` 同时订阅
WHEN 服务端推送 `{"type":"delta","topic":"action_runs","data":{...}}`
THEN handlers1.delta 与 handlers2.delta 都被调用一次
AND 其他 topic 的 handler 不被触发

#### Scenario: 未知 topic 忽略
GIVEN 服务端帧的 `topic` 字段不在前端白名单（`term_grid_actions` / `action_runs` / `runs` / `pm2_processes` / `probe_events`）内
WHEN 前端收到帧
THEN 单例记录 `console.warn` 后丢弃
AND 不触发任何 handler

---

## 影响范围

- 删除 `src/api.rs` 中 5 个 SSE handler（`term_grid_actions_stream` / `action_runs_stream` / `runs_stream` / `pm2_processes_stream` / `probe_events_stream`）以及对应 `.route(...)` 注册。
- 删除 `src/api.rs::ProbeEventsStreamQuery`（仅 SSE 使用）。
- 新增 `src/realtime.rs`（约 180 行），包含 `topic` 常量模块、`realtime_handler`、`realtime_connection`、`send_frame`、`forward_delta`。
- `src/action.rs` 的 `ActionRunHeartbeat` 与 `ActionRunManager::running_heartbeat` 标记 `#[allow(dead_code)]`，为后续可选的 `running_tick` WS 帧保留。
- 前端 `web/src/lib/useTypedEventSource.ts` 删除。
- 前端 `web/src/lib/useRealtime.ts` 新增（约 220 行）。
- 前端 `web/src/App.tsx`：5 处订阅改造为 `useRealtimeTopic`；4 个 `*ConnectionState` 合并为一个 `realtimeConnectionState`（共享同一条 socket）；手写 `EventSource` 块（probe events）替换为 `useRealtimeTopic('probe_events', ...)`。
- 前端 `web/src/components/SseStatusIndicator.tsx`：`SseConnectionState` 类型改为 `RealtimeConnectionState`，从 `../lib/useRealtime` 引入。
- API 文档（README / docs）后续单独 PR 同步：删除 5 条 SSE 路由描述，新增 `GET /api/realtime`。

---

## 增量变更：诊断 popover

> 在本次 change 主体（单一 WebSocket 端点）落地后追加：前端状态指示器
> 收敛为单条入口 + 暴露连接质量信息（uptime / 重连次数 / 已订阅 topic）。

### Requirement: 前端单条 Realtime 诊断指示器

WHERE 前端 UI 在导航栏展示实时通道状态，
系统 SHALL 由 `web/src/components/SseStatusIndicator.tsx` 提供单条入口（不再列出 5 条 SSE）：
- 顶部圆点颜色：`open` 为绿色，其它为红色；
- 点击圆点弹出 popover，包含：
  - 当前 `state` 与 endpoint URL（`ws(s)://.../api/realtime`，mono 字体）；
  - 复制 URL 按钮 + 手动重连按钮（`RealtimeClient::forceReconnect`）；
  - "订阅主题" 列表：5 个固定 topic（`action_runs` / `runs` / `pm2_processes` / `term_grid_actions` / `probe_events`），已订阅的显示绿色小点 + 应用语义标签，未订阅显示灰色；
  - "建立于" / "已运行" / "重连次数" 三行元数据。
- 文本走 i18n（zh-CN / en-US），新增 key 见 `web/src/i18n.tsx`。

#### Scenario: 单条入口
GIVEN WebSocket 已建立，5 个 topic 全部在订阅
WHEN 用户点击导航栏圆点
THEN 弹出 popover 仅显示一条 URL 与一条状态徽章
AND 不再出现重复 5 行的 URL 与 OPEN 徽章

#### Scenario: 订阅主题指示
GIVEN 用户在历史记录面板打开了 ActionCard（订阅 `action_runs` 与 `runs`），未打开 PM2 / TermGrid / Probe
WHEN 用户点击圆点查看 popover
THEN popover 中只有 `action_runs` / `runs` 显示绿色小点
AND `pm2_processes` / `term_grid_actions` / `probe_events` 显示灰色

#### Scenario: 复制 URL
GIVEN popover 已打开
WHEN 用户点击"复制链接"按钮
THEN URL 被写入 `navigator.clipboard`
AND 按钮文字短暂变为"已复制"（1.5s 后还原）

#### Scenario: 手动重连
GIVEN popover 已打开
WHEN 用户点击"手动重连"按钮
THEN `RealtimeClient::forceReconnect()` 被调用：当前 socket 立即关闭，并立即重新打开（跳过指数退避）
AND 重连成功后 popover 中的 `lastConnectedAt` 刷新、`reconnectAttempts` 增加

#### Scenario: 点击外部关闭
GIVEN popover 已打开
WHEN 用户点击 popover 外的区域
THEN popover 自动关闭

### Requirement: RealtimeClient 暴露诊断字段

WHERE `web/src/lib/useRealtime.ts` 中的单例 `RealtimeClient` 维护 socket 状态，
系统 SHALL 暴露 `RealtimeDiagnostics`，字段：
- `state: 'connecting' | 'open' | 'closed'`（已存在）；
- `url: string`：当前 WebSocket 端点（`ws(s)://.../api/realtime`）；
- `topics: readonly RealtimeTopic[]`：当前已订阅 topic 的有序列表；
- `lastConnectedAt: number | null`：最近一次 `onopen` 的时间戳（`null` = 从未建立）；
- `lastClosedAt: number | null`：最近一次 `onclose` 的时间戳；
- `reconnectAttempts: number`：自页面加载以来累计重连次数；
- `reconnectScheduled: boolean`：是否已调度下一次重连（用于 popover 显示"等待中"状态）。

并暴露：
- `getDiagnostics(): RealtimeDiagnostics`
- `subscribeToDiagnostics(listener): () => void`
- `useRealtimeDiagnostics(): RealtimeDiagnostics`（基于 `useSyncExternalStore`）
- `useRealtimeControls(): { forceReconnect: () => void }`

#### Scenario: 字段更新
GIVEN WebSocket 生命周期变化
WHEN 状态从 `closed` → `connecting` → `open`
THEN `RealtimeClient` 同步更新 `state` / `lastConnectedAt` / `reconnectScheduled` 字段
AND 所有 `subscribeToDiagnostics` 的 listener 被通知 → `useRealtimeDiagnostics` 的调用方重渲染

#### Scenario: 强制重连语义
GIVEN 当前 socket 是 `open`
WHEN `forceReconnect()` 被调用
THEN 旧 socket 被 `close()`，新 socket 立即 `openSocket()`
AND `reconnectAttempts` 字段在下次 `onclose` 触发时 +1（与自动重连计数规则一致）

#### Scenario: 状态稳定
GIVEN 当前 socket 是 `open`，且没有 lifecycle 事件
WHEN 1 秒后读取 `getDiagnostics()`
THEN 字段不变，listener 不被通知
