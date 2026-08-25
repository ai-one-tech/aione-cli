import type { ActivePanel } from '../types'

/**
 * Query cache scopes. Each panel ("actions", "pm2", "probe",
 * "term-grid:<linkId>") gets its own slice of the action-runs / term-grid
 * caches so we can lazily fetch only the data the active panel needs
 * (WebSocket still feeds the full picture; see `useRealtimeTopic` below).
 *
 * The decision: actions 全量拉一次（用来渲染分组列表）；term-grid 按当前
 * link 拉；pm2 / probe 按面板整体拉。ActionRunManager 的 runs 数据按面板
 * scope 拆分缓存，避免一次性把所有 link 的历史拉回来。
 */
export type RunsScope = 'actions' | `term-grid:${string}` | 'all'

export function runsScopeForPanel(panel: ActivePanel, termGridLinkId: string | null): RunsScope {
  if (panel === 'actions') return 'actions'
  if (panel.startsWith('term-grid:') && termGridLinkId) return `term-grid:${termGridLinkId}`
  return 'all'
}

export function runsQueryKey(scope: RunsScope): readonly unknown[] {
  return ['action-runs', scope]
}

export type TermGridActionsScope = string | 'all'
export function termGridActionsQueryKey(linkId: string | null): readonly unknown[] {
  return ['term-grid-actions', linkId ?? 'all']
}

export function actionsQueryKey(): readonly unknown[] {
  return ['actions', 'all']
}

export function allRunsQueryKey(): readonly unknown[] {
  return ['action-runs', 'all']
}

/**
 * 根据 run 的 action_id 决定它属于哪个 runs-scope。term-grid cell 的
 * action id 前缀是 `term-grid:<linkId>:`，普通 action 不带这个前缀。
 */
export function scopeForActionId(actionId: string): RunsScope {
  const m = /^term-grid:([^:]+):/.exec(actionId)
  if (m && m[1]) return `term-grid:${m[1]}`
  return 'actions'
}

export function invalidateAllRunsQueries(queryClient: { invalidateQueries: (input: { queryKey: readonly unknown[] }) => Promise<unknown> }) {
  return Promise.all([
    queryClient.invalidateQueries({ queryKey: ['action-runs'] }),
  ])
}
