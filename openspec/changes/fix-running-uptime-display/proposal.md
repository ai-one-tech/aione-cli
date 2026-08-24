# 提案：修复 ActionCard「已运行 X 秒」不刷新问题

## Why

ActionCard 顶部"已运行 X 秒"标签当前只在以下两种情况下更新：

1. WS `snapshot` 帧（建立/重连时拉一次）；
2. 后端 `running_tick` heartbeat 帧。

而 `src/action.rs::running_heartbeat` 只被定义，从未被 `src/realtime.rs` 调用，WS 协议里**根本没有定时推送 heartbeat 帧**。同时 `push_event` 在转发 `log` / `status` / `created` / `op_*` 事件时，`uptime_secs` 字段永远是 `None`。结果是：

- 卡片首帧渲染时拿到一次 snapshot 里的 `uptime_secs`（例如"已运行 13 秒"），之后**只要 WebSocket 不重连，数字就再也不变**；
- 切换 tab 后再切回来，依赖 React Query 缓存命中，缓存里的 `run.uptime_secs` 也是过时的旧值，没有机制去刷新它；
- 任何没有持续输出 stdout/stderr 的"静默 run"（cron 类、空闲的后台进程），用户看到的时间永远停在启动后第一帧的秒数。

期望行为：用户看到的"已运行 X"应当实时反映真实运行时长，无论运行是否在产生日志、用户是否在切换 tab。

## What Changes

- 在 `src/action.rs` 的 `push_event` / `push_op_event` / `push_created_event` 中：当 run 当前状态为 `Running` 时，把"发送瞬间的 `uptime_secs`"写进 `ActionRunEvent`（不论 kind 是 `log` / `status` / `created` / `op_*` 哪种）。这样服务端 WS 推任何事件都会让前端拿到当下最新秒数。
- `web/src/App.tsx` 的 `action_runs` delta handler：在 `log` / `status` / `created` / `running_tick` 分支里，如果事件携带 `uptime_secs`，把它同步写回 cache 中对应 run 的 `uptime_secs` 字段。当前只有 `running_tick` 分支做了这一步，其它分支需要补齐。
- `web/src/features/actions/ActionCard.tsx`：在已经渲染的 `runningForLabel` 之外，加一个本地 `setInterval(1000ms)` 兜底——从 `run.uptime_secs` 首帧起本地累加，避免"长时间无 log 推送导致显示卡住"的边角情况。组件 unmount 或 run 状态变为非 `running` 时清理 timer，切换 tab 后只要 ActionCard 重新挂载且 cache 仍命中，就会接着累加；即使 cache 的 `uptime_secs` 没更新，本地计时器也仍然按首帧 + 流逝秒数显示。

不涉及：

- 不引入新的 WS 协议消息类型（heartbeat 帧可以继续保留但不再依赖）；
- 不动其它模块（pm2 / term-grid / probe-events），它们各自有自己的 `uptime` 字段语义，本次只修 `action_runs` 的 ActionCard；
- 不改 `push_event` 的截断 / ring-buffer / 双 send 行为，只新增一个字段的填充。

## Capabilities

### New Capabilities
- 无新增 capability；本次变更修改的是既有 `action-runs` 行为。

### Modified Capabilities
- `action-runs`：在"WS 推送的每条事件携带当前 `uptime_secs`"和"前端 cache 同步"层面变更需求。

## Impact

- 后端 `src/action.rs`：`push_event` / `push_op_event` / `push_created_event` 三处需要计算 `uptime_secs` 并填进 `ActionRunEvent`；`ActionRunEvent::uptime_secs` 字段注释需要更新（不再局限于 `kind='created'`）；
- 前端 `web/src/types.ts`：`ActionRunEvent::uptime_secs` 字段注释更新；
- 前端 `web/src/App.tsx`：delta handler `log` / `status` / `created` 分支补齐 `uptime_secs` 同步；
- 前端 `web/src/features/actions/ActionCard.tsx`：新增本地 setInterval 累加显示；
- 兼容性：纯增量，不破坏现有 WS 帧结构与前端缓存 schema；旧前端忽略多出来的 `uptime_secs` 字段无副作用。
