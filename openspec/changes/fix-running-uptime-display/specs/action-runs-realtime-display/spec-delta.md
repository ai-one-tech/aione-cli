# 规范差异：action-runs-realtime-display

本文件包含对 `openspec/specs/action-runs-realtime-display/spec.md` 的规范变更。
这是首次为该能力建立常驻规范，因此采用 `## ADDED Requirements` 描述目标行为，
并附带被替代的旧行为说明以便归档与回溯。

---

## ADDED 需求

### Requirement: 推送事件携带当前已运行时长

WHERE 服务端 `ActionRunManager` 通过 WebSocket `/api/realtime` topic `action_runs` 转发 run 生命周期事件（`created` / `status` / `log` / `op_stop_requested` / `op_logs_cleared`），
系统 SHALL 在 run 当前状态为 `Running` 时，把"事件发送瞬间的 `uptime_secs = (now - started_at).num_seconds().max(0)`"写进 `ActionRunEvent.uptime_secs` 字段一并推送。

非 `Running` 状态（含 `Stopping` / `Exited` / `Failed` / `Stopped` / `Abandoned`）的事件 SHALL NOT 携带 `uptime_secs`（保持 `None`，依赖 `skip_serializing_if` 省略该字段），避免给前端展示终态造成误导。

#### Scenario: log 事件携带 uptime
GIVEN 一个 action run 已启动并持续输出 stdout
WHEN 服务端通过 `push_event` 推送任意一条 `kind="log"` 的事件
THEN 该事件 JSON 中 `uptime_secs` 字段等于当前真实运行时长（秒，向下取整且非负）
AND 前端在 WebSocket delta handler 中读到该值后可立即把它写回 React Query cache 对应 run 的 `uptime_secs`

#### Scenario: status 事件携带 uptime
GIVEN 一个运行中的 action run 即将进入终态
WHEN 服务端通过 `push_event` 推送 `kind="status"` 事件（status=`exited`/`failed`/`stopped`）
THEN 若事件发送瞬间 run 仍处于 `Running`，事件携带 `uptime_secs`
AND 若事件本身就是 `running → terminal` 的最后一次状态切换（切换通常在同一函数体内先改 `meta.status` 后再调 `push_event`），按"发送瞬间的 status"判空规则不再携带 `uptime_secs`，因为前端只需要在 `running` 期间看到秒数

#### Scenario: created 事件携带 uptime
GIVEN 任意一个 `push_created_event` 调用（包括 attach / rehydrate / 用户点击启动等路径）
WHEN 该事件被广播
THEN 若 run 当前 status 是 `Running`，事件携带 `uptime_secs`
AND 这条规则与 `push_event` 完全一致，避免前后端对 `uptime_secs` 何时出现的判断出现分歧

#### Scenario: op_* 事件不要求 uptime
GIVEN 用户点击 stop / clear_logs 等按钮
WHEN 服务端通过 `push_op_event` 推送 `op_stop_requested` / `op_logs_cleared` 等命令回执
THEN 这些事件属于"操作回执"语义，不强制携带 `uptime_secs`
AND 即便携带，前端也不应误把它当作"最新已运行时长"展示，因为操作回执的语义重点不在 run 元数据

---

### Requirement: 前端 cache 同步已运行时长

WHERE 前端 `web/src/App.tsx` 订阅 `action_runs` topic 的 delta 帧，
系统 SHALL 在以下每个分支里，如果事件携带 `uptime_secs`，把它同步到 React Query cache 中对应 run 的 `uptime_secs` 字段：

- `kind="log"`：append log 时若事件携带 `uptime_secs`，一起写进 `run.uptime_secs`；
- `kind="status"`：覆盖 `run.status` 时若事件携带 `uptime_secs`，一起写进 `run.uptime_secs`；
- `kind="created"`：插入新 run 时若事件携带 `uptime_secs`，把它作为新 run 的初始 `uptime_secs`；
- `kind="running_tick"`：维持现有行为（heartbeat 帧始终带 `uptime_secs`）。

未携带 `uptime_secs` 的事件 MUST NOT 覆盖 cache 中已有的 `uptime_secs` 字段（保留更近一次心跳或 log 的"最新已知"值，避免终态帧意外把数字清零或回到旧值）。

