import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import Search from 'lucide-react/dist/esm/icons/search'
import X from 'lucide-react/dist/esm/icons/x'
import Sun from 'lucide-react/dist/esm/icons/sun'
import Moon from 'lucide-react/dist/esm/icons/moon'
import LockKeyhole from 'lucide-react/dist/esm/icons/lock-keyhole'
import LogOut from 'lucide-react/dist/esm/icons/log-out'
import { ToastStack } from './components/ToastStack'
import { Button } from './components/ui/button'
import { Input } from './components/ui/input'
import { TabsList, TabsTrigger } from './components/ui/tabs'
import { ActionFormDialog } from './features/actions/ActionFormDialog'
import { ActionHistoryDialog } from './features/actions/ActionHistoryDialog'
import { ActionLogsDialog } from './features/actions/ActionLogsDialog'
import { ActionsPanel } from './features/actions/ActionsPanel'
import { DeleteActionDialog } from './features/actions/DeleteActionDialog'
import { DeletePm2Dialog } from './features/pm2/DeletePm2Dialog'
import { Pm2FormDialog } from './features/pm2/Pm2FormDialog'
import { Pm2LogsDialog } from './features/pm2/Pm2LogsDialog'
import { Pm2Panel } from './features/pm2/Pm2Panel'
import { actionMatchesSearch, actionPayload, formFromAction, groupName } from './lib/actions'
import { api, authStatus, login, logout } from './lib/api'
import { scrollElementToBottom } from './lib/logs'
import { pm2ActionSuccessMessage, pm2Payload, pm2ProcessMatchesSearch } from './lib/pm2'
import type {
  ActionDefinition,
  ActionFormState,
  ActionHistoryRecord,
  ActionRun,
  ActionStatusFilter,
  ActivePanel,
  Pm2FormState,
  Pm2LogEvent,
  Pm2Process,
  ToastMessage,
  ToastTone,
} from './types'
import { emptyForm, emptyPm2Form } from './types'

const emptyActions: ActionDefinition[] = []
const emptyRuns: ActionRun[] = []
const emptyPm2Processes: Pm2Process[] = []

function errorMessage(err: unknown, fallback: string) {
  return err instanceof Error ? err.message : fallback
}

