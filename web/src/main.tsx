import { QueryClient, QueryClientProvider, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import React, { useEffect, useMemo, useState } from 'react'
import ReactDOM from 'react-dom/client'
import Pencil from 'lucide-react/dist/esm/icons/pencil'
import Play from 'lucide-react/dist/esm/icons/play'
import Plus from 'lucide-react/dist/esm/icons/plus'
import RefreshCw from 'lucide-react/dist/esm/icons/refresh-cw'
import Square from 'lucide-react/dist/esm/icons/square'
import Terminal from 'lucide-react/dist/esm/icons/terminal'
import Trash2 from 'lucide-react/dist/esm/icons/trash-2'
import { Badge } from './components/ui/badge'
import { Button } from './components/ui/button'
import { Card } from './components/ui/card'
import { Dialog } from './components/ui/dialog'
import { Input } from './components/ui/input'
import { TabsList, TabsTrigger } from './components/ui/tabs'
import { Textarea } from './components/ui/textarea'
import './styles.css'

type ActionDefinition = {
  id: string
  name: string
  group: string
  type?: 'shell'
  action_type?: 'shell'
  cwd?: string
  env: Record<string, string>
  command: string
}

type ActionRunStatus = 'running' | 'exited' | 'failed' | 'stopped'

type ActionRunEvent = {
  run_id: string
  action_id: string
  kind: 'log' | 'status'
  stream: string
  data: string
  status?: ActionRunStatus
  created_at: string
}

type ActionRun = {
  id: string
  action_id: string
  action_name: string
  group: string
  rendered_command: string
  cwd?: string
  status: ActionRunStatus
  exit_code?: number
  started_at: string
  finished_at?: string
  logs: ActionRunEvent[]
}

type ActionFormState = {
  name: string
  group: string
  cwd: string
  envText: string
  command: string
}

const emptyForm: ActionFormState = {
  name: '',
  group: 'default',
  cwd: '',
  envText: '',
  command: '',
}

async function api<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await fetch(path, {
    headers: { 'content-type': 'application/json', ...(init?.headers ?? {}) },
    ...init,
  })
  if (!response.ok) {
    const text = await response.text()
    throw new Error(text || response.statusText)
  }
  return response.json()
}

function groupName(group?: string) {
  return group?.trim() || 'default'
}

function formFromAction(action?: ActionDefinition): ActionFormState {
  if (!action) return emptyForm
  return {
    name: action.name,
    group: groupName(action.group),
    cwd: action.cwd ?? '',
    envText: Object.entries(action.env ?? {})
      .map(([key, value]) => `${key}=${value}`)
      .join('\n'),
    command: action.command,
  }
}

function envFromText(text: string) {
  return text
    .split('\n')
    .map((line) => line.trim())
    .filter(Boolean)
    .reduce<Record<string, string>>((env, line) => {
      const index = line.indexOf('=')
      if (index > 0) {
        env[line.slice(0, index).trim()] = line.slice(index + 1)
      }
      return env
    }, {})
}

function actionPayload(form: ActionFormState) {
  return {
    name: form.name.trim(),
    group: groupName(form.group),
    cwd: form.cwd.trim() || undefined,
    env: envFromText(form.envText),
    type: 'shell',
    command: form.command,
  }
}

function statusTone(status: ActionRunStatus | 'not_run') {
  if (status === 'running') return 'running'
  if (status === 'exited') return 'success'
  if (status === 'failed') return 'danger'
  if (status === 'stopped') return 'warning'
  return 'default'
}