#### Scenario: log 帧更新 uptime
GIVEN 客户端已收到一个 run 的早期 snapshot，`run.uptime_secs = 13`
WHEN 服务端推送一条 `kind="log"` 事件，`event.uptime_secs = 20`
THEN delta handler 调用 `setQueryData` 后 cache 中该 run 的 `uptime_secs` 变为 `20`
AND ActionCard 立即按"已运行 20 秒"重新渲染

#### Scenario: 终态 status 帧不覆盖 uptime
GIVEN 客户端 cache 中 `run.uptime_secs = 17`
WHEN 服务端推送 `kind="status"`, `event.status = "exited"`, `event.uptime_secs` 未携带（None / 缺省）
THEN cache 中 `run.uptime_secs` 仍是 `17`，不被设为 `undefined`
AND 由于 ActionCard 在 `status !== "running"` 时整段隐藏 runningForLabel，该值不会被显示

---

### Requirement: ActionCard 本地累加显示

WHERE 前端 `ActionCard` 渲染 `run.status === "running"` 的"已运行 X"标签，
系统 SHALL 在组件挂载后启动一个 1000ms 周期的本地 `setInterval`，基于"首帧观察到的 `run.uptime_secs` + 已流逝的本地秒数"持续刷新显示，使得：

- 即使后端 WS 长时间没有推送该 run 的 log / heartbeat（运行静默、用户切走 tab 等），UI 仍按真实秒数走表；
- 组件 unmount 或 `run.status` 切到非 `running`（stopping / exited / failed / stopped / abandoned）时 MUST 清理 timer，避免泄漏与"运行结束还在跳秒"；
- 切换 tab 后组件重新挂载：若 React Query cache 仍命中该 run，本地计时器从 cache 当前 `uptime_secs` 继续累加，不重启为 0。

#### Scenario: 静默 run 仍走表
GIVEN 用户启动了一个不会输出 stdout 的 action run（"已运行"在 0s 时显示 0 秒）
WHEN 用户在卡片上停留 30 秒，期间服务端没有推送任何 log / heartbeat 事件
THEN UI 上的"已运行"标签以约 1 秒 / 步的速度从 0 秒逐渐增加到 30 秒
AND 不依赖 `setInterval` 之外的服务端推送

#### Scenario: 切换 tab 后继续累加
GIVEN 用户在 actions tab 看到 "已运行 20 秒"
WHEN 用户切到 pm2 / probe / 其他 tab 后切回 actions
THEN React Query cache 仍命中该 run（`run.uptime_secs` 为 20）
AND ActionCard 重新挂载时本地计时器从 20 秒继续累加，约 1 秒 / 步
AND 显示不会跳回 0，也不会卡在 20 不动

#### Scenario: 终态停止计时
GIVEN 一个 run 处于 running，本地计时器在跑
WHEN run 状态变为 `exited` / `failed` / `stopped` / `abandoned` / `stopping`
THEN `useEffect` cleanup 阶段 MUST `clearInterval` 已注册的 timer
AND 卸载后组件重新挂载（即使 status 仍是终态）也不会再起一个新 timer
AND UI 上的"已运行"标签被隐藏（已有 `isRunning` 判断）

#### Scenario: 同时存在服务端推送与本地累加
GIVEN ActionCard 本地计时器已在跑，UI 显示 "已运行 18 秒"
WHEN 服务端突然推送一条 `kind="log"`, `event.uptime_secs = 25`（跨过了一段无日志间隔）
THEN 前端 delta handler 同步 cache 中的 `uptime_secs = 25`
AND ActionCard 检测到 `run.uptime_secs` 变化后，本地计时器的"起始基准"也跳到 25，避免"本地计数 18 + 服务端 25"两个真相打架
AND 实现可由 `useEffect` 监听 `run.uptime_secs` 来重置 timer 内部基准实现

---

## 备注

- 本次变更为首次为 `action-runs-realtime-display` 能力建立常驻规范；变更落地后归档时需把 `spec-delta.md` 内容合并进 `openspec/specs/action-runs-realtime-display/spec.md`。
- 后端 `running_heartbeat()` 的现有定义（`src/action.rs::running_heartbeat`）保持不变；它未被 WS 协议实际调用的事实，本次变更不动（不在 `realtime.rs` 中接入），因为新的 log 帧附带 `uptime_secs` 已经足以替代它，且 ActionCard 的本地 setInterval 是兜底。后续若发现仍需服务端主动心跳（例如前端切换页面导致 WS 暂时断开后要快速 resync），再单独开一个变更。
- 任何对 `ActionRunEvent` / `ActionRunMeta` 字段的进一步扩展（如 `cpu_usage` / `memory_bytes`）应独立提交新提案，不在本次变更范围。

