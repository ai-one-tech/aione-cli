# Design：修复 ActionCard「已运行 X 秒」不刷新

> 动机与范围参见 [proposal.md](./proposal.md)。规范细节参见 [specs/action-runs-realtime-display/spec-delta.md](./specs/action-runs-realtime-display/spec-delta.md)。本文档只补充"怎么做"层面的技术决策。

---

## 1. 后端：`push_event` 系列函数附带 `uptime_secs`

### 1.1 共享一个计算辅助函数

在 `src/action.rs` 顶部加一个私有辅助函数：

```rust
fn compute_uptime_secs(meta: &ActionRunMeta) -> Option<i64> {
    if meta.status == ActionRunStatus::Running {
        let elapsed = (Utc::now() - meta.started_at).num_seconds();
        Some(elapsed.max(0))
    } else {
        None
    }
}
```

理由：

- `push_event` / `push_op_event` / `push_created_event` 三处都需要"基于 meta 计算 uptime_secs"的同一段代码；
- 用一个函数后，三处的判定逻辑就一定一致，不会出现一处按 status=Running 算、另一处却忘了的漂移；
- 顺带消除 `running_heartbeat()` 里的相同计算（直接复用），减少重复。

### 1.2 改造三处 push 函数

- **`push_created_event`**：当前已有 `if meta.status == ActionRunStatus::Running` 分支算 `uptime_secs`，只需把局部变量 `uptime_secs` 直接传给 `ActionRunEvent.uptime_secs`（不再让 created 帧保持 `None`）。
- **`push_event`**：当前硬编码 `uptime_secs: None`，改为 `uptime_secs: compute_uptime_secs(&meta)`。
- **`push_op_event`**：与 `push_event` 同样改造，使 op 帧在 run 仍为 Running 时也带上 `uptime_secs`。这点对前端来说是"免费的红利"——`op_stop_requested` 是用户点 stop 后服务端立刻回执的，几乎同时 `push_event("status", ...)` 也会 fire，两条都带 uptime 能让前端拿到至少一个值。

### 1.3 字段语义注释更新

`ActionRunEvent.uptime_secs` 的 doc 注释目前写"仅在 `kind == 'created'` 且 `status == Running` 时由发送方填入"，改为"仅在发送瞬间 run 处于 `Running` 时由发送方填入；其它时刻为 `None`"。

`web/src/types.ts` 的 `ActionRunEvent.uptime_secs` 注释同步改为更通用的描述。

---

## 2. 前端：delta handler 同步 uptime 到 cache

### 2.1 现状

`web/src/App.tsx` 的 `action_runs` topic delta handler 当前只在 `kind === "running_tick"` 分支把 `tick.uptime_secs` 写回 cache；`log` / `status` / `created` 三个分支只 append 日志或修改 `status`，没有同步 `uptime_secs`。

### 2.2 改造方式

在三个分支里，事件处理完之后，如果 `event.uptime_secs` 是 `number` 就把它一并写回 cache：

```ts
function applyUptime(run: ActionRun, event: ActionRunEvent): ActionRun {
  return typeof event.uptime_secs === 'number'
    ? { ...run, uptime_secs: event.uptime_secs }
    : run
}
```

调用点：

- `case 'log'`：在拼接 `next` 之前/之后对目标 run 调用 `applyUptime`，与日志 append 一起放进一次 `setQueryData` 调用里，避免多次写入引发多余渲染。
- `case 'status'`：把 `uptime_secs` 一并写进 `run` 对象。
- `case 'created'`：通过 `appendCreatedRunToCache` 的 helper 里兼容地读取 `event.uptime_secs`，把它作为新建 run 的初始值。
- `case 'running_tick'`：维持现状。

### 2.3 不覆盖 cache 的原则

`applyUptime` 严格要求"`event.uptime_secs` 是 number 才覆盖"。这保证：

- 终态 status 帧（`event.uptime_secs` 未携带）不会把 cache 的 `uptime_secs` 清成 `undefined`；
- snapshot 帧的 meta 永远带 `uptime_secs`（`snapshot_with_cursor` 算过了），所以写回是放心的；
- 未知 kind 的事件不带 `uptime_secs`，也不会误清。

---

## 3. 前端：ActionCard 本地 1s 累加

### 3.1 hook 设计

直接在 `ActionCard.tsx` 内用一个本地 `useEffect` + `useState` 维护当前展示的秒数，无需抽到独立 hook（保持改动局部、便于 review）：

```ts
const baseUptime = run?.uptime_secs
const [tickSecs, setTickSecs] = useState(0)

// 当服务端推来的 uptime_secs 变化时，重置本地计时器的"起点"
useEffect(() => {
  setTickSecs(0)
}, [baseUptime])

useEffect(() => {
  if (!isRunning) return
  const id = window.setInterval(() => setTickSecs((s) => s + 1), 1000)
  return () => window.clearInterval(id)
}, [isRunning])

const displayUptime = typeof baseUptime === 'number' ? baseUptime + tickSecs : undefined
```

`runningForLabel` 从 `run.uptime_secs` 改成读 `displayUptime`。

### 3.2 为什么不用 `setInterval` 直接驱动渲染

直接在 `setInterval` 里 setState 会导致：

- 组件没有 `run.uptime_secs` 时（初始挂载前 / cache miss），不会渲染任何东西；
- 服务端推送的更新和本地计时"两个真相打架"，需要小心 merge。

`baseUptime + tickSecs` 这个写法：

