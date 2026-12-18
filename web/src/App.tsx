import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useCallback, useDeferredValue, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import Sun from 'lucide-react/dist/esm/icons/sun'
import Moon from 'lucide-react/dist/esm/icons/moon'
import LockKeyhole from 'lucide-react/dist/esm/icons/lock-keyhole'
import LogOut from 'lucide-react/dist/esm/icons/log-out'
import Settings from 'lucide-react/dist/esm/icons/settings'
import BookOpen from 'lucide-react/dist/esm/icons/book-open'
import RefreshCw from 'lucide-react/dist/esm/icons/refresh-cw'
import { ToastStack } from './components/ToastStack'
import type { ToastMessage } from './types'
import { pushToast, subscribeToToasts } from './lib/toast'
import { Button } from './components/ui/button'
import { Badge } from './components/ui/badge'
import { RealtimeStatusIndicator } from './components/RealtimeStatusIndicator'
import { Input } from './components/ui/input'
import { TabsList, TabsTrigger } from './components/ui/tabs'
import { ActionFormDialog } from './features/actions/ActionFormDialog'
import { ActionHistoryDialog } from './features/actions/ActionHistoryDialog'
import { ActionLogsDialog } from './features/actions/ActionLogsDialog'
import { ActionViewDialog } from './features/actions/ActionViewDialog'
import { ActionsModulePage } from './features/actions/ActionsModulePage'
import { RunnerModulePage } from './features/runner/RunnerModulePage'
import { AgentProviderModulePage } from './features/agent-provider/AgentProviderModulePage'
import { DeleteActionDialog } from './features/actions/DeleteActionDialog'
import { DeletePm2Dialog } from './features/pm2/DeletePm2Dialog'
import { Pm2FormDialog } from './features/pm2/Pm2FormDialog'
import { Pm2LogsDialog } from './features/pm2/Pm2LogsDialog'
import { Pm2ModulePage } from './features/pm2/Pm2ModulePage'
import { ProbeEventDetailDialog } from './features/probe/ProbeEventDetailDialog'
import { ProbeIntegrationDialog } from './features/probe/ProbeIntegrationDialog'
import { ProbeModulePage } from './features/probe/ProbeModulePage'
import { SettingsDialog } from './features/settings/SettingsDialog'
import type { UserCredentialsHandle } from './features/settings/UserCredentialsPanel'
import { SkillsDialog } from './features/skills/SkillsDialog'
import { DeleteTermGridLinkDialog } from './features/term-grid/DeleteTermGridLinkDialog'
import { TermGridLinkDialog } from './features/term-grid/TermGridLinkDialog'
import { TermGridModulePage } from './features/term-grid/TermGridModulePage'
import { AutoStartTrigger } from './features/auto-start/AutoStartTrigger'
import { listGroups as listTermGridGroups } from './features/term-grid/api'
import { groupFilterName, termGridGroupsKey } from './features/term-grid/useTermGridGroups'
import { actionMatchesSearch, actionPayload, formFromAction, groupName } from './lib/actions'
import { translate, useI18n, type Language } from './i18n'
import { api, apiUrl, authStatus, login, logout } from './lib/api'
import { scrollElementToBottom } from './lib/logs'
import { moduleForActivePanel, resolveTermGridPanel, termGridLinkId } from './lib/navigation'
import { pm2Payload, pm2ProcessMatchesSearch } from './lib/pm2'
import { portsStore } from './lib/ports'
import { probeEventMatchesSearch } from './lib/probe'
import { useRealtimeTopic } from './lib/useRealtime'
import {
  ACTION_RUNS_QUERY_KEY,
  applyUptime,
  appendCreatedRunToCache,
  insertOptimisticRunningRun,
  upsertRunByIdInCache,
} from './lib/actionRunsCache'
import {
  allRunsQueryKey,
  runsQueryKey,
  scopeForActionId,
  actionsQueryKey,
  runsScopeForPanel,
  termGridActionsQueryKey,
  type RunsScope,
} from './lib/queryScopes'
import {
  loadFilterCache,
  saveFilterCache,
  getCachedFilters,
  updateCachedFilters,
  removeTermGridFromCache,
  type FilterCache,
} from './lib/filterCache' 
import type {
  ActionDefinition,
  ActionFormState,
  ActionHistoryRecord,
  ActionRun,
  ActionRunEvent,
  ActionStatusFilter,
  ActivePanel,
  AppSettings,
  Pm2FormState,
  AutoStartEntry,
  Pm2LogEvent,
  Pm2Process,
  PortsEvent,
  ProbeEvent,
  TermGridLink,
  TermGridLinkFormState,
  ToastTone,
} from './types'
import { emptyForm, emptyPm2Form, emptyTermGridLinkForm } from './types'

const emptyActions: ActionDefinition[] = []
const emptyRuns: ActionRun[] = []
const emptyPm2Processes: Pm2Process[] = []
const emptyTermGridLinks: TermGridLink[] = []
const emptyTermGridActions: ActionDefinition[] = []
const emptyProbeEvents: ProbeEvent[] = []
const probePageSize = 100
const defaultTerminalLogLines = 100
const activePanelStorageKey = 'aione-cli-active-panel'
const panelScrollPositionsStorageKey = 'aione-cli-panel-scroll-positions'
const lastTermGridIdStorageKey = 'aione-cli-last-termgrid-id'

function savedActivePanel(): ActivePanel {
  if (typeof window === 'undefined') return 'actions'

  const saved = localStorage.getItem(activePanelStorageKey) || localStorage.getItem('aione:active-panel')
  if (
    saved === 'actions' ||
    saved === 'pm2' ||
    saved === 'probe' ||
    saved === 'agent-provider' ||
    saved === 'runner' ||
    saved?.startsWith('term-grid:')
  )
    return saved as ActivePanel
  return 'actions'
}

function savedPanelScrollPositions(): Record<string, number> {
  if (typeof window === 'undefined') return {}

  try {
    const saved = JSON.parse(localStorage.getItem(panelScrollPositionsStorageKey) ?? '{}') as Record<string, unknown>
    return Object.fromEntries(
      Object.entries(saved).filter((entry): entry is [string, number] => typeof entry[1] === 'number' && entry[1] >= 0),
    )
  } catch {
    return {}
  }
}

function errorMessage(err: unknown, fallback: string) {
  return err instanceof Error ? err.message : fallback
}

function appendLimitedLog(logs: Pm2LogEvent[], item: Pm2LogEvent, limit: number) {
  if (limit <= 1) return [item]
  return [...logs.slice(-(limit - 1)), item]
}