function App() {
  const queryClient = useQueryClient()
  const actionsQuery = useQuery({
    queryKey: ['actions'],
    queryFn: () => api<ActionDefinition[]>('/api/actions'),
  })
  const runsQuery = useQuery({
    queryKey: ['action-runs'],
    queryFn: () => api<ActionRun[]>('/api/action-runs'),
    refetchInterval: 2000,
  })
  const actions = actionsQuery.data ?? []
  const runs = runsQuery.data ?? []
  const groups = useMemo(() => {
    const names = Array.from(new Set(actions.map((action) => groupName(action.group)))).sort()
    return names.length ? names : ['default']
  }, [actions])
  const [activeGroup, setActiveGroup] = useState('default')
  const [selectedRunId, setSelectedRunId] = useState<string | null>(null)
  const [selectedActionId, setSelectedActionId] = useState<string | null>(null)
  const [editingAction, setEditingAction] = useState<ActionDefinition | null>(null)
  const [form, setForm] = useState<ActionFormState>(emptyForm)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    if (!groups.includes(activeGroup)) setActiveGroup(groups[0])
  }, [activeGroup, groups])

  useEffect(() => {
    if (!selectedRunId) return
    const source = new EventSource(`/api/action-runs/${selectedRunId}/events`)
    source.onmessage = () => {
      queryClient.invalidateQueries({ queryKey: ['action-runs'] })
    }
    source.onerror = () => source.close()
    return () => source.close()
  }, [queryClient, selectedRunId])

  const createMutation = useMutation({
    mutationFn: (payload: ReturnType<typeof actionPayload>) =>
      api<ActionDefinition>('/api/actions', { method: 'POST', body: JSON.stringify(payload) }),
    onSuccess: (action) => {
      setEditingAction(null)
      setActiveGroup(groupName(action.group))
      queryClient.invalidateQueries({ queryKey: ['actions'] })
    },
    onError: (err) => setError(err instanceof Error ? err.message : 'Create failed'),
  })

  const updateMutation = useMutation({
    mutationFn: ({ id, payload }: { id: string; payload: ReturnType<typeof actionPayload> }) =>
      api<ActionDefinition>(`/api/actions/${id}`, { method: 'PUT', body: JSON.stringify(payload) }),
    onSuccess: (action) => {
      setEditingAction(null)
      setActiveGroup(groupName(action.group))
      queryClient.invalidateQueries({ queryKey: ['actions'] })
    },
    onError: (err) => setError(err instanceof Error ? err.message : 'Update failed'),
  })

  const deleteMutation = useMutation({
    mutationFn: (id: string) => api(`/api/actions/${id}`, { method: 'DELETE' }),
    onSuccess: () => {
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
      queryClient.invalidateQueries({ queryKey: ['action-runs'] })
    },
    onError: (err) => setError(err instanceof Error ? err.message : 'Run failed'),
  })

  const stopMutation = useMutation({
    mutationFn: (id: string) => api<ActionRun>(`/api/action-runs/${id}/stop`, { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: ['action-runs'] }),
    onError: (err) => setError(err instanceof Error ? err.message : 'Stop failed'),
  })

  const restartMutation = useMutation({
    mutationFn: (id: string) => api<ActionRun>(`/api/action-runs/${id}/restart`, { method: 'POST', body: JSON.stringify({}) }),
    onSuccess: (run) => {
      setSelectedRunId(run.id)
      setSelectedActionId(run.action_id)
      queryClient.invalidateQueries({ queryKey: ['action-runs'] })
    },
    onError: (err) => setError(err instanceof Error ? err.message : 'Restart failed'),
  })

  const visibleActions = actions.filter((action) => groupName(action.group) === activeGroup)
  const selectedRun = runs.find((run) => run.id === selectedRunId)
  const selectedAction = actions.find((action) => action.id === selectedActionId) ?? visibleActions[0]
  const logs = selectedRun?.logs ?? []

  function latestRun(actionId: string) {
    return runs.find((run) => run.action_id === actionId)
  }

  function openCreate() {
    setError(null)
    setEditingAction({ id: '', name: '', group: activeGroup, env: {}, command: '' })
    setForm({ ...emptyForm, group: activeGroup })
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

  return (
    <main className="min-h-screen bg-slate-950 text-slate-100">
      <section className="mx-auto flex min-h-screen max-w-7xl flex-col gap-5 px-4 py-5">
        <header className="flex flex-wrap items-center justify-between gap-3 border-b border-slate-800 pb-4">
          <div>
            <p className="text-sm font-medium text-cyan-300">Aione CLI</p>
            <h1 className="text-2xl font-semibold tracking-tight">Actions</h1>
          </div>
          <Button onClick={openCreate}>
            <Plus className="h-4 w-4" />
            Add Action
          </Button>
        </header>

        <TabsList className="border-b border-slate-800 pb-3">
          {groups.map((group) => (
            <TabsTrigger key={group} active={group === activeGroup} onClick={() => setActiveGroup(group)}>
              {group}
            </TabsTrigger>
          ))}
        </TabsList>

        <div className="grid min-h-0 flex-1 gap-4 lg:grid-cols-[minmax(0,1fr)_minmax(360px,0.85fr)]">
          <section className="grid content-start gap-3 md:grid-cols-2 xl:grid-cols-3">
            {visibleActions.map((action) => {
              const run = latestRun(action.id)
              const status = run?.status ?? 'not_run'
              const isRunning = status === 'running'
              return (
                <Card
                  key={action.id}
                  className="flex min-h-56 flex-col gap-3"
                  onClick={() => {
                    setSelectedActionId(action.id)
                    if (run) setSelectedRunId(run.id)
                  }}
                >
                  <div className="flex items-start justify-between gap-3">
                    <div className="min-w-0">
                      <h2 className="truncate text-base font-semibold text-slate-100">{action.name}</h2>
                      <p className="mt-1 truncate text-xs text-slate-400">{action.id}</p>
                    </div>
                    <Badge tone={statusTone(status)}>{status}</Badge>
                  </div>
                  <pre className="min-h-16 overflow-hidden rounded-md bg-slate-950 p-3 text-xs text-slate-300">{action.command}</pre>
                  <div className="space-y-1 text-xs text-slate-400">
                    <p className="truncate">cwd: {action.cwd || '-'}</p>
                    <p className="truncate">env: {Object.keys(action.env ?? {}).length ? Object.keys(action.env).join(', ') : '-'}</p>
                  </div>
                  <div className="mt-auto flex flex-wrap gap-2">
                    <Button onClick={(event) => { event.stopPropagation(); runMutation.mutate(action.id) }} disabled={isRunning}>
                      <Play className="h-4 w-4" />
                      Run
                    </Button>
                    <Button
                      variant="secondary"
                      onClick={(event) => {
                        event.stopPropagation()
                        run ? restartMutation.mutate(run.id) : runMutation.mutate(action.id)
                      }}
                    >
                      <RefreshCw className="h-4 w-4" />
                      Restart
                    </Button>
                    <Button
                      variant="outline"
                      onClick={(event) => {
                        event.stopPropagation()
                        if (run) stopMutation.mutate(run.id)
                      }}
                      disabled={!isRunning || !run}
                    >
                      <Square className="h-4 w-4" />
                      Stop
                    </Button>
                    <Button variant="ghost" className="h-9 w-9 px-0" onClick={(event) => { event.stopPropagation(); openEdit(action) }} aria-label="Edit action">
                      <Pencil className="h-4 w-4" />
                    </Button>
                    <Button
                      variant="ghost"
                      className="h-9 w-9 px-0 text-rose-300 hover:text-rose-100"
                      onClick={(event) => {
                        event.stopPropagation()
                        deleteMutation.mutate(action.id)
                      }}
                      aria-label="Delete action"
                    >
                      <Trash2 className="h-4 w-4" />
                    </Button>
                  </div>
                </Card>
              )
            })}
            {!visibleActions.length && (
              <Card className="md:col-span-2 xl:col-span-3">
                <p className="text-sm text-slate-400">No actions in this group.</p>
              </Card>
            )}
          </section>

          <Card className="flex min-h-[420px] flex-col p-0">
            <div className="flex items-center justify-between border-b border-slate-800 px-4 py-3">
              <div className="min-w-0">
                <h2 className="flex items-center gap-2 truncate text-base font-semibold">
                  <Terminal className="h-4 w-4 text-cyan-300" />
                  {selectedRun?.action_name ?? selectedAction?.name ?? 'Logs'}
                </h2>
                <p className="mt-1 truncate text-xs text-slate-400">{selectedRun?.rendered_command ?? selectedAction?.command ?? 'Select an action'}</p>
              </div>
              <Badge tone={statusTone(selectedRun?.status ?? 'not_run')}>{selectedRun?.status ?? 'not_run'}</Badge>
            </div>
            <div className="min-h-0 flex-1 overflow-auto bg-slate-950 p-4 font-mono text-xs">
              {logs.length ? (
                logs.map((event, index) => (
                  <div key={`${event.created_at}-${index}`} className={event.stream === 'stderr' ? 'text-rose-300' : event.kind === 'status' ? 'text-amber-200' : 'text-slate-300'}>
                    <span className="text-slate-600">{new Date(event.created_at).toLocaleTimeString()} </span>
                    <span className="text-slate-500">[{event.stream}] </span>
                    {event.data}
                  </div>
                ))
              ) : (
                <p className="text-slate-500">No log output yet.</p>
              )}
            </div>
          </Card>
        </div>
      </section>

      <Dialog open={editingAction !== null} title={editingAction?.id ? 'Edit Action' : 'Add Action'} onClose={() => setEditingAction(null)}>
        <form className="space-y-4" onSubmit={submitForm}>
          {error && <div className="rounded-md border border-rose-400/40 bg-rose-400/10 p-3 text-sm text-rose-100">{error}</div>}
          <div className="grid gap-3 md:grid-cols-2">
            <label className="space-y-1 text-sm text-slate-300">
              <span>Name</span>
              <Input value={form.name} onChange={(event) => setForm({ ...form, name: event.target.value })} required />
            </label>
            <label className="space-y-1 text-sm text-slate-300">
              <span>Group</span>
              <Input value={form.group} onChange={(event) => setForm({ ...form, group: event.target.value })} />
            </label>
          </div>
          <label className="space-y-1 text-sm text-slate-300">
            <span>Working Directory</span>
            <Input value={form.cwd} onChange={(event) => setForm({ ...form, cwd: event.target.value })} placeholder="/path/to/project" />
          </label>
          <label className="space-y-1 text-sm text-slate-300">
            <span>Environment Variables</span>
            <Textarea value={form.envText} onChange={(event) => setForm({ ...form, envText: event.target.value })} placeholder={'KEY=value\nPORT=3000'} />
          </label>
          <label className="space-y-1 text-sm text-slate-300">
            <span>Operation Type</span>
            <Input value="shell" disabled />
          </label>
          <label className="space-y-1 text-sm text-slate-300">
            <span>Shell Command</span>
            <Textarea value={form.command} onChange={(event) => setForm({ ...form, command: event.target.value })} required />
          </label>
          <div className="flex justify-end gap-2">
            <Button type="button" variant="ghost" onClick={() => setEditingAction(null)}>
              Cancel
            </Button>
            <Button type="submit" disabled={createMutation.isPending || updateMutation.isPending}>
              Save
            </Button>
          </div>
        </form>
      </Dialog>
    </main>
  )
}

ReactDOM.createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <QueryClientProvider client={new QueryClient()}>
      <App />
    </QueryClientProvider>
  </React.StrictMode>,
)
