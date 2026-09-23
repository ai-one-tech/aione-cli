import type { QueryClient } from '@tanstack/react-query'
import type { ActionDefinition, ActionRun, ActionRunEvent } from '../types'
import { allRunsQueryKey, runsQueryKey, scopeForActionId, type RunsScope } from './queryScopes'

/**
 * Canonical runs cache key for the global scope. Every place that builds /
 * mutates the live `action-runs` list routes through here so the SSE bridge
 * and optimistic UI updates stay aligned on the same shape. We also write
 * per-scope slices (`['action-runs', 'actions']` / `['action-runs',
 * 'term-grid:<linkId>']`) so panel switching can render without an extra
 * HTTP round trip — see `runsScopeForPanel`.
 */
export const ACTION_RUNS_QUERY_KEY = allRunsQueryKey()

/**
 * Marker prefix used by `insertOptimisticRunningRun` so the SSE `created`
 * handler can recognise and evict the temporary entry once the server
 * pushes the authoritative run.
 *
 * Note: backend run ids are UUID v4, so this string can never collide with
 * an authoritative id.
 */
export const PLACEHOLDER_RUN_ID_PREFIX = 'placeholder-action-run-'

/**
 * Build the live optimistic `ActionRun` record inserted into the cache the
 * instant the user clicks "立即启动" inside the auto-start dialog. The
 * real server push (a `kind: 'created'` SSE delta) will overwrite this
 * entry — see `clearPlaceholderRunsForAction` — so we set
 * `started_at` to the epoch so `latestRun` always prefers the real run
 * if both end up in the cache simultaneously.
 */
function buildOptimisticRunningRun(action: ActionDefinition): ActionRun {
  return {
    id: `${PLACEHOLDER_RUN_ID_PREFIX}${action.id}-${Date.now()}`,
    action_id: action.id,
    action_name: action.name,
    group: action.group,
    rendered_command: action.command,
    cwd: action.cwd,
    status: 'running',
    started_at: new Date(0).toISOString(),
    logs: [],
  }
}

/**
 * Insert an optimistic `running` record for `action` so the matching
 * `ActionCard` switches its badge to "运行中" before the server has had a
 * chance to broadcast the `created` SSE delta. Pair every call with
 * `clearPlaceholderRunsForAction` once the real run lands.
 *
 * Writes to the all-scope cache and to the action_id's resolved scope so
 * both views reflect the optimistic entry immediately.
 */
export function insertOptimisticRunningRun(
  queryClient: QueryClient,
  action: ActionDefinition,
): void {
  const placeholder = buildOptimisticRunningRun(action)
  const scope = scopeForActionId(action.id)
  upsertRunInAllScopes(queryClient, placeholder, scope, (list) => {
    // Avoid piling up duplicate placeholders when the user re-clicks
    // "立即启动" before the server has settled.
    return list.filter(
      (run) => !(run.id.startsWith(PLACEHOLDER_RUN_ID_PREFIX) && run.action_id === action.id),
    )
  })
}

/**
 * Drop every placeholder entry for `actionId`. Called from the SSE
 * `created` handler so the temporary optimistic record is replaced (not
 * duplicated) by the authoritative one.
 */
export function clearPlaceholderRunsForAction(
  queryClient: QueryClient,
  actionId: string,
): void {
  const scope = scopeForActionId(actionId)
  queryClient.setQueryData<ActionRun[]>(ACTION_RUNS_QUERY_KEY, (prev) =>
    (prev ?? []).filter(
      (run) => !(run.id.startsWith(PLACEHOLDER_RUN_ID_PREFIX) && run.action_id === actionId),
    ),
  )
  queryClient.setQueryData<ActionRun[]>(runsQueryKey(scope), (prev) =>
    (prev ?? []).filter(
      (run) => !(run.id.startsWith(PLACEHOLDER_RUN_ID_PREFIX) && run.action_id === actionId),
    ),
  )
}

/**
 * Append a real `created` payload (as it arrives over SSE) into the cache.
 * Idempotent on `run_id` so race conditions with the periodic snapshot
 * frame can never duplicate the row.
 *
 * Mirrors the inline `case 'created':` branch in `App.tsx`; keeping the
 * same body in one place ensures the auto-start optimistic insert and the
 * server-driven path share identical merge semantics.
 *
 * Writes into both the all-scope cache and the action_id's resolved scope
 * so any panel that becomes active immediately reflects the new run.
 */
export function appendCreatedRunToCache(
  queryClient: QueryClient,
  raw: unknown,
): void {
  if (typeof raw !== 'object' || raw === null) return
  const created = raw as {
    run_id?: unknown
    action_id?: unknown
    status?: unknown
    started_at?: unknown
    finished_at?: unknown
    uptime_secs?: unknown
    user_username?: unknown
    rendered_command?: unknown
    cwd?: unknown
    action_name?: unknown
    group?: unknown
    exit_code?: unknown
  }
  const runId = typeof created.run_id === 'string' ? created.run_id : null
  const actionId = typeof created.action_id === 'string' ? created.action_id : null
  if (!runId || !actionId) return
  const newRun: ActionRun = {
    id: runId,
    action_id: actionId,
    action_name: typeof created.action_name === 'string' ? created.action_name : '',
    group: typeof created.group === 'string' ? created.group : '',
    rendered_command: typeof created.rendered_command === 'string'
      ? created.rendered_command
      : '',
    cwd: typeof created.cwd === 'string' ? created.cwd : undefined,
    status: (created.status as ActionRun['status']) ?? 'running',
    exit_code: typeof created.exit_code === 'number' ? created.exit_code : undefined,
    started_at: typeof created.started_at === 'string'
      ? created.started_at
      : new Date().toISOString(),
    finished_at: typeof created.finished_at === 'string'
      ? created.finished_at
      : undefined,
    uptime_secs: typeof created.uptime_secs === 'number'
      ? created.uptime_secs
      : undefined,
    logs: [],
  }
  const scope = scopeForActionId(actionId)
  upsertRunInAllScopes(queryClient, newRun, scope, (list) => {
    if (list.some((run) => run.id === runId)) return list
    const withoutPlaceholders = list.filter(
      (run) => !(run.id.startsWith(PLACEHOLDER_RUN_ID_PREFIX) && run.action_id === actionId),
    )
    return [...withoutPlaceholders, newRun]
  })
}