export function App() {
  const queryClient = useQueryClient()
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

  const logRefs = useRef<Record<string, HTMLDivElement | null>>({})
  const pm2LogRefs = useRef<Record<number, HTMLDivElement | null>>({})
  const stickyLogRefs = useRef<Record<string, boolean>>({})
  const stickyPm2LogRefs = useRef<Record<number, boolean>>({})
  const [historyAction, setHistoryAction] = useState<ActionDefinition | null>(null)
  const [authToken, setAuthToken] = useState('')
  const authQuery = useQuery({
    queryKey: ['auth-status'],
    queryFn: authStatus,
  })
  const isAuthenticated = authQuery.data?.authenticated ?? false
  const actionsQuery = useQuery({
    queryKey: ['actions'],
    queryFn: () => api<ActionDefinition[]>('/api/actions'),
    enabled: isAuthenticated,
  })
  const runsQuery = useQuery({
    queryKey: ['action-runs'],
    queryFn: () => api<ActionRun[]>('/api/action-runs'),
    enabled: isAuthenticated,
    refetchInterval: isAuthenticated ? 2000 : false,
  })
  const pm2Query = useQuery({
    queryKey: ['pm2-processes'],
    queryFn: () => api<Pm2Process[]>('/api/pm2/processes'),
    enabled: isAuthenticated,
    refetchInterval: isAuthenticated ? 3000 : false,
  })
  const actionHistoryQuery = useQuery({
    queryKey: ['runs', historyAction?.id],
    queryFn: () => api<ActionHistoryRecord[]>(`/api/runs?command_id=${encodeURIComponent(historyAction?.id ?? '')}&limit=100`),
    enabled: isAuthenticated && historyAction !== null,
    refetchInterval: historyAction !== null ? 2000 : false,
  })
  const actions = actionsQuery.data ?? emptyActions
  const runs = runsQuery.data ?? emptyRuns
  const pm2Processes = pm2Query.data ?? emptyPm2Processes
  const groups = useMemo(() => {
    const names = Array.from(new Set(actions.map((action) => groupName(action.group)))).sort()
    return names.length ? names : ['default']
  }, [actions])
  const [selectedGroups, setSelectedGroups] = useState<string[]>([])
  const [selectedStatuses, setSelectedStatuses] = useState<ActionStatusFilter[]>([])
  const [activePanel, setActivePanel] = useState<ActivePanel>('actions')
  const [selectedRunId, setSelectedRunId] = useState<string | null>(null)
  const [selectedActionId, setSelectedActionId] = useState<string | null>(null)
  const [editingAction, setEditingAction] = useState<ActionDefinition | null>(null)
  const [deletingAction, setDeletingAction] = useState<ActionDefinition | null>(null)
  const [creatingPm2, setCreatingPm2] = useState(false)
  const [deletingPm2, setDeletingPm2] = useState<Pm2Process | null>(null)
  const [selectedPm2Statuses, setSelectedPm2Statuses] = useState<string[]>([])
  const [expandedPm2Process, setExpandedPm2Process] = useState<Pm2Process | null>(null)
  const [pm2LogsByProcess, setPm2LogsByProcess] = useState<Record<number, Pm2LogEvent[]>>({})
  const [pm2Form, setPm2Form] = useState<Pm2FormState>(emptyPm2Form)
  const [expandedRunId, setExpandedRunId] = useState<string | null>(null)
  const [form, setForm] = useState<ActionFormState>(emptyForm)
  const [error, setError] = useState<string | null>(null)
  const [searchQuery, setSearchQuery] = useState('')
  const [toasts, setToasts] = useState<ToastMessage[]>([])
  const nextToastId = useRef(1)

  function showToast(tone: ToastTone, message: string) {
    const id = nextToastId.current
    nextToastId.current += 1
    setToasts((current) => [...current, { id, tone, message }])
    window.setTimeout(() => {
      setToasts((current) => current.filter((toast) => toast.id !== id))
    }, 3000)
  }

  useEffect(() => {
    setSelectedGroups((current) => {
      const next = current.filter((group) => groups.includes(group))
      return next.length === current.length ? current : next
    })
  }, [groups])

  useEffect(() => {
    if (!isAuthenticated || !selectedRunId) return
    const source = new EventSource(`/api/action-runs/${selectedRunId}/events`)
    source.onmessage = () => {
      queryClient.invalidateQueries({ queryKey: ['action-runs'] })
    }
    source.onerror = () => source.close()
    return () => source.close()
  }, [isAuthenticated, queryClient, selectedRunId])

  const createMutation = useMutation({
    mutationFn: (payload: ReturnType<typeof actionPayload>) =>
      api<ActionDefinition>('/api/actions', { method: 'POST', body: JSON.stringify(payload) }),
    onSuccess: (action) => {
      setEditingAction(null)
      const nextGroup = groupName(action.group)
      setSelectedGroups((current) => (current.length && !current.includes(nextGroup) ? [...current, nextGroup] : current))
      queryClient.invalidateQueries({ queryKey: ['actions'] })
    },
    onError: (err) => setError(err instanceof Error ? err.message : 'Create failed'),
  })

  const updateMutation = useMutation({
    mutationFn: ({ id, payload }: { id: string; payload: ReturnType<typeof actionPayload> }) =>
      api<ActionDefinition>(`/api/actions/${id}`, { method: 'PUT', body: JSON.stringify(payload) }),
    onSuccess: (action) => {
      setEditingAction(null)
      const nextGroup = groupName(action.group)
      setSelectedGroups((current) => (current.length && !current.includes(nextGroup) ? [...current, nextGroup] : current))
      queryClient.invalidateQueries({ queryKey: ['actions'] })
    },
    onError: (err) => setError(err instanceof Error ? err.message : 'Update failed'),
  })

  const deleteMutation = useMutation({
    mutationFn: (id: string) => api(`/api/actions/${id}`, { method: 'DELETE' }),
    onSuccess: () => {
      setDeletingAction(null)
      setSelectedActionId(null)
      setSelectedRunId(null)
      queryClient.invalidateQueries({ queryKey: ['actions'] })
      queryClient.invalidateQueries({ queryKey: ['action-runs'] })
    },
    onError: (err) => setError(err instanceof Error ? err.message : 'Delete failed'),
  })

  const runMutation = useMutation({
    mutationFn: (id: string) => api<ActionRun>(`/api/actions/${id}/run`, { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: (run) => {
      setSelectedRunId(run.id)
      setSelectedActionId(run.action_id)
      showToast('success', 'Run started')
      queryClient.invalidateQueries({ queryKey: ['action-runs'] })
    },
    onError: (err) => {
      const message = errorMessage(err, 'Run failed')
      setError(message)
      showToast('error', message)
    },
  })

  const stopMutation = useMutation({
    mutationFn: (id: string) => api<ActionRun>(`/api/action-runs/${id}/stop`, { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: () => {
      showToast('success', 'Run stopped')
      queryClient.invalidateQueries({ queryKey: ['action-runs'] })
    },
    onError: (err) => {
      const message = errorMessage(err, 'Stop failed')
      setError(message)
      showToast('error', message)
    },
  })

  const restartMutation = useMutation({
    mutationFn: (id: string) => api<ActionRun>(`/api/action-runs/${id}/restart`, { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: (run) => {
      setSelectedRunId(run.id)
      setSelectedActionId(run.action_id)
      showToast('success', 'Run restarted')
      queryClient.invalidateQueries({ queryKey: ['action-runs'] })
    },
    onError: (err) => {
      const message = errorMessage(err, 'Restart failed')
      setError(message)
      showToast('error', message)
    },
  })

  const clearLogsMutation = useMutation({
    mutationFn: (id: string) => api<ActionRun>(`/api/action-runs/${id}/clear-logs`, { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: () => {
      showToast('success', 'Logs cleared')
      queryClient.invalidateQueries({ queryKey: ['action-runs'] })
    },
    onError: (err) => {
      const message = errorMessage(err, 'Clear logs failed')
      setError(message)
      showToast('error', message)
    },
  })

  const createPm2Mutation = useMutation({
    mutationFn: (payload: ReturnType<typeof pm2Payload>) =>
      api('/api/pm2/processes', { method: 'POST', body: JSON.stringify(payload) }),
    onSuccess: () => {
      setCreatingPm2(false)
      setPm2Form(emptyPm2Form)
      queryClient.invalidateQueries({ queryKey: ['pm2-processes'] })
    },
    onError: (err) => setError(err instanceof Error ? err.message : 'Create PM2 task failed'),
  })

  const pm2ActionMutation = useMutation({
    mutationFn: ({ id, action }: { id: number; action: 'start' | 'stop' | 'restart' | 'reload' }) =>
      api(`/api/pm2/processes/${id}/${action}`, { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: (_, variables) => {
      showToast('success', pm2ActionSuccessMessage(variables.action))
      queryClient.invalidateQueries({ queryKey: ['pm2-processes'] })
    },
    onError: (err) => {
      const message = errorMessage(err, 'PM2 action failed')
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
    onError: (err) => setError(err instanceof Error ? err.message : 'Delete PM2 process failed'),
  })

  const flushPm2Mutation = useMutation({
    mutationFn: () => api('/api/pm2/logs/flush', { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: () => {
      setPm2LogsByProcess({})
      showToast('success', 'PM2 logs flushed')
      queryClient.invalidateQueries({ queryKey: ['pm2-processes'] })
    },
    onError: (err) => {
      const message = errorMessage(err, 'Flush PM2 logs failed')
      setError(message)
      showToast('error', message)
    },
  })

  const flushPm2ProcessLogsMutation = useMutation({
    mutationFn: (id: number) => api(`/api/pm2/processes/${id}/logs/flush`, { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: (_, id) => {
      setPm2LogsByProcess((current) => ({ ...current, [id]: [] }))
      showToast('success', 'PM2 process logs flushed')
      queryClient.invalidateQueries({ queryKey: ['pm2-processes'] })
    },
    onError: (err) => {
      const message = errorMessage(err, 'Flush PM2 logs failed')
      setError(message)
      showToast('error', message)
    },
  })

  const savePm2Mutation = useMutation({
    mutationFn: () => api('/api/pm2/save', { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: () => {
      showToast('success', 'PM2 state saved')
      queryClient.invalidateQueries({ queryKey: ['pm2-processes'] })
    },
    onError: (err) => {
      const message = errorMessage(err, 'Save PM2 failed')
      setError(message)
      showToast('error', message)
    },
  })

  function latestRun(actionId: string) {
    return runs
      .filter((run) => run.action_id === actionId)
      .sort((a, b) => new Date(b.started_at).getTime() - new Date(a.started_at).getTime())[0]
  }

  const expandedRun = runs.find((run) => run.id === expandedRunId)
  const runningActionsCount = actions.filter((action) => latestRun(action.id)?.status === 'running').length
  const runningPm2Count = pm2Processes.filter((process) => process.status === 'online').length
  const pm2Statuses = useMemo(
    () => Array.from(new Set(pm2Processes.map((process) => process.status))).sort(),
    [pm2Processes],
  )
  const normalizedSearchQuery = searchQuery.trim().toLowerCase()

  const visibleActions = actions.filter((action) => {
    const group = groupName(action.group)
    const status = latestRun(action.id)?.status ?? 'not_run'
    const groupMatches = !selectedGroups.length || selectedGroups.includes(group)
    const statusMatches = !selectedStatuses.length || selectedStatuses.includes(status)
    return groupMatches && statusMatches && actionMatchesSearch(action, normalizedSearchQuery)
  })

  const visiblePm2Processes = pm2Processes.filter((process) => {
    const statusMatches = !selectedPm2Statuses.length || selectedPm2Statuses.includes(process.status)
    return statusMatches && pm2ProcessMatchesSearch(process, normalizedSearchQuery)
  })
  const visiblePm2ProcessIds = visiblePm2Processes.map((process) => process.id).join(',')
  const actionLogScrollKey = visibleActions
    .map((action) => {
      const run = latestRun(action.id)
      return `${action.id}:${run?.id ?? ''}:${run?.logs.length ?? 0}`
    })
    .join('|')
  const pm2LogScrollKey = visiblePm2Processes
    .map((process) => `${process.id}:${pm2LogsByProcess[process.id]?.length ?? 0}`)
    .join('|')

  useEffect(() => {
    if (!isAuthenticated) return
    const sources = visiblePm2Processes.map((process) => {
      const source = new EventSource(`/api/pm2/processes/${process.id}/logs/events`)
      setPm2LogsByProcess((current) => ({ ...current, [process.id]: [] }))
      source.onmessage = (event) => {
        try {
          const item = JSON.parse(event.data) as Pm2LogEvent
          setPm2LogsByProcess((current) => ({
            ...current,
            [process.id]: [...(current[process.id] ?? []).slice(-499), item],
          }))
        } catch {
          setPm2LogsByProcess((current) => ({
            ...current,
            [process.id]: [...(current[process.id] ?? []).slice(-499), { stream: 'error', data: event.data }],
          }))
        }
      }
      source.onerror = () => source.close()
      return source
    })
    return () => sources.forEach((source) => source.close())
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isAuthenticated, visiblePm2ProcessIds])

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

  function toggleGroup(group: string) {
    setSelectedGroups((current) => (current.includes(group) ? current.filter((item) => item !== group) : [...current, group]))
  }

  function toggleStatus(status: ActionStatusFilter) {
    setSelectedStatuses((current) => (current.includes(status) ? current.filter((item) => item !== status) : [...current, status]))
  }

  function togglePm2Status(status: string) {
    setSelectedPm2Statuses((current) => (current.includes(status) ? current.filter((item) => item !== status) : [...current, status]))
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
    const group = selectedGroups[0] ?? 'default'
    setEditingAction({ id: '', name: '', group, env: {}, command: '' })
    setForm({ ...emptyForm, group })
  }

  function openCreatePm2() {
    setError(null)
    setCreatingPm2(true)
    setPm2Form(emptyPm2Form)
  }

  function openEdit(action: ActionDefinition) {
    setError(null)
    setEditingAction(action)
    setForm(formFromAction(action))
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

  const loginMutation = useMutation({
    mutationFn: (token: string) => login(token),
    onSuccess: () => {
      setAuthToken('')
      setError(null)
      queryClient.invalidateQueries({ queryKey: ['auth-status'] })
      queryClient.invalidateQueries({ queryKey: ['actions'] })
      queryClient.invalidateQueries({ queryKey: ['action-runs'] })
      queryClient.invalidateQueries({ queryKey: ['pm2-processes'] })
    },
    onError: (err) => setError(errorMessage(err, 'Login failed')),
  })

  const logoutMutation = useMutation({
    mutationFn: logout,
    onSuccess: () => {
      setSelectedRunId(null)
      setSelectedActionId(null)
      setExpandedRunId(null)
      setExpandedPm2Process(null)
      setPm2LogsByProcess({})
      queryClient.setQueryData(['auth-status'], { enabled: true, authenticated: false })
      queryClient.removeQueries({ queryKey: ['actions'] })
      queryClient.removeQueries({ queryKey: ['action-runs'] })
      queryClient.removeQueries({ queryKey: ['pm2-processes'] })
    },
    onError: (err) => setError(errorMessage(err, 'Logout failed')),
  })

  function submitLogin(event: React.FormEvent) {
    event.preventDefault()
    setError(null)
    loginMutation.mutate(authToken)
  }

  if (authQuery.isLoading) {
    return (
      <main className="flex min-h-screen items-center justify-center bg-background px-4 text-foreground">
        <div className="text-sm text-muted-foreground">Loading</div>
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
              <p className="text-sm font-medium text-primary">Aione CLI</p>
              <h1 className="text-xl font-semibold tracking-tight">Control Center</h1>
            </div>
          </div>
          <label htmlFor="auth-token" className="mb-2 block text-sm font-medium">
            Auth token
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
            {loginMutation.isPending ? 'Signing in' : 'Sign in'}
          </Button>
        </form>
      </main>
    )
  }

  return (
    <main className="min-h-screen bg-background text-foreground transition-colors duration-300">
      <ToastStack toasts={toasts} />
      <section className="mx-auto flex min-h-screen max-w-7xl flex-col gap-5 px-4 py-5">
        <header className="flex flex-wrap items-center justify-between gap-3 border-b pb-4">
          <div className="flex-shrink-0">
            <p className="text-sm font-medium text-primary">Aione CLI</p>
            <h1 className="text-2xl font-semibold tracking-tight">Control Center</h1>
          </div>
          <div className="relative order-3 w-full sm:order-none sm:mx-auto sm:max-w-xl">
            <label htmlFor="global-search" className="sr-only">
              Search
            </label>
            <Search className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-muted-foreground" />
            <Input
              id="global-search"
              value={searchQuery}
              onChange={(event) => setSearchQuery(event.target.value)}
              placeholder="Search name, cmd, cwd, env"
              className="h-10 pl-10 pr-10"
            />
            {searchQuery && (
              <Button
                type="button"
                variant="ghost"
                className="absolute right-1 top-1/2 h-8 w-8 -translate-y-1/2 px-0 text-muted-foreground hover:text-foreground"
                onClick={() => setSearchQuery('')}
                aria-label="Clear search"
                title="Clear search"
              >
                <X className="h-4 w-4" />
              </Button>
            )}
          </div>
          <div className="flex items-center gap-2">
            {authQuery.data?.enabled && (
              <Button
                variant="ghost"
                className="h-9 w-9 px-0"
                onClick={() => logoutMutation.mutate()}
                disabled={logoutMutation.isPending}
                aria-label="Sign out"
                title="Sign out"
              >
                <LogOut className="h-5 w-5" />
              </Button>
            )}
            <Button
              variant="ghost"
              className="h-9 w-9 px-0"
              onClick={toggleTheme}
              aria-label="Toggle theme"
              title={theme === 'light' ? 'Switch to dark mode' : 'Switch to light mode'}
            >
              {theme === 'light' ? <Moon className="h-5 w-5" /> : <Sun className="h-5 w-5" />}
            </Button>
          </div>
        </header>

        <TabsList className="border-b pb-4">
          <TabsTrigger active={activePanel === 'actions'} className="relative pr-6" onClick={() => setActivePanel('actions')}>
            Actions
            <span className="absolute -right-2 -top-2 flex h-5 min-w-5 items-center justify-center rounded-full border border-background bg-primary px-1 text-[11px] font-semibold leading-none text-primary-foreground">
              {runningActionsCount}
            </span>
          </TabsTrigger>
          <TabsTrigger active={activePanel === 'pm2'} className="relative pr-6" onClick={() => setActivePanel('pm2')}>
            PM2
            <span className="absolute -right-2 -top-2 flex h-5 min-w-5 items-center justify-center rounded-full border border-background bg-emerald-500 px-1 text-[11px] font-semibold leading-none text-white dark:bg-emerald-300 dark:text-slate-950">
              {runningPm2Count}
            </span>
          </TabsTrigger>
        </TabsList>

        {activePanel === 'actions' && (
          <ActionsPanel
            actions={actions}
            visibleActions={visibleActions}
            groups={groups}
            selectedGroups={selectedGroups}
            selectedStatuses={selectedStatuses}
            actionsLoadFailed={actionsQuery.isError}
            logRefs={logRefs}
            stickyLogRefs={stickyLogRefs}
            clearLogsPending={clearLogsMutation.isPending}
            latestRun={latestRun}
            onOpenCreate={openCreate}
            onToggleGroup={toggleGroup}
            onClearGroups={() => setSelectedGroups([])}
            onToggleStatus={toggleStatus}
            onClearStatuses={() => setSelectedStatuses([])}
            onSelectAction={(action, run) => {
              setSelectedActionId(action.id)
              if (run) setSelectedRunId(run.id)
            }}
            onEditAction={openEdit}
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
          />
        )}

        {activePanel === 'pm2' && (
          <Pm2Panel
            visibleProcesses={visiblePm2Processes}
            pm2Statuses={pm2Statuses}
            selectedStatuses={selectedPm2Statuses}
            pm2LoadFailed={pm2Query.isError}
            logsByProcess={pm2LogsByProcess}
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
            onClearStatuses={() => setSelectedPm2Statuses([])}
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
          />
        )}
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
      <ActionLogsDialog
        open={expandedRunId !== null}
        run={expandedRun}
        clearLogsPending={clearLogsMutation.isPending}
        onClose={() => setExpandedRunId(null)}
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
      <Pm2LogsDialog
        process={expandedPm2Process}
        logs={expandedPm2Process ? pm2LogsByProcess[expandedPm2Process.id] ?? [] : []}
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
    </main>
  )
}