export function App() {
  const queryClient = useQueryClient()
  const { language, setLanguage, t } = useI18n()
  const [theme, setTheme] = useState<'light' | 'dark'>(() => {
    if (typeof window !== 'undefined') {
      const saved = localStorage.getItem('theme') as 'light' | 'dark' | null
      if (saved) return saved
      return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'
    }
    return 'dark'
  })

  useEffect(() => {
    const root = window.document.documentElement
    root.classList.remove('light', 'dark')
    root.classList.add(theme)
    localStorage.setItem('theme', theme)
  }, [theme])

  const toggleTheme = () => setTheme((prev) => (prev === 'light' ? 'dark' : 'light'))

  const credentialsHandleRef = useRef<UserCredentialsHandle | null>(null)
  const setCredentialsHandle = useCallback(
    (handle: UserCredentialsHandle | null) => {
      credentialsHandleRef.current = handle
    },
    [],
  )
  const [credentialsBusy, setCredentialsBusy] = useState(false)
  const logRefs = useRef<Record<string, HTMLDivElement | null>>({})
  const pm2LogRefs = useRef<Record<number, HTMLDivElement | null>>({})
  const stickyLogRefs = useRef<Record<string, boolean>>({})
  const stickyPm2LogRefs = useRef<Record<number, boolean>>({})
  const [activePanel, setActivePanel] = useState<ActivePanel>(savedActivePanel)
  const panelScrollPositions = useRef<Record<string, number>>(savedPanelScrollPositions())
  const pendingScrollRestore = useRef<ActivePanel | null>(activePanel)
  // 从「内网穿透」记录跳转到关联 Action / Term Grid / PM2 卡片时的高亮目标。
  // matchId 对 action 是完整 action.id，对 pm2 是进程名（后端 target_id 存的
  // 就是进程名而不是数字 id）。命中面板渲染后自动滚动 + 描边，2.5s 后清空。
  const [highlight, setHighlight] = useState<{ panel: ActivePanel; matchId: string } | null>(null)
  const [historyAction, setHistoryAction] = useState<ActionDefinition | null>(null)
  const [authToken, setAuthToken] = useState('')
  const authQuery = useQuery({
    queryKey: ['auth-status'],
    queryFn: ({ signal }) => authStatus(signal),
  })
  const isAuthenticated = authQuery.data?.authenticated ?? false
  const activeTermGridLinkId = termGridLinkId(activePanel)
  // Actions 始终全量拉一次（用于渲染分组列表），仅在 actions tab 激活
  // 时启用。切到其它面板时不会再触发 /api/actions 请求。
  const actionsQuery = useQuery({
    queryKey: actionsQueryKey(),
    queryFn: ({ signal }) => api<ActionDefinition[]>('/api/actions', { signal }),
    enabled: isAuthenticated && activePanel === 'actions',
  })
  // 仅当前面板所需的 runs：actions tab 时按当前选中分组过滤；term-grid
  // tab 时按当前 link 过滤。WebSocket 仍持续推全量作为兜底。
  // 真正的 runsQuery 在 termGridActionsQuery 之后声明，以便其 queryFn
  // 能复用 termGridActionsQuery.data 与 selectedGroups。
  const runsScope: RunsScope = runsScopeForPanel(activePanel, activeTermGridLinkId)
  // Replace the prior 2s polling with a global SSE stream. The snapshot frame
  // arrives on connect/reconnect and overwrites the cache. Status deltas
  // trigger a refetch (meta changes are infrequent). Log deltas are appended
  // directly into the cached `logs` array so both the inline ActionCard view
  // and the enlarged ActionLogsDialog render in realtime. The trim mirrors
  // the server-side `push_event` ring buffer (`terminal_log_lines`) so the
  // UI never grows unbounded between snapshot refreshes. See
  // openspec/specs/realtime-push/spec.md.
  useRealtimeTopic<ActionRun[]>(
    'action_runs',
    {
      snapshot: (data) => {
        // 服务器推送的 snapshot 是全量；写入 all-scope 缓存作为权威源。
        // 各面板 scope 的缓存（按 command_id 过滤后的子集）在面板激活
        // 时通过 /api/action-runs?command_id= 单独拉取，本快照仅做全量
        // 备份——面板切换时优先用对应 scope 的 cache，未命中再触发 fetch。
        queryClient.setQueryData<ActionRun[]>(ACTION_RUNS_QUERY_KEY, data)
      },
      delta: (raw) => {
        if (typeof raw !== 'object' || raw === null) return
        const event = raw as ActionRunEvent
        const kind = (raw as { kind?: unknown }).kind
        // 从 delta 帧里解析 action_id 以路由到正确的 scope。
        const actionId =
          typeof (raw as { action_id?: unknown }).action_id === 'string'
            ? ((raw as { action_id?: string }).action_id as string)
            : null
        const runId =
          typeof (raw as { run_id?: unknown }).run_id === 'string'
            ? ((raw as { run_id?: string }).run_id as string)
            : null
        const scope: ReturnType<typeof scopeForActionId> = actionId
          ? scopeForActionId(actionId)
          : 'all'
        const writeAll = (mutator: (prev: ActionRun[]) => ActionRun[]) => {
          queryClient.setQueryData<ActionRun[]>(ACTION_RUNS_QUERY_KEY, (prev) =>
            mutator(prev ?? []),
          )
          if (scope !== 'all') {
            queryClient.setQueryData<ActionRun[]>(runsQueryKey(scope), (prev) =>
              mutator(prev ?? []),
            )
          }
          // 同步当前面板的派生 runsQuery 缓存（runsQueryKey(scope) ++
          // sorted(scopeIds)）。WebSocket 收到的是全量增删日志事件，理应
          // 反映在面板的 runsQuery.data 上；如果只写 scope slice，面板
          // 组件拿到的还是上一次 fetch 的旧版，靠 invalidate 兜底又需要
          // 等待下次切换 tab/动作重拉。
          for (const key of [runsQueryKeyValue]) {
            queryClient.setQueryData<ActionRun[]>(key, (prev) => mutator(prev ?? []))
          }
        }
        switch (kind) {
          case 'status':
            // 生命周期变更 — 把状态 / uptime_secs 合并进 cache,避免依赖下次
            // snapshot 才能反映最新的 running 秒数（旧实现：status 帧从不携带
            // uptime，前端靠 snapshot 才能刷新"已运行 X",本次改造后服务端
            // push_event 会把当下秒数写进事件帧）。
            //
            // 之前这里额外调用过 invalidateQueries(['action-runs'])"失效对应
            // scope 让 React Query 自动重拉"，但列表接口默认 include_logs=none，
            // 重拉结果会把这个 scope 下**所有** run（不只是状态变化的这一个）
            // 缓存里刚累积的实时日志整体替换成 undefined —— 对一个跑了几秒就
            // 被点停止的 run，表现为"点停止，日志立刻被清空"。exit_code /
            // finished_at 这两个 WS 帧不携带、真正需要靠 invalidate 才能刷新
            // 的字段，在 ActionCard / ActionLogsDialog 里都没有被读取（只有
            // 独立拉取数据的 ActionHistoryDialog 用到），所以直接去掉这次
            // invalidate 是安全的。
            if (runId) {
              writeAll((list) =>
                list.map((run) => {
                  if (run.id !== runId) return run
                  const next: ActionRun = {
                    ...run,
                    status: (event.status as ActionRun["status"]) ?? run.status,
                  }
                  return applyUptime(next, event)
                }),
              )
            }
            break
          case 'log': {
            // Append a single stdout/stderr line to the cached run. Immutably
            // rebuild the affected run so dependent components (ActionCard /
            // ActionLogsDialog) re-render, and trim to the same cap the
            // server enforces in `push_event` so the UI stays bounded.
            const cap = terminalLogLines
            if (!runId) return
            writeAll((list) =>
              list.map((run) => {
                if (run.id !== runId) return run
                const next = (run.logs ?? []).concat(event)
                const withLogs = next.length > cap
                  ? { ...run, logs: next.slice(next.length - cap) }
                  : { ...run, logs: next }
                return applyUptime(withLogs, event)
              }),
            )
            break
          }
          case 'created': {
            // A new run was just started (e.g. via the MCP `action_run` tool
            // while this tab was already open). The shared helper does the
            // cache merge, clearing any optimistic placeholder entry the
            // auto-start "立刻启动" button may have inserted milliseconds
            // earlier.
            appendCreatedRunToCache(queryClient, raw)
            // `appendCreatedRunToCache` 只写了 ACTION_RUNS_QUERY_KEY 和
            // runsQueryKey(scope)，没有写 runsQueryKeyValue（当前面板派生
            // cache）。补写这一层，使 React Query 感知 cache 变化并触发
            // 重渲染，让其他 tab 的 ActionCard 立即显示新 run。
            const runId = typeof (raw as { run_id?: unknown }).run_id === 'string'
              ? ((raw as { run_id?: string }).run_id as string) : null
            if (runId) {
              const all = queryClient.getQueryData<ActionRun[]>(ACTION_RUNS_QUERY_KEY) ?? []
              const created = all.find((r) => r.id === runId)
              if (created) {
                queryClient.setQueryData<ActionRun[]>(runsQueryKeyValue, (prev) => {
                  if (!prev) return [created]
                  if (prev.some((r) => r.id === runId)) return prev
                  return [...prev, created]
                })
              }
            }
            break
          }
          case 'removed': {
            // 后端在 run 进入终态后会 release_run_buffers + 从 in-memory
            // map 删除, 同时广播本帧用于通知「该 run 不再是 live, 后端
            // 不再推送它的 log 帧」。**不要**从这里把 run 从 cache 中
            // filter 掉——否则 stop / 自然退出后 ActionCard 的 run prop
            // 变成 undefined, UI 上「已停止」徽章还在但日志区彻底空白,
            // 看起来像是「停止后日志被清空」(其实是 run 整个被踢出 UI)。
            // 改为只把 status 标记为事件携带的终态, 保留此前累积的 logs。
            // 后续如果用户清空 / 重新运行, 会按既有的 `op_logs_cleared` /
            // `created` 帧继续更新 cache, 不需要 invalidate 重拉。
            if (!runId) return
            writeAll((list) =>
              list.map((run) =>
                run.id === runId
                  ? {
                      ...run,
                      status:
                        (event.status as ActionRun['status'] | undefined) ?? run.status,
                    }
                  : run,
              ),
            )
            break
          }
          case 'op_stop_requested': {
            // 点击 stop 后由 ActionRunManager::stop 主动发出的回执，告知
            // 前端 stop API 已成功受理并已发信号。让所有 tab（包括同一 tab
            // 里别的 panel 缓存的 ACTION_RUNS_QUERY_KEY / scope slice）立刻
            // 把对应 run 标记为 stopping，避免依赖子进程真正终结带来的 status
            // 帧（最快也要几百毫秒）。这个 transient 状态会被后续 spawn_waiter
            // 推送的 status=stopped 帧覆盖。
            if (!runId) return
            writeAll((list) =>
              list.map((run) =>
                run.id === runId ? { ...run, status: 'stopping' as ActionRun['status'] } : run,
              ),
            )
            break
          }
          case 'op_logs_cleared': {
            // 点击清空日志后由 ActionRunManager::clear_logs 主动广播，使所有
            // tab / panel 的 logs 缓存立即清零（无需 invalidate 重拉）。运行中
            // 子进程后续真实日志稍后会继续 append。
            // logsClearedAt 自增：终态 run 的 logs 可能早就因为 'status' 分支
            // 的 invalidateQueries 变成 []，仅靠 logs.length 的 0 不足以让
            // ActionCard 侦测到"这次点击确实清空了"，必须给一个单调递增的
            // 显式信号。
            if (!runId) return
            writeAll((list) =>
              list.map((run) =>
                run.id === runId
                  ? { ...run, logs: [], logsClearedAt: (run.logsClearedAt ?? 0) + 1 }
                  : run,
              ),
            )
            break
          }
          case 'running_tick': {
            // 服务端 heartbeat：仅携带运行中 run 的轻量 meta，不含 logs。
            // 直接 merge 到 cache 对应 run，仅覆盖 uptime_secs / status 等
            // 元数据，保留 logs 不变。
            const tick = raw as {
              run_id?: unknown
              status?: unknown
              started_at?: unknown
              finished_at?: unknown
              uptime_secs?: unknown
            }
            const tickRunId = typeof tick.run_id === 'string' ? tick.run_id : null
            const uptime = typeof tick.uptime_secs === 'number' ? tick.uptime_secs : null
            if (!tickRunId || uptime === null) return
            writeAll((list) =>
              list.map((run) => {
                if (run.id !== tickRunId) return run
                return {
                  ...run,
                  status: (tick.status as ActionRun['status']) ?? run.status,
                  started_at: typeof tick.started_at === 'string' ? tick.started_at : run.started_at,
                  finished_at: typeof tick.finished_at === 'string'
                    ? tick.finished_at
                    : run.finished_at,
                  uptime_secs: uptime,
                }
              }),
            )
            break
          }
        }
      },
    },
  )
  // Exposed for Phase 5's global SSE connection indicator.
  const pm2Query = useQuery({
    queryKey: ['pm2-processes'],
    queryFn: ({ signal }) => api<Pm2Process[]>('/api/pm2/processes', { signal }),
    // 按面板启用：只在 pm2 tab 激活时才拉，避免进入页面时所有面板的
    // 列表接口被同时触发。WebSocket 始终连接，snapshot 仍会兜底写入
    // cache，但首次打开非 pm2 tab 时不再产生这次请求。
    enabled: isAuthenticated && activePanel === 'pm2',
  })
  // Replace prior 3s polling with Pm2 SSE. Snapshot covers the cache (also
  // handles fresh logins / reconnects), delta merges per the kind discriminator.
  useRealtimeTopic<Pm2Process[]>(
    'pm2_processes',
    {
      snapshot: (data) => {
        queryClient.setQueryData<Pm2Process[]>(['pm2-processes'], data)
      },
      delta: (raw) => {
        if (typeof raw !== 'object' || raw === null) return
        queryClient.setQueryData<Pm2Process[]>(['pm2-processes'], (prev) => {
          const prevList = prev ?? []
          const record = raw as { kind?: unknown } & Pm2Process & { id?: unknown }
          switch (record.kind) {
            case 'added':
              return [...prevList, record as unknown as Pm2Process]
            case 'updated':
              return prevList.map((p) => (p.id === record.id ? (record as unknown as Pm2Process) : p))
            case 'removed': {
              const removedId = record.id
              return prevList.filter((p) => p.id !== removedId)
            }
            default:
              return prevList
          }
        })
      },
    },
  )
  // 端口 + 动态域名：realtime `ports` topic 直接喂进模块级 portsStore，
  // 卡片通过 usePortsForTarget 只读取用。不走 React Query（帧高频、按目标切片，
  // 与 action/pm2 缓存无从属关系）。
  useRealtimeTopic<PortsEvent[]>(
    'ports',
    {
      snapshot: (data) => portsStore.applySnapshot(data),
      delta: (raw) => {
        if (typeof raw !== 'object' || raw === null) return
        portsStore.applyDelta(raw as PortsEvent)
      },
    },
  )
  const settingsQuery = useQuery({
    queryKey: ['settings'],
    queryFn: ({ signal }) => api<AppSettings>('/api/settings', { signal }),
    // 始终启用：terminal_log_lines 等设置在 actions/pm2/term-grid 面板
    // 都会用到，且此接口轻量；切到任意面板都需要它的最新值。
    enabled: isAuthenticated,
  })
  const terminalLogLines = Math.max(
    1,
    settingsQuery.data?.terminal_log_lines ?? defaultTerminalLogLines,
  )
  const termGridLinksQuery = useQuery({
    queryKey: ['term-grid-links'],
    queryFn: ({ signal }) => api<TermGridLink[]>('/api/term-grid/links', { signal }),
    // 按面板启用：只有进入 term-grid tab 才拉取链接列表。
    enabled: isAuthenticated && activePanel.startsWith('term-grid:'),
  })
  // term-grid tab 启用；只拉当前 link 的 actions（不再一次性拉所有
  // 链接的 actions）。`all` scope 用于删除/取消链接后兜底重拉。
  const termGridActionsQuery = useQuery({
    queryKey: termGridActionsQueryKey(activeTermGridLinkId),
    queryFn: ({ signal }) => {
      const linkId = activeTermGridLinkId
      const query = linkId ? `?link_id=${encodeURIComponent(linkId)}` : ''
      return api<ActionDefinition[]>(`/api/term-grid/actions${query}`, { signal })
    },
    enabled: isAuthenticated && activePanel.startsWith('term-grid:') && activeTermGridLinkId !== null,
  })
  // Replace prior 3s polling with TermGrid SSE. Snapshot covers the cache on
  // connect/reconnect; delta events are filtered to ActionsSnapshot payloads
  // (which we currently treat as a full re-merge, since external `.tg` edits
  // can change ids / order).
  // actions 或 term-grid 面板才需要 autoStart 设置；其它面板不拉。
  const autoStartQuery = useQuery({
    queryKey: ['auto-start'],
    queryFn: ({ signal }) =>
      api<AutoStartEntry[]>('/api/auto-start', { signal }),
    enabled:
      isAuthenticated &&
      (activePanel === 'actions' || activePanel.startsWith('term-grid:')),
  })
  const autoStartEntries = autoStartQuery.data ?? []
  const autoStartSet = useMemo(() => {
    const s = new Set<string>()
    for (const entry of autoStartEntries) {
      if (entry.enabled) s.add(`${entry.target_kind}:${entry.target_id}`)
    }
    return s
  }, [autoStartEntries])
  useRealtimeTopic<ActionDefinition[]>(
    'term_grid_actions',
    {
      snapshot: (data) => {
        // snapshot 是全量：写到 all-scope 备份（不再用单一的
        // `term-grid-actions` cache）。每个 link 的 cache 在面板切换到该
        // link 时由 /api/term-grid/actions?link_id= 单链接拉取填充。
        queryClient.setQueryData<ActionDefinition[]>(
          termGridActionsQueryKey(null),
          data,
        )
      },
      delta: (raw) => {
        if (typeof raw !== 'object' || raw === null) return
        const record = raw as { kind?: unknown; link_id?: unknown; actions?: unknown }
        if (record.kind === 'actions_snapshot' && Array.isArray(record.actions)) {
          const linkId = record.link_id as string
          // 全量备份 + 单链接 cache 都更新，保持一致。
          queryClient.setQueryData<ActionDefinition[]>(
            termGridActionsQueryKey(null),
            (prev) => {
              const prevList = prev ?? []
              const next = (record.actions as ActionDefinition[]).filter(
                (a) => a.id.startsWith(`term-grid:${linkId}:`),
              )
              const others = prevList.filter((a) => !a.id.startsWith(`term-grid:${linkId}:`))
              return [...others, ...next]
            },
          )
          queryClient.setQueryData<ActionDefinition[]>(
            termGridActionsQueryKey(linkId),
            () => (record.actions as ActionDefinition[]).filter((a) => a.id.startsWith(`term-grid:${linkId}:`)),
          )
        } else if (record.kind === 'link_added' || record.kind === 'link_removed') {
          void queryClient.invalidateQueries({ queryKey: ['term-grid-links'] })
          void queryClient.invalidateQueries({ queryKey: ['term-grid-actions'] })
        }
      },
    },
  )
  const probeEventsQuery = useQuery({
    queryKey: ['probe-events'],
    // First page uses the backend default page size so the initial render shows
    // the same volume as a cold load (matches the documented `?limit=100`).
    queryFn: ({ signal }) =>
      api<ProbeEvent[]>(`/api/probe/events?limit=${probePageSize}&offset=0`, { signal }),
    // 按面板启用：只在 probe tab 激活时才拉。打开非 probe tab 时不会触发
    // 这次请求；切到 probe tab 时按需启动。
    enabled: isAuthenticated && activePanel === 'probe',
  })
  // Pagination state for the infinite-scroll list. The first page lives in the
  // React Query cache above; subsequent pages are appended here as they arrive.
  // The list is client-side filtered, so filter changes don't reset the
  // accumulated history — they just re-derive `visibleProbeEvents`.
  const [probeExtraPages, setProbeExtraPages] = useState<ProbeEvent[][]>([])
  const [probeLoadingMore, setProbeLoadingMore] = useState(false)
  const [probeLoadMoreError, setProbeLoadMoreError] = useState(false)
  const probeLoadingMoreRef = useRef(false)
  const actionHistoryQuery = useQuery({
    queryKey: ['runs', historyAction?.id],
    queryFn: ({ signal }) =>
      api<ActionHistoryRecord[]>(`/api/runs?command_id=${encodeURIComponent(historyAction?.id ?? '')}&limit=100&log_lines=${terminalLogLines}`, { signal }),
    enabled: isAuthenticated && historyAction !== null,
  })
  // Replace prior 2s polling with the runs-history SSE. The snapshot is
  // scoped to the selected action, so the client does not need to filter all
  // historical runs on every reconnect. Delta is an Added record; we keep
  // matching the selected action in the cache.
  useRealtimeTopic<ActionHistoryRecord[]>(
    'runs',
    {
      snapshot: (data) => {
        if (historyAction) {
          const filtered = data.filter((r) => r.command_id === historyAction.id)
          queryClient.setQueryData<ActionHistoryRecord[]>(
            ['runs', historyAction.id],
            filtered,
          )
        }
      },
      delta: (raw) => {
        if (typeof raw !== 'object' || raw === null) return
        const record = raw as { kind?: unknown } & Partial<ActionHistoryRecord>
        if (record.kind !== 'added') return
        if (!historyAction || record.command_id !== historyAction.id) return
        queryClient.setQueryData<ActionHistoryRecord[]>(
          ['runs', historyAction.id],
          (prev) => {
            const prevList = prev ?? []
            const id = record.id
            if (!id || prevList.some((r) => r.id === id)) return prevList
            return [record as ActionHistoryRecord, ...prevList].slice(0, 200)
          },
        )
      },
    },
    isAuthenticated && historyAction !== null,
  )
  // 仅当前面板所需的 runs：actions tab 时按当前选中分组过滤；term-grid
  // tab 时按当前 link 过滤。WebSocket 仍持续推全量作为兜底。
  // （runsScopeIds/runsQuery 在 selectedGroups 之后定义）
  const actions = actionsQuery.data ?? emptyActions
  // `runs` 在 selectedGroups 之后的 runsQuery 声明旁定义。
  const pm2Processes = pm2Query.data ?? emptyPm2Processes
  const termGridLinks = termGridLinksQuery.data ?? emptyTermGridLinks
  const termGridActions = termGridActionsQuery.data ?? emptyTermGridActions
  const handleAutoStartSaved = useCallback(
    (next: {
      entries: { target_kind: 'action' | 'term_grid'; target_id: string; enabled: boolean }[]
      runNowIds: string[]
    }) => {
      // 仅刷新 autoStartQuery 即可；autoStartSet 会随 query 重新计算。
      void queryClient.invalidateQueries({ queryKey: ['auto-start'] })
      void queryClient.invalidateQueries({ queryKey: allRunsQueryKey().slice(0, 1) })
      // 「立刻启动」返回的 runNowIds 包含实际触发本次 run 的 action / cell。
      // 服务端通过 SSE 推送 `created` 帧会自然补一条权威记录，但推送要等一
      // 个网络往返 + 反序列化，ActionCard 在这段空窗里仍会显示旧状态（已停
      // 止 / 未运行）。这里用乐观插入把对应 ActionDefinition 在 cache 里
      // 提前置成 running 占位，等真实帧到达时由 appendCreatedRunToCache 自
      // 动覆盖。
      const actionsById = new Map<string, ActionDefinition>()
      for (const a of actions) actionsById.set(a.id, a)
      for (const a of termGridActions) actionsById.set(a.id, a)
      for (const id of next.runNowIds ?? []) {
        const target = actionsById.get(id)
        if (!target) continue
        insertOptimisticRunningRun(queryClient, target)
      }
      showToast('success', t('autoStart.saved'))
      void next
    },
    [queryClient, t, actions, termGridActions],
  )

  // Merge first page + accumulated extra pages, dedupe by id so re-fetches
  // and SSE pushes never produce duplicates in the rendered list.
  const probeEvents = useMemo(() => {
    const first = probeEventsQuery.data ?? []
    const seen = new Set<string>()
    const out: ProbeEvent[] = []
    for (const event of first) {
      if (!seen.has(event.id)) {
        seen.add(event.id)
        out.push(event)
      }
    }
    for (const page of probeExtraPages) {
      for (const event of page) {
        if (!seen.has(event.id)) {
          seen.add(event.id)
          out.push(event)
        }
      }
    }
    return out
  }, [probeEventsQuery.data, probeExtraPages])

  // A page is considered "the last" only when the backend returned fewer rows
  // than the requested limit — meaning there is nothing more to fetch.
  const probeHasMore = useMemo(() => {
    const first = probeEventsQuery.data
    if (first === undefined) return false
    if (probeExtraPages.length === 0) {
      return first.length >= probePageSize
    }
    const last = probeExtraPages[probeExtraPages.length - 1]
    return last.length >= probePageSize
  }, [probeEventsQuery.data, probeExtraPages])

  const loadMoreProbeEvents = useCallback(async () => {
    if (probeLoadingMoreRef.current) return
    if (!probeHasMore) return
    if (!isAuthenticated) return
    probeLoadingMoreRef.current = true
    setProbeLoadingMore(true)
    setProbeLoadMoreError(false)
    try {
      // Offset must include everything already loaded so we don't refetch the
      // first page when the user has scrolled past it.
      const alreadyLoaded =
        (probeEventsQuery.data?.length ?? 0) +
        probeExtraPages.reduce((sum, page) => sum + page.length, 0)
      const nextOffset = alreadyLoaded
      const data = await api<ProbeEvent[]>(
        `/api/probe/events?limit=${probePageSize}&offset=${nextOffset}`,
      )
      setProbeExtraPages((prev) => [...prev, data])
    } catch (error) {
      setProbeLoadMoreError(true)
    } finally {
      setProbeLoadingMore(false)
      probeLoadingMoreRef.current = false
    }
  }, [
    isAuthenticated,
    probeEventsQuery.data,
    probeExtraPages,
    probeHasMore,
  ])
  const probeRetentionDays = settingsQuery.data?.probe_retention_days ?? 14
  const currentModule = moduleForActivePanel(activePanel)
  const activeTermGridLink = termGridLinks.find((link) => link.id === activeTermGridLinkId) ?? null
  const activeTermGridActions = activeTermGridLinkId
    ? termGridActions.filter((action) => action.id.startsWith(`term-grid:${activeTermGridLinkId}:`))
    : emptyTermGridActions
  const groups = useMemo(() => {
    const names = Array.from(new Set(actions.map((action) => groupName(action.group)))).sort()
    return names.length ? names : ['default']
  }, [actions])
  // 空分组（尚无命令）不会产生 action，筛选 chip 需合并分组列表；
  // 与 useTermGridGroups 共用同一 query key，写操作后随缓存立即刷新。
  const termGridGroupsQuery = useQuery({
    queryKey: termGridGroupsKey(activeTermGridLinkId),
    queryFn: ({ signal }) => listTermGridGroups(activeTermGridLinkId as string, signal),
    enabled: isAuthenticated && activeTermGridLinkId !== null && activePanel.startsWith('term-grid:'),
  })
  const termGridGroups = useMemo(() => {
    const names = new Set(activeTermGridActions.map((action) => groupName(action.group)))
    for (const g of termGridGroupsQuery.data ?? []) {
      names.add(groupFilterName(g))
    }
    const sorted = Array.from(names).sort()
    return sorted.length ? sorted : ['default']
  }, [activeTermGridActions, termGridGroupsQuery.data])
  const [filterCache, setFilterCache] = useState<FilterCache>(() => loadFilterCache())

  useEffect(() => {
    saveFilterCache(filterCache)
  }, [filterCache])

  const actionsFilter = useMemo(
    () => getCachedFilters(filterCache, 'actions', ''),
    [filterCache],
  )
  const actionsSelectedGroups = actionsFilter.groups
  const actionsSelectedStatuses = actionsFilter.statuses as ActionStatusFilter[]

  const pm2Filter = useMemo(
    () => getCachedFilters(filterCache, 'pm2', ''),
    [filterCache],
  )
  const selectedPm2Namespaces = pm2Filter.groups
  const selectedPm2Statuses = pm2Filter.statuses

  const activeTermGridFileKey = activeTermGridLink?.path || activeTermGridLinkId || ''
  const termGridFilter = useMemo(
    () => getCachedFilters(filterCache, 'termgrid', activeTermGridFileKey, activeTermGridLinkId ?? undefined),
    [filterCache, activeTermGridFileKey, activeTermGridLinkId],
  )
  const currentTermGridSelectedGroups = termGridFilter.groups
  const currentTermGridSelectedStatuses = termGridFilter.statuses as ActionStatusFilter[]

  // 仅当前面板所需的 runs：actions tab 时按当前快捷指令选中分组过滤；term-grid
  // tab 时按当前 link 过滤。WebSocket 仍持续推全量作为兜底。
  // - runsScopeIds 派生出当前面板"应包含哪些 command_id"，排序后作
  //   为 queryKey 的一部分；scope / 选中分组 / link 内 actions 列表任一
  //   变化都会触发 refetch，符合"按分组 / link 拉取"的语义。
  // - 首次进入 term-grid 时，termGridActionsQuery 还没返回，ids 为空；
  //   用 enabled 阻止空查询，请求暂不发，等 actions 数据到位。
  const deferredActionsSelectedGroups = useDeferredValue(actionsSelectedGroups)
  const runsScopeIds = useMemo<string[]>(() => {
    if (runsScope === 'actions') {
      // 选中分组为空 -> "全部分组" -> 拉所有 actions 的 id；
      // 选中具体分组 -> 仅传这些分组的 action id。
      if (deferredActionsSelectedGroups.length === 0) return actions.map((a) => a.id)
      return actions
        .filter((action) => deferredActionsSelectedGroups.includes(groupName(action.group)))
        .map((a) => a.id)
    }
    if (runsScope.startsWith('term-grid:')) {
      return (termGridActionsQuery.data ?? []).map((a) => a.id)
    }
    return []
  }, [runsScope, deferredActionsSelectedGroups, actions, termGridActionsQuery.data])
  const runsQueryKeyValue = useMemo(
    () => [...runsQueryKey(runsScope), ...runsScopeIds.slice().sort()],
    [runsScope, runsScopeIds],
  )
  const runsQuery = useQuery({
    queryKey: runsQueryKeyValue,
    queryFn: ({ signal }) => {
      const params = new URLSearchParams()
      params.set('include_logs', 'summary')
      for (const id of runsScopeIds) {
        if (id) params.append('command_id', id)
      }
      return api<ActionRun[]>(`/api/action-runs?${params.toString()}`, { signal })
    },
    enabled:
      isAuthenticated &&
      (activePanel === 'actions' || activePanel.startsWith('term-grid:')) &&
      runsScopeIds.length > 0,
  })
  const runs = runsQuery.data ?? emptyRuns

  // 切到 actions / term-grid:* 面板时,对当前 scope 下所有"cache 中 status=running"
  // 的 run 重新拉一次 /api/action-runs/:id,确保 ActionCard 拿到最新的 uptime_secs。
  //
  // 触发场景:
  // - 用户切到 pm2 / probe 等不需要 ActionCard 的面板 → 待一会儿 →
  //   切回 actions / term-grid:* 面板。
  // - 子进程在切走期间没有产生新 stdout/stderr,WS 也不会推送 log 帧,
  //   cache 中的 run.uptime_secs 一直是切走前的旧值;ActionCard 重新挂载
  //   后 baseUptime 是旧值,本地 setInterval 只能从旧值起跳,显示就比真实
  //   时间慢几秒甚至几分钟。
  //
  // 排除场景:
  // - 首次挂载(activePanel 初值是 'actions',但 useRef.current 是 null,
  //   不触发),让首次数据流仍走 runsQuery 自己的 fetch 路径;
  // - 从 term-grid:linkA 切到 term-grid:linkB(activePanel 字符串变化,会触发,
  //   此时需要刷新新 link 下的 running run)。
  const prevPanelForRefreshRef = useRef<ActivePanel | null>(null)
  useEffect(() => {
    const panel = activePanel
    const prev = prevPanelForRefreshRef.current
    prevPanelForRefreshRef.current = panel
    if (prev === null) return // 首次挂载
    if (panel === prev) return // 同一面板(useEffect 自身不触发,但保险)
    const needsRefresh = panel === 'actions' || panel.startsWith('term-grid:')
    if (!needsRefresh) return
    // 从当前 React Query cache 中读取 running run 列表;不在 effect 里用 `runs`
    // 作依赖,因为我们只需要"切换那一刻"的快照,后续 runs 变化不应再触发刷新
    // (那会陷入每条 WS log 都 refetch 的循环)。
    const cachedRuns =
      queryClient.getQueryData<ActionRun[]>(runsQueryKeyValue) ?? []
    const runningRunIds = cachedRuns
      .filter((run) => run.status === 'running')
      .map((run) => run.id)
    if (runningRunIds.length === 0) return
    let cancelled = false
    void (async () => {
      const results = await Promise.allSettled(
        runningRunIds.map((id) =>
          api<ActionRun>(`/api/action-runs/${encodeURIComponent(id)}?include_logs=none`),
        ),
      )
      if (cancelled) return
      for (const result of results) {
        if (result.status !== 'fulfilled') continue
        upsertRunByIdInCache(queryClient, result.value, [runsQueryKeyValue])
      }
    })()
    return () => {
      cancelled = true
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- 仅在 activePanel
    // 字符串变化时触发;queryClient / runsQueryKeyValue 是稳定引用,忽略即可。
  }, [activePanel, queryClient, runsQueryKeyValue])
  const [selectedRunId, setSelectedRunId] = useState<string | null>(null)
  const [selectedActionId, setSelectedActionId] = useState<string | null>(null)
  const [editingAction, setEditingAction] = useState<ActionDefinition | null>(null)
  const [viewingAction, setViewingAction] = useState<ActionDefinition | null>(null)
  const [deletingAction, setDeletingAction] = useState<ActionDefinition | null>(null)
  const [creatingPm2, setCreatingPm2] = useState(false)
  const [linkingTermGrid, setLinkingTermGrid] = useState(false)
  const [deletingTermGridLink, setDeletingTermGridLink] = useState<TermGridLink | null>(null)
  const [deletingPm2, setDeletingPm2] = useState<Pm2Process | null>(null)
  const [expandedPm2Process, setExpandedPm2Process] = useState<Pm2Process | null>(null)
  const [pm2LogsByProcess, setPm2LogsByProcess] = useState<Record<number, Pm2LogEvent[]>>({})
  const [pm2Form, setPm2Form] = useState<Pm2FormState>(emptyPm2Form)
  const [termGridLinkForm, setTermGridLinkForm] = useState<TermGridLinkFormState>(emptyTermGridLinkForm)
  const [selectedProbeApps, setSelectedProbeApps] = useState<string[]>([])
  const [selectedProbeLevels, setSelectedProbeLevels] = useState<string[]>([])
  const [selectedProbeEventId, setSelectedProbeEventId] = useState<string | null>(null)
  const [expandedRunId, setExpandedRunId] = useState<string | null>(null)
  // 记录当前放大窗口对应的 action_id，便于 runMutation/restartMutation
  // onSuccess 里直接比对，不依赖 closure 里 runs 的新鲜度
  const expandedActionIdRef = useRef<string | null>(null)
  const [settingsOpen, setSettingsOpen] = useState(false)
  const [skillsOpen, setSkillsOpen] = useState(false)
  const [toolsIntegrationOpen, setToolsIntegrationOpen] = useState(false)
  const [terminalLogLinesInput, setTerminalLogLinesInput] = useState('100')
  const [terminalLogBytesPerLineInput, setTerminalLogBytesPerLineInput] = useState('65536')
  const [terminalLogBytesPerRunInput, setTerminalLogBytesPerRunInput] = useState('1048576')
  const [terminalLogListLinesInput, setTerminalLogListLinesInput] = useState('100')
  const [probeRetentionDaysInput, setProbeRetentionDaysInput] = useState('14')
  const [runsRetentionDaysInput, setRunsRetentionDaysInput] = useState('7')
  const [pm2PollIntervalSecsInput, setPm2PollIntervalSecsInput] = useState('30')
  const [termGridPollIntervalSecsInput, setTermGridPollIntervalSecsInput] = useState('10')
  const [autoStartDelaySecsInput, setAutoStartDelaySecsInput] = useState('3')
  const [ltHostInput, setLtHostInput] = useState('')
  const [ltDomainSuffixInput, setLtDomainSuffixInput] = useState('')
  const [portProbeIntervalSecsInput, setPortProbeIntervalSecsInput] = useState('5')
  const [languageInput, setLanguageInput] = useState<Language>(language)
  const [settingsError, setSettingsError] = useState<string | null>(null)
  const [form, setForm] = useState<ActionFormState>(emptyForm)
  const [error, setError] = useState<string | null>(null)
  const [searchQuery, setSearchQuery] = useState('')
  const [toasts, setToasts] = useState<ToastMessage[]>([])
  // toast 全部经由 lib/toast 的全局 bus 派发/订阅. 这样任意深层子组件
  // (AgentSettingsDialog 等)可以直接 pushToast,不必把 setToasts / showToast
  // 一路 props 下传. App 的 <ToastStack toasts={toasts} /> 仍然由这里渲染.
  useEffect(() => subscribeToToasts(setToasts), [])

  function savePanelScrollPosition(panel: ActivePanel, scrollTop = window.scrollY) {
    panelScrollPositions.current[panel] = scrollTop
    localStorage.setItem(panelScrollPositionsStorageKey, JSON.stringify(panelScrollPositions.current))
  }

  function selectPanel(panel: ActivePanel) {
    if (panel === activePanel) return
    savePanelScrollPosition(activePanel)
    pendingScrollRestore.current = panel
    setActivePanel(panel)
  }

  const lastTermGridId = useRef<string | null>(
    termGridLinkId(activePanel) ||
      (typeof window !== 'undefined' ? localStorage.getItem(lastTermGridIdStorageKey) : null),
  )

  useEffect(() => {
    const id = termGridLinkId(activePanel)
    if (id) {
      lastTermGridId.current = id
      localStorage.setItem(lastTermGridIdStorageKey, id)
    }
  }, [activePanel])

  function selectTermGridModule() {
    selectPanel(resolveTermGridPanel(lastTermGridId.current, termGridLinks))
  }

  /**
   * 「内网穿透」自动创建记录标题旁的跳转图标：先用一次性请求（不复用按 tab
   * 才启用的 query）确认目标还存在，再切换到对应面板并短暂高亮目标卡片。
   * 找不到目标（action / term-grid link / cell / pm2 进程已被删除）时只
   * toast 提示，不跳转——避免把用户带到一个找不到东西的空面板。
   */
  async function jumpToLinkedRecord(source: 'action' | 'pm2', targetId: string) {
    const isTermGridAction = source === 'action' && targetId.startsWith('term-grid:')
    const linkId = isTermGridAction ? targetId.split(':')[1] ?? '' : null
    const panel: ActivePanel = source === 'pm2' ? 'pm2' : isTermGridAction ? `term-grid:${linkId}` : 'actions'
    try {
      let found: boolean
      if (source === 'pm2') {
        const procs = await api<Pm2Process[]>('/api/pm2/processes')
        found = procs.some((proc) => proc.name === targetId)
      } else if (isTermGridAction) {
        const query = linkId ? `?link_id=${encodeURIComponent(linkId)}` : ''
        const acts = await api<ActionDefinition[]>(`/api/term-grid/actions${query}`)
        found = acts.some((act) => act.id === targetId)
      } else {
        const acts = await api<ActionDefinition[]>('/api/actions')
        found = acts.some((act) => act.id === targetId)
      }
      if (!found) {
        showToast('error', t('localTools.intranetTunnel.jumpNotFound'))
        return
      }
    } catch {
      showToast('error', t('localTools.intranetTunnel.jumpNotFound'))
      return
    }
    selectPanel(panel)
    setHighlight({ panel, matchId: targetId })
    window.setTimeout(() => {
      setHighlight((current) => (current?.matchId === targetId ? null : current))
    }, 2500)
  }

  useEffect(() => {
    localStorage.setItem(activePanelStorageKey, activePanel)
  }, [activePanel])

  useEffect(() => {
    let frame: number | null = null
    const saveCurrentScrollPosition = () => {
      if (pendingScrollRestore.current === activePanel) return
      if (frame !== null) return
      frame = requestAnimationFrame(() => {
        savePanelScrollPosition(activePanel)
        frame = null
      })
    }
    window.addEventListener('scroll', saveCurrentScrollPosition, { passive: true })
    return () => {
      window.removeEventListener('scroll', saveCurrentScrollPosition)
      if (frame !== null) cancelAnimationFrame(frame)
      if (pendingScrollRestore.current !== activePanel) savePanelScrollPosition(activePanel)
    }
  }, [activePanel])

  useLayoutEffect(() => {
    if (authQuery.isLoading || (authQuery.data?.enabled && !isAuthenticated)) return
    if (pendingScrollRestore.current !== activePanel) return
    // 有跳转高亮指向当前面板时，把滚动权交给对应 Panel 的高亮 effect
    // （scrollIntoView 到具体卡片），这里不再抢着把 scroll 恢复到上次保存
    // 的位置，否则这个 rAF 里的 window.scrollTo 会在高亮滚动之后触发、
    // 把刚滚到的位置又盖掉。
    if (highlight && highlight.panel === activePanel) {
      pendingScrollRestore.current = null
      return
    }

    const panelContentIsLoading = activePanel === 'actions'
      ? actionsQuery.isLoading || runsQuery.isLoading
      : activePanel === 'pm2'
        ? pm2Query.isLoading
        : activePanel === 'probe'
          ? probeEventsQuery.isLoading
          : activePanel === 'agent-provider' || activePanel === 'runner'
            ? false
            : termGridLinksQuery.isLoading || termGridActionsQuery.isLoading
    if (panelContentIsLoading) return

    const frame = requestAnimationFrame(() => {
      window.scrollTo({ top: panelScrollPositions.current[activePanel] ?? 0 })
      pendingScrollRestore.current = null
    })
    return () => cancelAnimationFrame(frame)
  }, [
    activePanel,
    authQuery.isLoading,
    isAuthenticated,
    actionsQuery.isLoading,
    runsQuery.isLoading,
    pm2Query.isLoading,
    probeEventsQuery.isLoading,
    termGridLinksQuery.isLoading,
    termGridActionsQuery.isLoading,
    highlight,
  ])

  useEffect(() => {
    if (!termGridLinksQuery.isSuccess || !activePanel.startsWith('term-grid:')) return
    const currentId = termGridLinkId(activePanel)
    if (currentId && termGridLinks.some((link) => link.id === currentId)) return
    const next = resolveTermGridPanel(lastTermGridId.current, termGridLinks)
    if (next !== activePanel) selectPanel(next)
  }, [activePanel, termGridLinks, termGridLinksQuery.isSuccess])

  function showToast(tone: ToastTone, message: string) {
    pushToast(tone, message)
  }


  const createMutation = useMutation({
    mutationFn: (payload: ReturnType<typeof actionPayload>) =>
      api<ActionDefinition>('/api/actions', { method: 'POST', body: JSON.stringify(payload) }),
    onSuccess: (action) => {
      setEditingAction(null)
      const nextGroup = groupName(action.group)
      setFilterCache((current) =>
        updateCachedFilters(current, 'actions', '', (prev) => ({
          ...prev,
          groups: prev.groups.length && !prev.groups.includes(nextGroup) ? [...prev.groups, nextGroup] : prev.groups,
        })),
      )
      queryClient.invalidateQueries({ queryKey: actionsQueryKey() })
    },
    onError: (err) => setError(err instanceof Error ? err.message : t('action.createFailed')),
  })

  const updateMutation = useMutation({
    mutationFn: ({ id, payload }: { id: string; payload: ReturnType<typeof actionPayload> }) =>
      api<ActionDefinition>(`/api/actions/${id}`, { method: 'PUT', body: JSON.stringify(payload) }),
    onSuccess: (action) => {
      setEditingAction(null)
      const nextGroup = groupName(action.group)
      setFilterCache((current) =>
        updateCachedFilters(current, 'actions', '', (prev) => ({
          ...prev,
          groups: prev.groups.length && !prev.groups.includes(nextGroup) ? [...prev.groups, nextGroup] : prev.groups,
        })),
      )
      queryClient.invalidateQueries({ queryKey: actionsQueryKey() })
    },
    onError: (err) => setError(err instanceof Error ? err.message : t('action.updateFailed')),
  })

  const deleteMutation = useMutation({
    mutationFn: (id: string) => api(`/api/actions/${id}`, { method: 'DELETE' }),
    onSuccess: () => {
      setDeletingAction(null)
      setSelectedActionId(null)
      setSelectedRunId(null)
      queryClient.invalidateQueries({ queryKey: actionsQueryKey() })
      queryClient.invalidateQueries({ queryKey: allRunsQueryKey().slice(0, 1) })
    },
    onError: (err) => setError(err instanceof Error ? err.message : t('action.deleteFailed')),
  })

  const runMutation = useMutation({
    mutationFn: (id: string) =>
      api<ActionRun>(id.startsWith('term-grid:') ? `/api/term-grid/actions/${id}/run` : `/api/actions/${id}/run`, {
        method: 'POST',
        body: JSON.stringify({}),
      }),
    onSuccess: (run) => {
      setSelectedRunId(run.id)
      setSelectedActionId(run.action_id)
      // 放大窗口如果正显示同一 action 的旧 run，跟随跳到新 run，保证日志流不中断
      setExpandedRunId((current) =>
        current && expandedActionIdRef.current === run.action_id ? run.id : current,
      )
      showToast('success', t('action.runStarted'))
      // server 已返回权威 snapshot（含 logs=[]），立即同步进 cache，不依赖
      // SSE 推 run_started 帧。同时把 runsQuery 的派生 cache 也写一遍，让
      // `runs = runsQuery.data` 这条链路立即 pick up 新 run。
      upsertRunByIdInCache(queryClient, run, [runsQueryKeyValue])
    },
    onError: (err) => {
      const message = errorMessage(err, t('action.runFailed'))
      setError(message)
      showToast('error', message)
    },
  })

  const stopMutation = useMutation({
    mutationFn: (id: string) => api<ActionRun>(`/api/action-runs/${id}/stop`, { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: (snapshot) => {
      showToast('success', t('action.runStopped'))
      // `/stop` 现在会在后端同步等子进程真正退出（或超时）才返回，所以
      // `snapshot.status` 已经是权威结果（多数情况下就是 'stopped'），不要
      // 再在这里强行改写成 'stopping'——那样反而会把 WS 在等待期间已经
      // 推送过来的正确终态盖回去；而该 run 一旦进入终态很快会从内存里被
      // 移除，之后不会再有事件来纠正，UI 就会永久卡在"停止中"，只能刷新
      // 页面才能看到真实状态。点击后的即时"停止中"反馈改由 WS 的
      // `op_stop_requested` 事件负责（该事件现在会在这次请求返回之前就
      // 先行推送）。
      // 之前这里还有一次「兜底」invalidateQueries(['action-runs'])，等子进程
      // 真正终结后重拉一次确保 status 字段被权威值覆盖。但这个 invalidate 几
      // 乎是与本次 stop 点击同时触发的（onSuccess 里同步调用，不等 WS）,
      // 列表接口默认 include_logs=none, 重拉结果会把 `snapshot` 刚写进 cache
      // 的完整 logs（上面这次 stop 请求的响应本身就是 LogInclusion::Full）
      // 整体替换成 undefined —— 这正是"点了停止、日志立刻被清空"的直接
      // 触发点。真正的终态 status 会由 WS 的 'status' 事件另行合并进
      // cache（见上面 useRealtimeTopic 的 delta 处理），不需要在这里再
      // 重拉一次整张列表。
      upsertRunByIdInCache(queryClient, snapshot, [runsQueryKeyValue])
    },
    onError: (err) => {
      const message = errorMessage(err, t('action.stopFailed'))
      setError(message)
      showToast('error', message)
    },
  })

  const restartMutation = useMutation({
    mutationFn: (id: string) => api<ActionRun>(`/api/action-runs/${id}/restart`, { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: (run, oldRunId) => {
      setSelectedRunId(run.id)
      setSelectedActionId(run.action_id)
      // 放大窗口如果正显示被重启的旧 run，跟随跳到新 run，避免新日志看不到
      setExpandedRunId((current) => (current === oldRunId ? run.id : current))
      showToast('success', t('action.runRestarted'))
      // server 已返回新 run 的 snapshot，立即同步进 cache + 当前面板 cache，
      // 不依赖 SSE 推 run_started 帧。
      upsertRunByIdInCache(queryClient, run, [runsQueryKeyValue])
    },
    onError: (err) => {
      const message = errorMessage(err, t('action.restartFailed'))
      setError(message)
      showToast('error', message)
    },
  })

  const clearLogsMutation = useMutation({
    mutationFn: (id: string) => api<ActionRun>(`/api/action-runs/${id}/clear-logs`, { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: (snapshot, runId) => {
      showToast('success', t('action.logsCleared'))
      // server snapshot 携带 logs=[]，写入 ACTION_RUNS_QUERY_KEY / 当前面板
      // 的派生 cache 即可立刻把面板上的日志清空。server 同时也会广播
      // op_logs_cleared 给所有 tab，让其它打开同一页面的用户也立即看到清空。
      if (snapshot.logs !== undefined) {
        const clearedLogs = snapshot.logs as ActionRunEvent[]
        // logsClearedAt 自增，见 'op_logs_cleared' WS 分支同款注释：终态 run
        // 的 logs 缓存可能早已是 [], 仅靠 logs.length 无法让 ActionCard 侦测
        // 到这次点击确实清空了历史, 必须给一个单调递增的显式信号。
        const applyClear = (prev: ActionRun[] | undefined): ActionRun[] =>
          (prev ?? []).map((run) =>
            run.id === runId
              ? { ...run, logs: clearedLogs, logsClearedAt: (run.logsClearedAt ?? 0) + 1 }
              : run,
          )
        queryClient.setQueryData<ActionRun[]>(ACTION_RUNS_QUERY_KEY, applyClear)
        queryClient.setQueryData<ActionRun[]>(runsQueryKeyValue, applyClear)
      }
    },
    onError: (err) => {
      const message = errorMessage(err, t('action.clearLogsFailed'))
      setError(message)
      showToast('error', message)
    },
  })

  const createPm2Mutation = useMutation({
    mutationFn: (payload: ReturnType<typeof pm2Payload>) =>
      api('/api/pm2/processes', { method: 'POST', body: JSON.stringify(payload) }),
    onSuccess: (_, payload) => {
      setCreatingPm2(false)
      setPm2Form(emptyPm2Form)
      const namespace = payload.namespace
      if (namespace) {
        setFilterCache((current) =>
          updateCachedFilters(current, 'pm2', '', (prev) => ({
            ...prev,
            groups: prev.groups.length && !prev.groups.includes(namespace) ? [...prev.groups, namespace] : prev.groups,
          })),
        )
      }
      queryClient.invalidateQueries({ queryKey: ['pm2-processes'] })
    },
    onError: (err) => setError(err instanceof Error ? err.message : t('pm2.createFailed')),
  })

  const linkTermGridMutation = useMutation({
    mutationFn: (payload: TermGridLinkFormState) =>
      api<TermGridLink>('/api/term-grid/links', { method: 'POST', body: JSON.stringify(payload) }),
    onSuccess: (link) => {
      setLinkingTermGrid(false)
      setTermGridLinkForm(emptyTermGridLinkForm)
      selectPanel(`term-grid:${link.id}`)
      queryClient.invalidateQueries({ queryKey: ['term-grid-links'] })
      queryClient.invalidateQueries({ queryKey: ['term-grid-actions'] })
    },
    onError: (err) => setError(err instanceof Error ? err.message : t('termGrid.linkFailed')),
  })

  const deleteTermGridLinkMutation = useMutation({
    mutationFn: (id: string) => api(`/api/term-grid/links/${id}`, { method: 'DELETE' }),
    onSuccess: (_, deletedId) => {
      setDeletingTermGridLink(null)
      setFilterCache((current) => removeTermGridFromCache(current, deletedId, deletingTermGridLink?.path))
      queryClient.invalidateQueries({ queryKey: ['term-grid-links'] })
      queryClient.invalidateQueries({ queryKey: ['term-grid-actions'] })
      queryClient.invalidateQueries({ queryKey: allRunsQueryKey().slice(0, 1) })
      showToast('success', t('termGrid.unlinkSuccess'))
    },
    onError: (err) => {
      const message = errorMessage(err, t('termGrid.unlinkFailed'))
      setError(message)
      showToast('error', message)
    },
  })

  const pm2ActionMutation = useMutation({
    mutationFn: ({ id, action }: { id: number; action: 'start' | 'stop' | 'restart' | 'reload' }) =>
      api(`/api/pm2/processes/${id}/${action}`, { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: (_, variables) => {
      showToast('success', t(`pm2.${variables.action === 'start' ? 'started' : variables.action === 'stop' ? 'stopped' : variables.action === 'restart' ? 'restarted' : 'reloaded'}`))
      queryClient.invalidateQueries({ queryKey: ['pm2-processes'] })
    },
    onError: (err) => {
      const message = errorMessage(err, t('pm2.actionFailed'))
      setError(message)
      showToast('error', message)
    },
  })

  const deletePm2Mutation = useMutation({
    mutationFn: (id: number) => api(`/api/pm2/processes/${id}`, { method: 'DELETE' }),
    onSuccess: () => {
      setDeletingPm2(null)
      queryClient.invalidateQueries({ queryKey: ['pm2-processes'] })
    },
    onError: (err) => setError(err instanceof Error ? err.message : t('pm2.deleteFailed')),
  })

  const flushPm2Mutation = useMutation({
    mutationFn: () => api('/api/pm2/logs/flush', { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: () => {
      setPm2LogsByProcess({})
      showToast('success', t('pm2.logsFlushed'))
      queryClient.invalidateQueries({ queryKey: ['pm2-processes'] })
    },
    onError: (err) => {
      const message = errorMessage(err, t('pm2.flushFailed'))
      setError(message)
      showToast('error', message)
    },
  })

  const flushPm2ProcessLogsMutation = useMutation({
    mutationFn: (id: number) => api(`/api/pm2/processes/${id}/logs/flush`, { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: (_, id) => {
      setPm2LogsByProcess((current) => ({ ...current, [id]: [] }))
      showToast('success', t('pm2.processLogsFlushed'))
      queryClient.invalidateQueries({ queryKey: ['pm2-processes'] })
    },
    onError: (err) => {
      const message = errorMessage(err, t('pm2.flushFailed'))
      setError(message)
      showToast('error', message)
    },
  })

  const savePm2Mutation = useMutation({
    mutationFn: () => api('/api/pm2/save', { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: () => {
      showToast('success', t('pm2.stateSaved'))
      queryClient.invalidateQueries({ queryKey: ['pm2-processes'] })
    },
    onError: (err) => {
      const message = errorMessage(err, t('pm2.saveFailed'))
      setError(message)
      showToast('error', message)
    },
  })

  const updateSettingsMutation = useMutation({
    mutationFn: ({
      terminalLogLines,
      terminalLogBytesPerLine,
      terminalLogBytesPerRun,
      terminalLogListLines,
      probeRetentionDays,
      runsRetentionDays,
      pm2PollIntervalSecs,
      termGridPollIntervalSecs,
      autoStartDelaySecs,
      ltHost,
      ltDomainSuffix,
      portProbeIntervalSecs,
    }: {
      terminalLogLines: number
      terminalLogBytesPerLine: number
      terminalLogBytesPerRun: number
      terminalLogListLines: number
      probeRetentionDays: number
      runsRetentionDays: number
      pm2PollIntervalSecs: number
      termGridPollIntervalSecs: number
      autoStartDelaySecs: number
      ltHost: string
      ltDomainSuffix: string
      portProbeIntervalSecs: number
      language: Language
    }) =>
      api<AppSettings>('/api/settings', {
        method: 'PUT',
        body: JSON.stringify({
          terminal_log_lines: terminalLogLines,
          terminal_log_bytes_per_line: terminalLogBytesPerLine,
          terminal_log_bytes_per_run: terminalLogBytesPerRun,
          terminal_log_list_lines: terminalLogListLines,
          probe_retention_days: probeRetentionDays,
          runs_retention_days: runsRetentionDays,
          pm2_poll_interval_secs: pm2PollIntervalSecs,
          term_grid_poll_interval_secs: termGridPollIntervalSecs,
          auto_start_delay_secs: autoStartDelaySecs,
          lt_host: ltHost,
          lt_domain_suffix: ltDomainSuffix,
          port_probe_interval_secs: portProbeIntervalSecs,
        }),
      }),
    onSuccess: (settings, values) => {
      queryClient.setQueryData(['settings'], settings)
      setLanguage(values.language)
      setSettingsOpen(false)
      setSettingsError(null)
      showToast('success', translate(values.language, 'settings.saved'))
    },
    onError: (err) => setSettingsError(errorMessage(err, t('settings.saveFailed'))),
  })

  function latestRun(actionId: string) {
    // 优先使用当前面板的 runs（已按 scope 过滤），命中即返回；
    // 未命中则回退到 all-scope 全量缓存——保证切到其它面板后，
    // 右上角徽标仍能反映该 action 的最新运行状态（SSE 维护全量）。
    const local = runs
      .filter((run) => run.action_id === actionId)
      .sort((a, b) => new Date(b.started_at).getTime() - new Date(a.started_at).getTime())[0]
    if (local) return local
    const all = queryClient.getQueryData<ActionRun[]>(ACTION_RUNS_QUERY_KEY) ?? []
    return all
      .filter((run) => run.action_id === actionId)
      .sort((a, b) => new Date(b.started_at).getTime() - new Date(a.started_at).getTime())[0]
  }


  const expandedRun = runs.find((run) => run.id === expandedRunId)
  // 放大窗口需要 action 来支持 "运行" 按钮（重启/停止直接吃 run.id）
  const expandedAction = expandedRun ? actions.find((action) => action.id === expandedRun.action_id) : undefined
  // 让 mutation onSuccess 也能拿到最新的 action_id（不依赖 closure 里 runs）
  useEffect(() => {
    expandedActionIdRef.current = expandedRun?.action_id ?? null
  }, [expandedRun])
  const pm2Statuses = useMemo(
    () => Array.from(new Set(pm2Processes.map((process) => process.status))).sort(),
    [pm2Processes],
  )
  const pm2Namespaces = useMemo(
    () => Array.from(new Set(pm2Processes.map((process) => process.namespace || 'default'))).sort(),
    [pm2Processes],
  )
  const probeApps = useMemo(() => Array.from(new Set(probeEvents.map((event) => event.app_id))).sort(), [probeEvents])
  const probeLevels = useMemo(
    () => Array.from(new Set(probeEvents.map((event) => event.level || 'unknown'))).sort(),
    [probeEvents],
  )
  useEffect(() => {
    setSelectedProbeApps((current) => {
      const next = current.filter((app) => probeApps.includes(app))
      return next.length === current.length ? current : next
    })
  }, [probeApps])
  useEffect(() => {
    setSelectedProbeLevels((current) => {
      const next = current.filter((level) => probeLevels.includes(level))
      return next.length === current.length ? current : next
    })
  }, [probeLevels])
  const normalizedSearchQuery = searchQuery.trim().toLowerCase()

  const visibleActions = actions.filter((action) => {
    const group = groupName(action.group)
    const status = latestRun(action.id)?.status ?? 'not_run'
    const groupMatches = !actionsSelectedGroups.length || actionsSelectedGroups.includes(group)
    const statusMatches = !actionsSelectedStatuses.length || actionsSelectedStatuses.includes(status)
    return groupMatches && statusMatches && actionMatchesSearch(action, normalizedSearchQuery)
  })
  // 运行状态徽标计数的基准列表：只按分组 + 名称搜索过滤，故意不按状态过滤，
  // 这样切换分组/搜索时每个状态选项的数字会实时变化，而选中某个状态时其它
  // 状态选项仍能显示"如果换选它会有多少条"，不会因为自身被选中而清零。
  const actionsStatusCountBase = actions.filter((action) => {
    const group = groupName(action.group)
    const groupMatches = !actionsSelectedGroups.length || actionsSelectedGroups.includes(group)
    return groupMatches && actionMatchesSearch(action, normalizedSearchQuery)
  })

  const visiblePm2Processes = pm2Processes.filter((process) => {
    const statusMatches = !selectedPm2Statuses.length || selectedPm2Statuses.includes(process.status)
    const namespace = process.namespace || 'default'
    const namespaceMatches = !selectedPm2Namespaces.length || selectedPm2Namespaces.includes(namespace)
    return statusMatches && namespaceMatches && pm2ProcessMatchesSearch(process, normalizedSearchQuery)
  })
  const visibleTermGridActions = activeTermGridActions.filter((action) => {
    const group = groupName(action.group)
    const status = latestRun(action.id)?.status ?? 'not_run'
    const groupMatches = !currentTermGridSelectedGroups.length || currentTermGridSelectedGroups.includes(group)
    const statusMatches = !currentTermGridSelectedStatuses.length || currentTermGridSelectedStatuses.includes(status)
    return groupMatches && statusMatches && actionMatchesSearch(action, normalizedSearchQuery)
  })
  // 同上，TermGrid 面板的运行状态计数基准（按当前 link 的分组 + 搜索过滤）。
  const termGridStatusCountBase = activeTermGridActions.filter((action) => {
    const group = groupName(action.group)
    const groupMatches = !currentTermGridSelectedGroups.length || currentTermGridSelectedGroups.includes(group)
    return groupMatches && actionMatchesSearch(action, normalizedSearchQuery)
  })
  const visibleProbeEvents = probeEvents.filter((event) => {
    const appMatches = !selectedProbeApps.length || selectedProbeApps.includes(event.app_id)
    const level = event.level || 'unknown'
    const levelMatches = !selectedProbeLevels.length || selectedProbeLevels.includes(level)
    return appMatches && levelMatches && probeEventMatchesSearch(event, normalizedSearchQuery)
  })
  const selectedProbeEvent = probeEvents.find((event) => event.id === selectedProbeEventId) ?? null
  const visiblePm2ProcessIds = visiblePm2Processes.map((process) => process.id).join(',')
  const actionLogScrollKey = visibleActions
    .map((action) => {
      const run = latestRun(action.id)
      return `${action.id}:${run?.id ?? ''}:${run?.logs?.length ?? 0}`
    })
    .join('|')
  const pm2LogScrollKey = visiblePm2Processes
    .map((process) => `${process.id}:${pm2LogsByProcess[process.id]?.length ?? 0}`)
    .join('|')

  useEffect(() => {
    if (!isAuthenticated || activePanel !== 'pm2') {
      setPm2LogsByProcess({})
      return
    }
    const sources = visiblePm2Processes.map((process) => {
      const source = new EventSource(apiUrl(`/api/pm2/processes/${process.id}/logs/events`), { withCredentials: true })
      setPm2LogsByProcess((current) => ({ ...current, [process.id]: [] }))
      source.onmessage = (event) => {
        try {
          const item = JSON.parse(event.data) as Pm2LogEvent
          setPm2LogsByProcess((current) => ({
            ...current,
            [process.id]: appendLimitedLog(current[process.id] ?? [], item, terminalLogLines),
          }))
        } catch {
          setPm2LogsByProcess((current) => ({
            ...current,
            [process.id]: appendLimitedLog(
              current[process.id] ?? [],
              { stream: 'error', data: event.data },
              terminalLogLines,
            ),
          }))
        }
      }
      source.onerror = () => source.close()
      return source
    })
    return () => sources.forEach((source) => source.close())
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activePanel, isAuthenticated, terminalLogLines, visiblePm2ProcessIds])

  useRealtimeTopic<ProbeEvent>(
    'probe_events',
    {
      snapshot: (data) => {
        queryClient.setQueryData<ProbeEvent[]>(['probe-events'], Array.isArray(data) ? data : [])
      },
      delta: (raw) => {
        if (typeof raw !== 'object' || raw === null) return
        const item = raw as ProbeEvent
        // Prepend the new event to the cached first page. The infinite-scroll
        // state (probeExtraPages) holds older history and is untouched here so
        // the user keeps the pages they already loaded. Dedup by id so retries
        // don't double-insert the same event.
        queryClient.setQueryData<ProbeEvent[]>(['probe-events'], (current) => {
          const list = current ?? []
          if (list.some((existing) => existing.id === item.id)) return list
          return [item, ...list]
        })
      },
    },
    isAuthenticated,
  )

  useLayoutEffect(() => {
    visibleActions.forEach((action) => {
      if (stickyLogRefs.current[action.id] ?? true) {
        scrollElementToBottom(logRefs.current[action.id])
      }
    })
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [actionLogScrollKey])

  useLayoutEffect(() => {
    visiblePm2Processes.forEach((process) => {
      if (stickyPm2LogRefs.current[process.id] ?? true) {
        scrollElementToBottom(pm2LogRefs.current[process.id])
      }
    })
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pm2LogScrollKey])

  function toggleActionsGroup(group: string) {
    setFilterCache((current) =>
      updateCachedFilters(current, 'actions', '', (prev) => ({
        ...prev,
        groups: prev.groups.includes(group) ? prev.groups.filter((item) => item !== group) : [...prev.groups, group],
      })),
    )
  }

  function clearActionsGroups() {
    setFilterCache((current) =>
      updateCachedFilters(current, 'actions', '', (prev) => ({
        ...prev,
        groups: [],
      })),
    )
  }

  function toggleActionsStatus(status: ActionStatusFilter) {
    setFilterCache((current) =>
      updateCachedFilters(current, 'actions', '', (prev) => ({
        ...prev,
        statuses: prev.statuses.includes(status) ? prev.statuses.filter((item) => item !== status) : [...prev.statuses, status],
      })),
    )
  }

  function clearActionsStatuses() {
    setFilterCache((current) =>
      updateCachedFilters(current, 'actions', '', (prev) => ({
        ...prev,
        statuses: [],
      })),
    )
  }

  function togglePm2Status(status: string) {
    setFilterCache((current) =>
      updateCachedFilters(current, 'pm2', '', (prev) => ({
        ...prev,
        statuses: prev.statuses.includes(status) ? prev.statuses.filter((item) => item !== status) : [...prev.statuses, status],
      })),
    )
  }

  function clearPm2Statuses() {
    setFilterCache((current) =>
      updateCachedFilters(current, 'pm2', '', (prev) => ({
        ...prev,
        statuses: [],
      })),
    )
  }

  function togglePm2Namespace(namespace: string) {
    setFilterCache((current) =>
      updateCachedFilters(current, 'pm2', '', (prev) => ({
        ...prev,
        groups: prev.groups.includes(namespace) ? prev.groups.filter((item) => item !== namespace) : [...prev.groups, namespace],
      })),
    )
  }

  function clearPm2Namespaces() {
    setFilterCache((current) =>
      updateCachedFilters(current, 'pm2', '', (prev) => ({
        ...prev,
        groups: [],
      })),
    )
  }

  function toggleTermGridGroup(group: string) {
    if (!activeTermGridLinkId && !activeTermGridLink?.path) return
    setFilterCache((current) =>
      updateCachedFilters(
        current,
        'termgrid',
        activeTermGridFileKey,
        (prev) => ({
          ...prev,
          groups: prev.groups.includes(group) ? prev.groups.filter((item) => item !== group) : [...prev.groups, group],
        }),
        { linkId: activeTermGridLinkId ?? undefined, file: activeTermGridLink?.path },
      ),
    )
  }

  function clearTermGridGroups() {
    if (!activeTermGridLinkId && !activeTermGridLink?.path) return
    setFilterCache((current) =>
      updateCachedFilters(
        current,
        'termgrid',
        activeTermGridFileKey,
        (prev) => ({
          ...prev,
          groups: [],
        }),
        { linkId: activeTermGridLinkId ?? undefined, file: activeTermGridLink?.path },
      ),
    )
  }

  function toggleTermGridStatus(status: ActionStatusFilter) {
    if (!activeTermGridLinkId && !activeTermGridLink?.path) return
    setFilterCache((current) =>
      updateCachedFilters(
        current,
        'termgrid',
        activeTermGridFileKey,
        (prev) => ({
          ...prev,
          statuses: prev.statuses.includes(status) ? prev.statuses.filter((item) => item !== status) : [...prev.statuses, status],
        }),
        { linkId: activeTermGridLinkId ?? undefined, file: activeTermGridLink?.path },
      ),
    )
  }

  function clearTermGridStatuses() {
    if (!activeTermGridLinkId && !activeTermGridLink?.path) return
    setFilterCache((current) =>
      updateCachedFilters(
        current,
        'termgrid',
        activeTermGridFileKey,
        (prev) => ({
          ...prev,
          statuses: [],
        }),
        { linkId: activeTermGridLinkId ?? undefined, file: activeTermGridLink?.path },
      ),
    )
  }

  function toggleProbeApp(app: string) {
    setSelectedProbeApps((current) => (current.includes(app) ? current.filter((item) => item !== app) : [...current, app]))
  }

  function toggleProbeLevel(level: string) {
    setSelectedProbeLevels((current) => (current.includes(level) ? current.filter((item) => item !== level) : [...current, level]))
  }

  function scrollLogToBottom(actionId: string) {
    stickyLogRefs.current[actionId] = true
    scrollElementToBottom(logRefs.current[actionId])
  }

  function scrollPm2LogToBottom(processId: number) {
    stickyPm2LogRefs.current[processId] = true
    scrollElementToBottom(pm2LogRefs.current[processId])
  }

  function openCreate() {
    setError(null)
    const group = actionsSelectedGroups[0] ?? 'default'
    setEditingAction({ id: '', name: '', group, env: {}, command: '' })
    setForm({ ...emptyForm, group })
  }

  function openCreatePm2() {
    setError(null)
    setCreatingPm2(true)
    setPm2Form({ ...emptyPm2Form, namespace: selectedPm2Namespaces[0] ?? '' })
  }

  function openLinkTermGrid() {
    setError(null)
    setLinkingTermGrid(true)
    setTermGridLinkForm(emptyTermGridLinkForm)
  }

  function openSettings() {
    setSettingsError(null)
    setTerminalLogLinesInput(String(terminalLogLines))
    setTerminalLogBytesPerLineInput(
      String(settingsQuery.data?.terminal_log_bytes_per_line ?? 65536),
    )
    setTerminalLogBytesPerRunInput(
      String(settingsQuery.data?.terminal_log_bytes_per_run ?? 1048576),
    )
    setTerminalLogListLinesInput(String(settingsQuery.data?.terminal_log_list_lines ?? 100))
    setProbeRetentionDaysInput(String(probeRetentionDays))
    setRunsRetentionDaysInput(
      String(settingsQuery.data?.runs_retention_days ?? 7),
    )
    setPm2PollIntervalSecsInput(String(settingsQuery.data?.pm2_poll_interval_secs ?? 30))
    setTermGridPollIntervalSecsInput(String(settingsQuery.data?.term_grid_poll_interval_secs ?? 10))
    setAutoStartDelaySecsInput(String(settingsQuery.data?.auto_start_delay_secs ?? 3))
    setLtHostInput(settingsQuery.data?.lt_host ?? '')
    setLtDomainSuffixInput(settingsQuery.data?.lt_domain_suffix ?? '')
    setPortProbeIntervalSecsInput(String(settingsQuery.data?.port_probe_interval_secs ?? 5))
    setLanguageInput(language)
    setSettingsOpen(true)
  }

  function openEdit(action: ActionDefinition) {
    setError(null)
    setEditingAction(action)
    setForm(formFromAction(action))
  }

  // 把 ActionCard 上展示的 cwd / env / env_file 字段值复制到剪贴板并 toast 提示。
  // - env 复制为 KEY=VALUE 换行拼成的字符串（与 ActionFormDialog textarea 兼容）。
  // - env_file 复制所有 path, 用换行分隔。
  // - 复制失败（如无权限）时弹 error toast, 不静默。
  async function copyField(action: ActionDefinition, field: 'cwd' | 'env' | 'env_file') {
    let value = ''
    if (field === 'cwd') {
      value = action.cwd ?? ''
    } else if (field === 'env') {
      value = Object.entries(action.env ?? {})
        .map(([key, val]) => `${key}=${val}`)
        .join('\n')
    } else {
      value = [action.env_file, ...(action.env_files ?? [])]
        .filter((path): path is string => Boolean(path))
        .join('\n')
    }
    const label = t(`action.copyField.${field}`)
    try {
      await navigator.clipboard.writeText(value)
      showToast('success', t('action.copyField.copied', { field: label }))
    } catch (error) {
      showToast('error', (error as Error)?.message ?? String(error))
    }
  }

  function submitForm(event: React.FormEvent) {
    event.preventDefault()
    setError(null)
    const payload = actionPayload(form)
    if (editingAction?.id) {
      updateMutation.mutate({ id: editingAction.id, payload })
    } else {
      createMutation.mutate(payload)
    }
  }

  function submitPm2Form(event: React.FormEvent) {
    event.preventDefault()
    setError(null)
    createPm2Mutation.mutate(pm2Payload(pm2Form))
  }

  function submitTermGridLinkForm(event: React.FormEvent) {
    event.preventDefault()
    setError(null)
    linkTermGridMutation.mutate({ path: termGridLinkForm.path.trim() })
  }

  function submitSettings(event: React.FormEvent) {
    event.preventDefault()
    const value = Number(terminalLogLinesInput)
    if (!Number.isSafeInteger(value) || value < 1) {
      setSettingsError(t('settings.invalidLogLines'))
      return
    }
    const retentionDays = Number(probeRetentionDaysInput)
    if (!Number.isSafeInteger(retentionDays) || retentionDays < 1) {
      setSettingsError(t('settings.invalidProbeRetentionDays'))
      return
    }
    const runsRetentionDays = Number(runsRetentionDaysInput)
    if (!Number.isSafeInteger(runsRetentionDays) || runsRetentionDays < 1) {
      setSettingsError(t('settings.invalidRunsRetentionDays'))
      return
    }
    const pm2Interval = Number(pm2PollIntervalSecsInput)
    if (!Number.isSafeInteger(pm2Interval) || pm2Interval < 1) {
      setSettingsError(t('settings.invalidPm2PollInterval'))
      return
    }
    const termGridInterval = Number(termGridPollIntervalSecsInput)
    if (!Number.isSafeInteger(termGridInterval) || termGridInterval < 1) {
      setSettingsError(t('settings.invalidTermGridPollInterval'))
      return
    }
    const autoStartDelay = Number(autoStartDelaySecsInput)
    if (!Number.isSafeInteger(autoStartDelay) || autoStartDelay < 0) {
      setSettingsError(t('settings.invalidAutoStartDelaySecs'))
      return
    }
    const bytesPerLine = Number(terminalLogBytesPerLineInput)
    if (!Number.isSafeInteger(bytesPerLine) || bytesPerLine < 1) {
      setSettingsError(t('settings.invalidLogBytesPerLine'))
      return
    }
    const bytesPerRun = Number(terminalLogBytesPerRunInput)
    if (!Number.isSafeInteger(bytesPerRun) || bytesPerRun < 1) {
      setSettingsError(t('settings.invalidLogBytesPerRun'))
      return
    }
    const listLines = Number(terminalLogListLinesInput)
    if (!Number.isSafeInteger(listLines) || listLines < 1) {
      setSettingsError(t('settings.invalidLogListLines'))
      return
    }
    const portProbeInterval = Number(portProbeIntervalSecsInput)
    if (!Number.isSafeInteger(portProbeInterval) || portProbeInterval < 1) {
      setSettingsError(t('settings.invalidPortProbeInterval'))
      return
    }
    setSettingsError(null)
    updateSettingsMutation.mutate({
      terminalLogLines: value,
      terminalLogBytesPerLine: bytesPerLine,
      terminalLogBytesPerRun: bytesPerRun,
      terminalLogListLines: listLines,
      probeRetentionDays: retentionDays,
      runsRetentionDays,
      pm2PollIntervalSecs: pm2Interval,
      termGridPollIntervalSecs: termGridInterval,
      autoStartDelaySecs: autoStartDelay,
      ltHost: ltHostInput.trim(),
      ltDomainSuffix: ltDomainSuffixInput.trim(),
      portProbeIntervalSecs: portProbeInterval,
      language: languageInput,
    })
  }

  const loginMutation = useMutation({
    mutationFn: (token: string) => login(token),
    onSuccess: () => {
      setAuthToken('')
      setError(null)
      queryClient.invalidateQueries({ queryKey: ['auth-status'] })
      queryClient.invalidateQueries({ queryKey: actionsQueryKey() })
      queryClient.invalidateQueries({ queryKey: allRunsQueryKey().slice(0, 1) })
      queryClient.invalidateQueries({ queryKey: ['pm2-processes'] })
      queryClient.invalidateQueries({ queryKey: ['term-grid-links'] })
      queryClient.invalidateQueries({ queryKey: ['term-grid-actions'] })
      queryClient.invalidateQueries({ queryKey: ['probe-events'] })
    },
    onError: (err) => setError(errorMessage(err, t('auth.loginFailed'))),
  })

  const logoutMutation = useMutation({
    mutationFn: logout,
    onSuccess: () => {
      setSelectedRunId(null)
      setSelectedActionId(null)
      setExpandedRunId(null)
      setExpandedPm2Process(null)
      setPm2LogsByProcess({})
      setSelectedProbeEventId(null)
      queryClient.setQueryData(['auth-status'], { enabled: true, authenticated: false })
      queryClient.removeQueries({ queryKey: ['actions'] })
      queryClient.removeQueries({ queryKey: ['action-runs'] })
      queryClient.removeQueries({ queryKey: ['pm2-processes'] })
      queryClient.removeQueries({ queryKey: ['term-grid-links'] })
      queryClient.removeQueries({ queryKey: ['term-grid-actions'] })
      queryClient.removeQueries({ queryKey: ['probe-events'] })
      queryClient.removeQueries({ queryKey: ['auto-start'] })
      queryClient.removeQueries({ queryKey: ['settings'] })
    },
    onError: (err) => setError(errorMessage(err, t('auth.logoutFailed'))),
  })

  function submitLogin(event: React.FormEvent) {
    event.preventDefault()
    setError(null)
    loginMutation.mutate(authToken)
  }

  if (authQuery.isLoading) {
    return (
      <main className="flex min-h-screen items-center justify-center bg-background px-4 text-foreground">
        <div className="text-sm text-muted-foreground">{t('common.loading')}</div>
      </main>
    )
  }

  if (authQuery.data?.enabled && !isAuthenticated) {
    return (
      <main className="flex min-h-screen items-center justify-center bg-background px-4 text-foreground">
        <ToastStack toasts={toasts} />
        <form className="w-full max-w-sm rounded-md border bg-card p-5 shadow-sm" onSubmit={submitLogin}>
          <div className="mb-5 flex items-center gap-3">
            <div className="flex h-10 w-10 items-center justify-center rounded-md bg-primary text-primary-foreground">
              <LockKeyhole className="h-5 w-5" />
            </div>
            <div>
              <div className="flex items-center gap-2">
                <p className="text-sm font-medium text-primary">Aione CLI</p>
                {authQuery.data?.version && (
                  <Badge
                    tone="default"
                    className="h-5 px-1.5 text-[11px] font-mono text-muted-foreground"
                    title={t('app.serverVersion', { version: authQuery.data.version })}
                  >
                    {authQuery.data.version.startsWith('v')
                      ? authQuery.data.version
                      : `v${authQuery.data.version}`}
                  </Badge>
                )}
              </div>
              <h1 className="text-xl font-semibold tracking-tight">{t('app.controlCenter')}</h1>
            </div>
          </div>
          <label htmlFor="auth-token" className="mb-2 block text-sm font-medium">
            {t('auth.token')}
          </label>
          <Input
            id="auth-token"
            type="password"
            value={authToken}
            onChange={(event) => setAuthToken(event.target.value)}
            autoComplete="current-password"
            autoFocus
          />
          {error && <p className="mt-3 text-sm text-destructive">{error}</p>}
          <Button className="mt-5 w-full" disabled={loginMutation.isPending || !authToken.trim()}>
            {loginMutation.isPending ? t('auth.signingIn') : t('auth.signIn')}
          </Button>
        </form>
      </main>
    )
  }

  return (
    <main className="flex h-screen flex-col overflow-hidden bg-background text-foreground transition-colors duration-300">
      <ToastStack toasts={toasts} />
      <section className="flex w-full flex-1 flex-col overflow-auto scrollbar-hidden">
        <header
          ref={(el) => {
            // 把导航栏高度暴露为 CSS 变量，供其下方的吸顶元素（如 TermGrid 项目标签）定位
            if (!el) return
            const sync = () => el.parentElement?.style.setProperty('--app-header-h', `${el.offsetHeight}px`)
            sync()
            if (el.dataset.hObs) return
            el.dataset.hObs = '1'
            new ResizeObserver(sync).observe(el)
          }}
          className="sticky top-0 z-20 border-b bg-background"
        >
          <div className="mx-auto flex w-full max-w-7xl flex-wrap items-center justify-between gap-3 px-2">
            <div className="flex-shrink-0 my-3">
              <div className="flex items-center gap-2">
                <p className="text-xl font-medium text-primary">Aione CLI</p>
                {authQuery.data?.version && (
                  <Badge
                    tone="default"
                    className="h-5 px-1.5 text-[11px] font-mono text-muted-foreground"
                    title={t('app.serverVersion', { version: authQuery.data.version })}
                  >
                    {authQuery.data.version.startsWith('v')
                      ? authQuery.data.version
                      : `v${authQuery.data.version}`}
                  </Badge>
                )}
              </div>
            </div>
          <TabsList className="flex-1 justify-center">
            <TabsTrigger active={currentModule === 'actions'} onClick={() => selectPanel('actions')}>
              {t('app.actions')}
            </TabsTrigger>
            <TabsTrigger active={currentModule === 'pm2'} onClick={() => selectPanel('pm2')}>
              {t('app.pm2')}
            </TabsTrigger>
            <TabsTrigger active={currentModule === 'termGrid'} onClick={selectTermGridModule}>
              {t('app.termGrid')}
            </TabsTrigger>
            <TabsTrigger
              active={currentModule === 'agentProvider'}
              onClick={() => selectPanel('agent-provider')}
            >
              {t('agentProvider.menuLabel')}
            </TabsTrigger>
            <TabsTrigger active={currentModule === 'probe'} onClick={() => selectPanel('probe')}>
              {t('app.probe')}
            </TabsTrigger>
            <TabsTrigger active={currentModule === 'runner'} onClick={() => selectPanel('runner')}>
              {t('app.runner')}
            </TabsTrigger>
          </TabsList>
          <div className="flex items-center gap-2">
            <RealtimeStatusIndicator
              okLabel={t('realtime.connectionOk')}
              degradedLabel={t('realtime.connectionDegraded')}
            />
            <Button
              variant="ghost"
              className="h-9 w-9 px-0"
              onClick={() => window.location.reload()}
              aria-label={t('app.refresh')}
              title={t('app.refreshHint')}
            >
              <RefreshCw className="h-5 w-5" />
            </Button>
            <Button
              variant="ghost"
              className="h-9 w-9 px-0"
              onClick={() => setSkillsOpen(true)}
              aria-label={t('app.skills')}
              title={t('app.skillsHint')}
            >
              <BookOpen className="h-5 w-5" />
            </Button>
            <Button
              variant="ghost"
              className="h-9 w-9 px-0"
              onClick={openSettings}
              aria-label={t('common.settings')}
              title={t('common.settings')}
            >
              <Settings className="h-5 w-5" />
            </Button>
            {authQuery.data?.enabled && (
              <Button
                variant="ghost"
                className="h-9 w-9 px-0"
                onClick={() => logoutMutation.mutate()}
                disabled={logoutMutation.isPending}
                aria-label={t('app.signOut')}
                title={t('app.signOut')}
              >
                <LogOut className="h-5 w-5" />
              </Button>
            )}
            <Button
              variant="ghost"
              className="h-9 w-9 px-0"
              onClick={toggleTheme}
              aria-label={t('app.toggleTheme')}
              title={theme === 'light' ? t('app.switchDark') : t('app.switchLight')}
            >
              {theme === 'light' ? <Moon className="h-5 w-5" /> : <Sun className="h-5 w-5" />}
            </Button>
          </div>
          </div>
        </header>

        <div className={`mx-auto w-full max-w-7xl flex-1 px-4 pb-5 pt-7 ${currentModule === 'runner' ? 'flex min-h-0 flex-col overflow-hidden' : 'space-y-4'}`}>
          {currentModule === 'actions' && (
          <ActionsModulePage
            searchQuery={searchQuery}
            onSearchChange={setSearchQuery}
            actions={actions}
            visibleActions={visibleActions}
            statusCountActions={actionsStatusCountBase}
            groups={groups}
            selectedGroups={actionsSelectedGroups}
            selectedStatuses={actionsSelectedStatuses}
            actionsLoadFailed={actionsQuery.isError}
            autoStartSet={autoStartSet}
            logRefs={logRefs}
            stickyLogRefs={stickyLogRefs}
            clearLogsPending={clearLogsMutation.isPending}
            logLineLimit={terminalLogLines}
            latestRun={latestRun}
            headerAction={
              <AutoStartTrigger
                scope={{ kind: 'actions' }}
                actions={actions}
                termGridActions={emptyTermGridActions}
                activeLink={null}
                termGridLinks={emptyTermGridLinks}
                runs={runs}
                onSaved={handleAutoStartSaved}
              />
            }
            onOpenCreate={openCreate}
            onToggleGroup={toggleActionsGroup}
            onClearGroups={clearActionsGroups}
            onToggleStatus={toggleActionsStatus}
            onClearStatuses={clearActionsStatuses}
            onSelectAction={(action, run) => {
              setSelectedActionId(action.id)
              if (run) setSelectedRunId(run.id)
            }}
            onEditAction={openEdit}
            onCopyField={copyField}
            onViewAction={setViewingAction}
            onDeleteAction={(action) => {
              setError(null)
              setDeletingAction(action)
            }}
            onRunAction={(actionId) => runMutation.mutate(actionId)}
            onRestartAction={(action, run) => {
              run ? restartMutation.mutate(run.id) : runMutation.mutate(action.id)
            }}
            onStopRun={(runId) => stopMutation.mutate(runId)}
            onScrollLogToBottom={scrollLogToBottom}
            onClearLogs={(actionId, runId) => {
              stickyLogRefs.current[actionId] = true
              clearLogsMutation.mutate(runId)
            }}
            onExpandLogs={(runId) => setExpandedRunId(runId)}
            onOpenHistory={(action) => setHistoryAction(action)}
            highlightedActionId={highlight?.panel === 'actions' ? highlight.matchId : null}
          />
        )}

        {currentModule === 'pm2' && (
          <Pm2ModulePage
            searchQuery={searchQuery}
            onSearchChange={setSearchQuery}
            visibleProcesses={visiblePm2Processes}
            pm2Statuses={pm2Statuses}
            pm2Namespaces={pm2Namespaces}
            selectedStatuses={selectedPm2Statuses}
            selectedNamespaces={selectedPm2Namespaces}
            pm2LoadFailed={pm2Query.isError}
            logsByProcess={pm2LogsByProcess}
            logLineLimit={terminalLogLines}
            pm2LogRefs={pm2LogRefs}
            stickyPm2LogRefs={stickyPm2LogRefs}
            flushAllPending={flushPm2Mutation.isPending}
            savePending={savePm2Mutation.isPending}
            pm2ActionPending={pm2ActionMutation.isPending}
            flushProcessLogsPending={flushPm2ProcessLogsMutation.isPending}
            onFlushAll={() => flushPm2Mutation.mutate()}
            onSave={() => savePm2Mutation.mutate()}
            onOpenCreate={openCreatePm2}
            onToggleStatus={togglePm2Status}
            onClearStatuses={clearPm2Statuses}
            onToggleNamespace={togglePm2Namespace}
            onClearNamespaces={clearPm2Namespaces}
            onAction={(id, action) => pm2ActionMutation.mutate({ id, action })}
            onDelete={(process) => {
              setError(null)
              setDeletingPm2(process)
            }}
            onScrollLogToBottom={scrollPm2LogToBottom}
            onClearProcessLogs={(processId) => {
              stickyPm2LogRefs.current[processId] = true
              flushPm2ProcessLogsMutation.mutate(processId)
            }}
            onExpandLogs={setExpandedPm2Process}
            highlightedProcessName={highlight?.panel === 'pm2' ? highlight.matchId : null}
          />
        )}

        {currentModule === 'probe' && (
          <ProbeModulePage
            searchQuery={searchQuery}
            onSearchChange={setSearchQuery}
            onOpenIntegrate={() => setToolsIntegrationOpen(true)}
            onJumpToLinkedRecord={jumpToLinkedRecord}
            visibleEvents={visibleProbeEvents}
            apps={probeApps}
            levels={probeLevels}
            selectedApps={selectedProbeApps}
            selectedLevels={selectedProbeLevels}
            loadFailed={probeEventsQuery.isError || probeLoadMoreError}
            hasMore={probeHasMore}
            loadingMore={probeLoadingMore}
            onLoadMore={loadMoreProbeEvents}
            onToggleApp={toggleProbeApp}
            onClearApps={() => setSelectedProbeApps([])}
            onToggleLevel={toggleProbeLevel}
            onClearLevels={() => setSelectedProbeLevels([])}
            onOpenDetail={(event) => setSelectedProbeEventId(event.id)}
          />
        )}

        {currentModule === 'agentProvider' && <AgentProviderModulePage />}
        {currentModule === 'runner' && <RunnerModulePage />}

        {currentModule === 'termGrid' && (
          <TermGridModulePage
            links={termGridLinks}
            activeLinkId={activeTermGridLinkId}
            onSelectLink={(id) => selectPanel(`term-grid:${id}`)}
            onOpenLink={openLinkTermGrid}
            onUnlinkLink={(link) => {
              setError(null)
              setDeletingTermGridLink(link)
            }}
            searchQuery={searchQuery}
            onSearchChange={setSearchQuery}
            onRefresh={() => {
              void queryClient.invalidateQueries({ queryKey: ['term-grid-links'] })
              void queryClient.invalidateQueries({ queryKey: ['term-grid-actions'] })
              void queryClient.invalidateQueries({ queryKey: ['term-grid-groups'] })
            }}
            actions={activeTermGridActions}
            runs={runs}
            visibleActions={visibleTermGridActions}
            statusCountActions={termGridStatusCountBase}
            groups={termGridGroups}
            selectedGroups={currentTermGridSelectedGroups}
            selectedStatuses={currentTermGridSelectedStatuses}
            actionsLoadFailed={termGridActionsQuery.isError}
            autoStartSet={autoStartSet}
            onAutoStartSaved={handleAutoStartSaved}
            logRefs={logRefs}
            stickyLogRefs={stickyLogRefs}
            clearLogsPending={clearLogsMutation.isPending}
            logLineLimit={terminalLogLines}
            latestRun={latestRun}
            onOpenCreate={openLinkTermGrid}
            onToggleGroup={toggleTermGridGroup}
            onClearGroups={clearTermGridGroups}
            onToggleStatus={toggleTermGridStatus}
            onClearStatuses={clearTermGridStatuses}
            onSelectAction={(action, run) => {
              setSelectedActionId(action.id)
              if (run) setSelectedRunId(run.id)
            }}
            onCopyField={copyField}
            onViewAction={setViewingAction}
            onRunAction={(actionId) => runMutation.mutate(actionId)}
            onRestartAction={(action, run) => {
              run ? restartMutation.mutate(run.id) : runMutation.mutate(action.id)
            }}
            onStopRun={(runId) => stopMutation.mutate(runId)}
            onScrollLogToBottom={scrollLogToBottom}
            onClearLogs={(actionId, runId) => {
              stickyLogRefs.current[actionId] = true
              clearLogsMutation.mutate(runId)
            }}
            onExpandLogs={(runId) => setExpandedRunId(runId)}
            onOpenHistory={(action) => setHistoryAction(action)}
            highlightedActionId={
              activeTermGridLinkId && highlight?.panel === `term-grid:${activeTermGridLinkId}`
                ? highlight.matchId
                : null
            }
          />
        )}
        </div>
      </section>

      <ActionFormDialog
        editingAction={editingAction}
        form={form}
        error={error}
        isSaving={createMutation.isPending || updateMutation.isPending}
        onClose={() => setEditingAction(null)}
        onSubmit={submitForm}
        onFormChange={setForm}
      />
      <ActionViewDialog action={viewingAction} onClose={() => setViewingAction(null)} />
      <ActionLogsDialog
        open={expandedRunId !== null}
        run={expandedRun}
        action={expandedAction}
        runPending={runMutation.isPending}
        restartPending={restartMutation.isPending}
        stopPending={stopMutation.isPending}
        clearLogsPending={clearLogsMutation.isPending}
        logLineLimit={terminalLogLines}
        onClose={() => setExpandedRunId(null)}
        onRun={(actionId) => runMutation.mutate(actionId)}
        onRestart={(runId) => restartMutation.mutate(runId)}
        onStop={(runId) => stopMutation.mutate(runId)}
        onScrollToBottom={() => {
          if (expandedRun) scrollLogToBottom(expandedRun.action_id)
        }}
        onClearLogs={() => {
          if (expandedRun) {
            stickyLogRefs.current[expandedRun.action_id] = true
            clearLogsMutation.mutate(expandedRun.id)
          }
        }}
      />
      <ActionHistoryDialog
        action={historyAction}
        records={actionHistoryQuery.data ?? []}
        isLoading={actionHistoryQuery.isLoading}
        isError={actionHistoryQuery.isError}
        onClose={() => setHistoryAction(null)}
      />
      <Pm2FormDialog
        open={creatingPm2}
        form={pm2Form}
        error={error}
        isSaving={createPm2Mutation.isPending}
        onClose={() => setCreatingPm2(false)}
        onSubmit={submitPm2Form}
        onFormChange={setPm2Form}
      />
      <TermGridLinkDialog
        open={linkingTermGrid}
        form={termGridLinkForm}
        error={error}
        isSaving={linkTermGridMutation.isPending}
        onClose={() => setLinkingTermGrid(false)}
        onSubmit={submitTermGridLinkForm}
        onFormChange={setTermGridLinkForm}
      />
      <DeleteTermGridLinkDialog
        link={deletingTermGridLink}
        error={error}
        isDeleting={deleteTermGridLinkMutation.isPending}
        onClose={() => setDeletingTermGridLink(null)}
        onConfirm={(link) => deleteTermGridLinkMutation.mutate(link.id)}
      />
      <Pm2LogsDialog
        process={expandedPm2Process}
        logs={expandedPm2Process ? pm2LogsByProcess[expandedPm2Process.id] ?? [] : []}
        logLineLimit={terminalLogLines}
        flushLogsPending={flushPm2ProcessLogsMutation.isPending}
        onClose={() => setExpandedPm2Process(null)}
        onScrollToBottom={() => {
          if (expandedPm2Process) scrollPm2LogToBottom(expandedPm2Process.id)
        }}
        onClearLogs={() => {
          if (expandedPm2Process) {
            stickyPm2LogRefs.current[expandedPm2Process.id] = true
            flushPm2ProcessLogsMutation.mutate(expandedPm2Process.id)
          }
        }}
      />
      <DeleteActionDialog
        action={deletingAction}
        error={error}
        isDeleting={deleteMutation.isPending}
        onClose={() => setDeletingAction(null)}
        onConfirm={(action) => deleteMutation.mutate(action.id)}
      />
      <DeletePm2Dialog
        process={deletingPm2}
        error={error}
        isDeleting={deletePm2Mutation.isPending}
        onClose={() => setDeletingPm2(null)}
        onConfirm={(process) => deletePm2Mutation.mutate(process.id)}
      />
      <ProbeEventDetailDialog event={selectedProbeEvent} onClose={() => setSelectedProbeEventId(null)} />
      <ProbeIntegrationDialog open={toolsIntegrationOpen} onClose={() => setToolsIntegrationOpen(false)} />
      <SkillsDialog open={skillsOpen} isAuthenticated={isAuthenticated} onClose={() => setSkillsOpen(false)} />
      <SettingsDialog
        open={settingsOpen}
        terminalLogLines={terminalLogLinesInput}
        terminalLogBytesPerLine={terminalLogBytesPerLineInput}
        terminalLogBytesPerRun={terminalLogBytesPerRunInput}
        terminalLogListLines={terminalLogListLinesInput}
        probeRetentionDays={probeRetentionDaysInput}
        runsRetentionDays={runsRetentionDaysInput}
        pm2PollIntervalSecs={pm2PollIntervalSecsInput}
        termGridPollIntervalSecs={termGridPollIntervalSecsInput}
        autoStartDelaySecs={autoStartDelaySecsInput}
        onAutoStartDelaySecsChange={setAutoStartDelaySecsInput}
        ltHost={ltHostInput}
        onLtHostChange={setLtHostInput}
        ltDomainSuffix={ltDomainSuffixInput}
        onLtDomainSuffixChange={setLtDomainSuffixInput}
        portProbeIntervalSecs={portProbeIntervalSecsInput}
        onPortProbeIntervalSecsChange={setPortProbeIntervalSecsInput}
        language={languageInput}
        error={settingsError}
        isSaving={updateSettingsMutation.isPending}
        onClose={() => setSettingsOpen(false)}
        onBeforeSubmit={async () => {
          if (credentialsHandleRef.current) {
            setCredentialsBusy(true)
            try {
              await credentialsHandleRef.current.saveAll()
              return true
            } catch (err) {
              setSettingsError((err as Error).message)
              return false
            } finally {
              setCredentialsBusy(false)
            }
          }
          return true
        }}
        onSubmit={submitSettings}
        onTerminalLogLinesChange={setTerminalLogLinesInput}
        onTerminalLogBytesPerLineChange={setTerminalLogBytesPerLineInput}
        onTerminalLogBytesPerRunChange={setTerminalLogBytesPerRunInput}
        onTerminalLogListLinesChange={setTerminalLogListLinesInput}
        onProbeRetentionDaysChange={setProbeRetentionDaysInput}
        onRunsRetentionDaysChange={setRunsRetentionDaysInput}
        onPm2PollIntervalSecsChange={setPm2PollIntervalSecsInput}
        onTermGridPollIntervalSecsChange={setTermGridPollIntervalSecsInput}
        onLanguageChange={setLanguageInput}
        credentialsRef={setCredentialsHandle}
        credentialsBusy={credentialsBusy}
      />
    </main>
  )
}