---

## ADDED 需求（第二轮 bugfix）

### Requirement: 切回面板时重新拉取 running run

WHERE 前端 `web/src/App.tsx` 的 `activePanel` 在 `actions` / `term-grid:<linkId>` / `pm2` / `probe` 之间切换，
当面板字符串从非 `actions` / `term-grid:*` 切到 `actions` 或 `term-grid:<linkId>` 时（不包括首次挂载），
前端 SHALL 对当前 React Query cache（`runsQueryKeyValue`）中所有 `status === 'running'` 的 run 并行调用 `GET /api/action-runs/:id?include_logs=none` 拿到最新 snapshot，再用 `upsertRunByIdInCache` 把 snapshot 写回 all-scope cache 与派生 runsQuery 缓存。

理由：

- WebSocket 在切走期间虽然持续推送 log / status 帧更新 cache，但**静默 run**（不输出 stdout/stderr）在切走期间不会有任何 WS 帧，cache 中的 `run.uptime_secs` 一直是切走前的旧值；
- 切回 tab 时 ActionCard 重新挂载，`baseUptime = run.uptime_secs` 是旧值，本地 `setInterval` 从旧值起跳，UI 显示会比真实时间慢几秒甚至几分钟；
- 重新拉一次 `/api/action-runs/:id`（GET 不重启 run）拿到最新 snapshot 后写回 cache，`baseUptime` 立刻变成真实值，UI 与本地累加的"基准"对齐。

实现约束：

- effect **不**依赖 `runs` state 本身，避免每条 WS log 帧都触发 refetch；
- 用 `queryClient.getQueryData(runsQueryKeyValue)` 在 effect 内部读取切换那一刻的缓存，避免引入 closure 漂移；
- effect 内对每个 runId 并行发起 `GET /api/action-runs/:id`（用 `Promise.allSettled`），任一失败不影响其它 run 的更新；
- cleanup 时通过 `cancelled` flag 丢弃过期的 in-flight 响应，避免"切到 pm2 后切回 actions 时旧请求回来覆盖 cache"。

#### Scenario: 切走后再切回 actions
GIVEN 用户在 actions tab 看到一个 running run，cache 中 `run.uptime_secs = 13`
WHEN 用户切到 pm2 / probe tab 待 30 秒，期间子进程没有任何 stdout
AND 用户切回 actions tab
THEN App.tsx 的 useEffect 触发，对该 running run 调一次 `GET /api/action-runs/:id?include_logs=none`
AND 服务端返回的 snapshot.meta.uptime_secs 应约为 43 秒（13 + 30 真实运行时长）
AND 该 snapshot 通过 `upsertRunByIdInCache` 写回 cache
AND ActionCard 重新挂载后 `baseUptime = 43`，本地 setInterval 从 43 起跳，UI 显示 "已运行 43 秒"（持续累加）

#### Scenario: 首次进入 actions tab 不触发刷新
GIVEN 用户首次打开页面，`activePanel` 初值为 `'actions'`，`prevPanelForRefreshRef.current === null`
WHEN App 完成首次渲染
THEN useEffect 内部 `if (prev === null) return` 拦截，不发起任何 `/api/action-runs/:id` 请求
AND 数据仍由 `runsQuery` 的首次 fetch 路径填充

#### Scenario: 切到 pm2 / probe tab 不触发刷新
GIVEN 用户在 actions tab 切到 pm2 tab
WHEN App 的 `activePanel` 变为 `'pm2'`
THEN useEffect 内部 `if (!needsRefresh) return` 拦截（needsRefresh 仅在目标是 actions / term-grid:* 时为 true）
AND 不发起任何刷新请求

#### Scenario: 运行中 run 切换 term-grid link
GIVEN 用户在 `term-grid:linkA` tab 看到一个 running run
WHEN 用户切到 `term-grid:linkB`
THEN activePanel 字符串从 `term-grid:linkA` 变为 `term-grid:linkB`（prev 不是 null）
AND useEffect 内 `needsRefresh === true`（startsWith 'term-grid:'）
AND 对 `runsQueryKeyValue(linkB)` 对应 scope 下所有 running run 发起 GET 拉取