/**
 * 把事件帧里携带的 `uptime_secs`（如果有）合并到现有 run 上。
 *
 * 后端 `push_event` / `push_op_event` / `push_created_event` 共用
 * `compute_uptime_secs`：run 当前是 Running 时返回 Some(elapsed)，
 * 其它状态（Stopping / Exited / Failed / Stopped / Abandoned）返回 None。
 * 后端靠 `skip_serializing_if = "Option::is_none"` 把 None 字段从 JSON
 * 里省略掉，前端对应表现是 `event.uptime_secs === undefined`。
 *
 * 因此：
 * - `event.uptime_secs === number` → 用它覆盖 cache 中的最新已知秒数
 *   （包括 status 帧：running 期间触发的 status 切换仍会带值）；
 * - `event.uptime_secs === undefined` → 原样返回 run，**不**覆盖，
 *   避免终态帧把 cache 的"上一秒最新已知秒数"误清掉。
 *
 * 调用方把它跟其它字段更新（logs append / status 覆盖）合并到同一次
 * `setQueryData` 调用里，避免对同一 key 多次写入造成多余渲染。
 */
export function applyUptime(run: ActionRun, event: ActionRunEvent): ActionRun {
  return typeof event.uptime_secs === 'number'
    ? { ...run, uptime_secs: event.uptime_secs }
    : run
}

/**
 * Apply `transform` to every per-scope cache slice that contains
 * `scope`. Centralises the dual-write logic so every mutator above stays
 * consistent: write to the all-scope slice (used by the SSE snapshot
 * initialiser) AND to the per-scope slice (`actions` /
 * `term-grid:<linkId>`).
 */
function upsertRunInAllScopes(
  queryClient: QueryClient,
  newRun: ActionRun,
  scope: RunsScope,
  transform: (list: ActionRun[]) => ActionRun[],
): void {
  queryClient.setQueryData<ActionRun[]>(ACTION_RUNS_QUERY_KEY, (prev) =>
    transform(prev ?? []),
  )
  // Only write the per-scope slice when the scope is concrete (not the
  // sentinel `all` cache key). Per-scope caches are panel-bound and we
  // don't want to leak term-grid runs into the global cache accidentally.
  if (scope !== 'all') {
    queryClient.setQueryData<ActionRun[]>(runsQueryKey(scope), (prev) =>
      transform(prev ?? []),
    )
  }
}

/**
 * Replace an existing run (matched by `id`) with `next` in every cache
 * slice that contains it. Used by mutation `onSuccess` callbacks so the
 * triggering panel reflects the server's authoritative response the
 * instant the HTTP call resolves, without waiting for the next SSE
 * status / heartbeat frame.
 *
 * If `id` isn't present in a slice (very fresh run, SSE hasn't landed
 * yet) the entry is inserted at the tail so panel subscribers see the
 * data the same way the SSE `created` handler would have written it.
 */
export function upsertRunByIdInCache(
  queryClient: QueryClient,
  next: ActionRun,
  /**
   * Optional set of query keys that may *also* be derived from the runs
   * cache (e.g. `runsQueryKey(scope) ++ scopeIds` used by App's
   * per-panel `runsQuery`). When provided, the same merge is applied
   * to each cache entry so panels reading from those keys see the new
   * run without an extra HTTP round trip.
   */
  extraCacheKeys: readonly (readonly unknown[])[] = [],
): void {
  const merge = (list: ActionRun[]): ActionRun[] => {
    const idx = list.findIndex((run) => run.id === next.id)
    if (idx === -1) return [...list, next]
    const copy = list.slice()
    // logsClearedAt 是纯前端本地标记 (后端响应从不携带), 这里全量替换
    // 成服务端返回的 `next` 时保留旧值——否则会被悄悄重置为
    // undefined, 下一次真正清空日志时 (run.logsClearedAt ?? 0) + 1
    // 可能与 ActionCard 之前记过的旧值重合, 让清空信号被漏判。
    copy[idx] = { ...next, logsClearedAt: copy[idx].logsClearedAt }
    return copy
  }
  queryClient.setQueryData<ActionRun[]>(ACTION_RUNS_QUERY_KEY, (prev) =>
    merge(prev ?? []),
  )
  for (const key of extraCacheKeys) {
    queryClient.setQueryData<ActionRun[]>(key, (prev) => merge(prev ?? []))
  }
  const scope = scopeForActionId(next.action_id)
  if (scope !== 'all') {
    queryClient.setQueryData<ActionRun[]>(runsQueryKey(scope), (prev) =>
      merge(prev ?? []),
    )
  }
}
