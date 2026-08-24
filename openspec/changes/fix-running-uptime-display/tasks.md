# 任务：修复 ActionCard「已运行 X 秒」不刷新

## 1. 后端：让 push_event 系列函数附带 uptime_secs

- [x] 1.1 在 `src/action.rs` 中新增私有辅助函数 `compute_uptime_secs(meta: &ActionRunMeta) -> Option<i64>`，按 status == Running 计算 `(Utc::now() - meta.started_at).num_seconds().max(0)`，否则返回 None
- [x] 1.2 改造 `push_event`：把 `uptime_secs: None` 替换为 `uptime_secs: compute_uptime_secs(&meta)`；事件构造的其它字段不动
- [x] 1.3 改造 `push_op_event`：同样改为 `compute_uptime_secs(&meta)`
- [x] 1.4 改造 `push_created_event`：当前已有同名局部变量 `uptime_secs`，把它直接写进 `ActionRunEvent.uptime_secs`，不再写 None
- [x] 1.5 同步改造 `running_heartbeat()` 复用同一个辅助函数（可选，去重即可）
- [x] 1.6 更新 `src/action.rs` 中 `ActionRunEvent.uptime_secs` 的 doc 注释（不再局限于 kind='created'）
- [x] 1.7 `cargo check` 通过

## 2. 前端类型注释

- [x] 2.1 更新 `web/src/types.ts` 中 `ActionRunEvent.uptime_secs` 的注释，与后端语义对齐

## 3. 前端 delta handler 同步 uptime 到 cache

- [x] 3.1 在 `web/src/App.tsx` 的 `action_runs` delta handler 内抽出本地 helper `applyUptime(run, event)`：当 `event.uptime_secs` 是 number 时返回 `{...run, uptime_secs: event.uptime_secs}`，否则原样返回
- [x] 3.2 在 `case 'log'` 分支：append 日志的同时对目标 run 调用 `applyUptime`（合并到同一次 setQueryData 调用）
- [x] 3.3 在 `case 'status'` 分支：更新 status 的同时调用 applyUptime
- [x] 3.4 在 `case 'created'` 分支：检查 `appendCreatedRunToCache` 是否已经处理 uptime_secs；如果没有，在 helper 内补齐
- [x] 3.5 `running_tick` 分支维持现状
- [x] 3.6 TypeScript 编译通过（仅 pre-existing errors，无新增）

## 4. 前端 ActionCard 本地 1s 累加

- [x] 4.1 在 `web/src/features/actions/ActionCard.tsx` 中引入 `useState` 维护 `tickSecs`（默认 0）
- [x] 4.2 引入 `useEffect` 监听 `run?.uptime_secs` 变化，变化时 `setTickSecs(0)`
- [x] 4.3 引入第二个 `useEffect`：仅在 `isRunning` 为 true 时启动 `window.setInterval(..., 1000)`，cleanup 阶段 `clearInterval`
- [x] 4.4 把 `runningForLabel` 内部的 `run.uptime_secs` 替换为 `baseUptime + tickSecs`，baseUptime 为 undefined 时仍走原 null 分支
- [x] 4.5 TypeScript 编译通过

## 5. 切回 actions / term-grid tab 时刷新 running run

- [x] 5.1 在 `web/src/App.tsx` 引入 `prevPanelForRefreshRef`（`useRef<ActivePanel | null>`）记录上一次的 activePanel
- [x] 5.2 在 `runs` 声明后新增一个 `useEffect`：当 `activePanel` 字符串发生变化（且 prev 不是 null）且目标是 `actions` / `term-grid:*` 时，对当前 React Query cache 中所有 `status === 'running'` 的 run 并行调 `GET /api/action-runs/:id?include_logs=none`，拿到 snapshot 后用 `upsertRunByIdInCache` 写回 all-scope cache 与 runsQueryKeyValue
- [x] 5.3 effect 不依赖 `runs` 本身（避免每条 WS log 帧都 refetch），用 `queryClient.getQueryData(runsQueryKeyValue)` 读取切换那一刻的快照；cleanup 时通过 `cancelled` flag 丢弃过期的响应
- [x] 5.4 `tsc --noEmit` 不新增错误

## 6. 归档

- [ ] 6.1 实施完成后由 archive 工作流把 `specs/action-runs-realtime-display/spec-delta.md` 合并进 `openspec/specs/action-runs-realtime-display/spec.md`
- [ ] 6.2 任何 implementation 与 spec-delta 的偏差写进 `DEVELOPMENT_PROGRESS.md`（如有）