- 服务端推 `uptime_secs` 变化时 `useEffect([baseUptime])` 立刻把 `tickSecs` 重置为 0，本地累加基于最新起点；
- 服务端 5 秒没推，本地累加也只比服务端最新值多 0~4 秒的"误差"，但绝不会回退；
- React 渲染节流到 1s，不会显著影响性能（一张卡片每秒 1 次 setState 完全可以接受）。

### 3.3 切 tab 后行为

ActionCard 在切走 tab 时会被卸载（`App.tsx` 按 `activePanel` 条件渲染面板组件）；切回时：

- React Query cache 中 `run.uptime_secs` 仍是切走前最后一次服务端推送的值（或切走期间服务端新推送的值，因为 WS 在切走期间仍持续推 delta，已写进 cache）；
- ActionCard 重新挂载，`baseUptime = run.uptime_secs`、`tickSecs = 0`，再起新计时器；
- 切走期间服务端推来的新 uptime 已经写进 cache，挂载瞬间 `baseUptime` 就反映出来，不会丢更新。

### 3.4 边界

- run.status 变为非 running 时，第二个 `useEffect` 的 cleanup 立刻清 timer；第一个 `useEffect` 也让 `tickSecs` 重置为 0，避免再次变回 running 时新 timer 起算在旧累加上。
- `run?.uptime_secs` 为 `undefined`（如 cache miss、run 处于 not_run）：`displayUptime` 是 `undefined`，`runningForLabel` 仍返回 `null`，行为与现在一致。

---

## 4. 不做的事

- 不在 `src/realtime.rs` 里接入 `running_heartbeat()` 定时推送：本次变更后 WS 协议层面的 heartbeat 已经不必要，log 帧 + 本地计时器组合足以覆盖需求。保持协议简洁，留给未来真有需要时再单独变更。
- 不改 `ActionRunMeta` / `ActionRunEvent` 的字段集合（仅修改 `uptime_secs` 的填充逻辑与注释）。
- 不引入新的 hook 或新文件，所有改动控制在 `src/action.rs`、`web/src/App.tsx`、`web/src/features/actions/ActionCard.tsx`、`web/src/types.ts` 四个文件。

---

## 5. 切回面板时主动刷新 running run（第二轮 bugfix）

### 5.1 仍存在的边角问题

3.3 节描述的"切 tab 后行为"假设 WS 在切走期间会持续推 delta 进 cache —— 但这只对"产日志的 run"成立。对于**静默 run**（cron 类、空闲的后台进程，不输出 stdout/stderr），切走 tab 的 N 分钟内不会有任何 WS log 帧被推下来，cache 中的 `run.uptime_secs` 永远是切走前的旧值。ActionCard 重新挂载时 `baseUptime` 是旧值，本地 `setInterval` 只能从旧值起跳，UI 显示比真实秒数慢几分钟。

### 5.2 解决思路

切回 `actions` / `term-grid:*` tab 时，主动调一次 `GET /api/action-runs/:id?include_logs=none` 拉最新 snapshot（GET 不会重启 run，副作用为零），用 `upsertRunByIdInCache` 写回 cache。这样 `run.uptime_secs` 立刻反映真实秒数，ActionCard `useEffect([baseUptime])` 检测到变化后把 `tickSecs` 归零，重新从最新值开始本地累加。

### 5.3 实现位置与依赖

在 `web/src/App.tsx` 的 `runs` 声明后新增一个独立的 `useEffect`，**只依赖 `[activePanel, queryClient, runsQueryKeyValue]`**：
- `activePanel` 触发条件判断；
- `queryClient` 与 `runsQueryKeyValue` 是稳定引用，但列入依赖数组让 ESLint exhaustive-deps 规则不报警（关闭规则也 OK，这里用注释 disable 即可）；
- **不**依赖 `runs` 本身，否则每条 WS log 帧都会触发一轮新的 GET（极端情况：1 秒 N 个 log，N 秒 N*N 个 GET）。

### 5.4 用 useRef 守门

`prevPanelForRefreshRef: useRef<ActivePanel | null>(null)`：

- 首次挂载时 `current === null`，effect 直接 return，不触发任何请求（数据流仍由 `runsQuery` 自己的首次 fetch 填充）；
- 后续每次 `activePanel` 字符串变化时，更新 ref 并判断 prev/next 关系：
  - prev 是字符串（已经挂载过），且与 next 不同 → 真正的切换；
  - 如果 next 是 `actions` 或 `term-grid:*` → 触发刷新；
  - 如果 next 是 `pm2` / `probe` → 不触发（这些面板用不到 ActionCard）。

### 5.5 in-flight 取消

`Promise.allSettled` 收集所有 GET 结果；effect cleanup 时通过 `cancelled` flag 丢弃过期的响应：

```ts
let cancelled = false
void (async () => {
  const results = await Promise.allSettled(runningRunIds.map(...))
  if (cancelled) return
  for (const result of results) if (result.status === 'fulfilled') upsertRunByIdInCache(...)
})()
return () => { cancelled = true }
```

这避免"切到 pm2 后又立刻切回 actions 时上一次 fetch 还没回来"覆盖掉刚写入的 cache。

### 5.6 与 ActionCard 的协同

```
切回 tab → useEffect 触发 → GET /api/action-runs/:id → upsertRunByIdInCache 写 cache
   → React 重新计算 runsQuery.data
   → latestRun(actionId) 返回新的 ActionRun (含最新 uptime_secs)
   → ActionCard 重新挂载时 baseUptime = 新值
   → useEffect([baseUptime]) 触发，把 tickSecs 归零
   → setInterval 启动，本地从最新值开始累加
```

UI 表现：切回 tab 瞬间，"已运行 X"从旧值跳到真实最新值（可能跳几十秒甚至几分钟），然后按真实秒数继续 1s 1s 累加。
