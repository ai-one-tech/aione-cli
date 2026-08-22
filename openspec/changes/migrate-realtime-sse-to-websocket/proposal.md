# Change: 将实时推送从多路 SSE 迁移到单条 WebSocket

## Why

当前 `App.tsx` 在挂载时建立 5 条独立的 `EventSource`（`/api/action-runs/stream`、`/api/runs/stream`、`/api/pm2/processes/stream`、`/api/term-grid/actions/stream`、`/api/probe/events/stream`）。在浏览器同 origin 6 连接上限下：

- 每个长连接占用一个独立槽位；
- 任意短 fetch 与 5 条 stream 同时进行时会被浏览器排队，导致 Network 面板出现 Pending 请求、首屏数据延迟到达；
- 5 条独立的 `KeepAlive` 心跳 + 各自的 `text/event-stream` 协议头开销。

将 5 条 SSE 收敛到 1 条 WebSocket 后：

- 单连接即可承载所有 topic 的 snapshot + delta；
- 与 HTTP/1.1 6 连接上限解耦；
- WebSocket 自带双向通道和帧协议，中间代理兼容性更好。

## What Changes

- 新增 `GET /api/realtime` WebSocket 端点（`src/realtime.rs`），由服务端统一订阅 5 个 broadcast channel 并 fan-out。
- 删除旧 5 条 SSE 端点：`/api/action-runs/stream`、`/api/runs/stream`、`/api/pm2/processes/stream`、`/api/term-grid/actions/stream`、`/api/probe/events/stream`。
- 新增前端 `web/src/lib/useRealtime.ts`：单例 WebSocket 客户端 + 按 topic 分发的注册表；导出 `useRealtimeTopic(topic, handlers, enabled?)` 与 `useRealtimeConnectionState()`。
- 删除前端 `web/src/lib/useTypedEventSource.ts`，`App.tsx` 中 5 处订阅改造为 `useRealtimeTopic` 调用。
- 不再做 fallback / 双协议并存——历史版本不兼容，按用户决策直接切。

## Impact

- Affected specs: `realtime-push`（主要），`action-runs`、`pm2`、`term-grid`、`probe`、`runs-history` API 列表中移除对应 `stream` 条目。
- Affected code:
  - 后端：`src/api.rs`（删除 5 个 handler + 路由）、`src/realtime.rs`（新增）、`src/action.rs`（heartbeat 标记 `#[allow(dead_code)]` 保留以备 `running_tick` 重启用）。
  - 前端：`web/src/lib/useRealtime.ts`（新增）、`web/src/lib/useTypedEventSource.ts`（删除）、`web/src/App.tsx`、`web/src/components/SseStatusIndicator.tsx`。
- 不影响业务逻辑：snapshot / delta 的 callback 形状保持不变，React Query cache 写入策略不变。
