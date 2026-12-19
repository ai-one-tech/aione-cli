// web/src/features/runner/RunnerModulePage.tsx
import { useEffect, useMemo, useState, type ReactNode } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import Loader2 from 'lucide-react/dist/esm/icons/loader-2'
import RefreshCw from 'lucide-react/dist/esm/icons/refresh-cw'
import Pencil from 'lucide-react/dist/esm/icons/pencil'
import Pause from 'lucide-react/dist/esm/icons/pause'
import Play from 'lucide-react/dist/esm/icons/play'
import RotateCcw from 'lucide-react/dist/esm/icons/rotate-ccw'
import RotateCw from 'lucide-react/dist/esm/icons/rotate-cw'
import { Badge } from '../../components/ui/badge'
import { Button } from '../../components/ui/button'
import { Card } from '../../components/ui/card'
import { Dialog } from '../../components/ui/dialog'
import { Pagination } from '../../components/ui/pagination'
import { Input } from '../../components/ui/input'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '../../components/ui/table'
import { useI18n } from '../../i18n'
import { pushToast } from '../../lib/toast'
import { cn } from '../../lib/utils'
import { runnerApi, type RunnerInfo, type RunnerState, type RunnerTask } from './api'

type Tab = 'overview' | 'report' | 'tasks' | 'events'

const keys = {
  info: ['runner', 'info'] as const,
  events: ['runner', 'events'] as const,
  tasks: ['runner', 'tasks'] as const,
}

const stateTone: Record<RunnerState | 'unknown', 'success' | 'running' | 'danger' | 'warning' | 'default'> = {
  online: 'success',
  connecting: 'running',
  offline: 'danger',
  paused: 'warning',
  unknown: 'default',
}

const TASK_PAGE_SIZE = 20

function fmtTime(value?: string | null) {
  if (!value) return '—'
  const d = new Date(value)
  return Number.isNaN(d.getTime()) ? value : d.toLocaleString()
}

function fmtDuration(ms: number) {
  return ms < 1000 ? `${ms}ms` : `${(ms / 1000).toFixed(1)}s`
}

function Field({ label, children, mono }: { label: string; children: ReactNode; mono?: boolean }) {
  return (
    <div className="min-w-0">
      <div className="text-xs text-muted-foreground">{label}</div>
      <div className={mono ? 'break-all font-mono text-xs' : 'break-all text-sm'}>{children}</div>
    </div>
  )
}

export function RunnerModulePage() {
  const { t } = useI18n()
  const qc = useQueryClient()
  const [editing, setEditing] = useState(false)
  const [taskId, setTaskId] = useState<string | null>(null)
  const [tab, setTab] = useState<Tab>('overview')

  const infoQuery = useQuery({ queryKey: keys.info, queryFn: runnerApi.get, refetchInterval: 3000 })
  const eventsQuery = useQuery({ queryKey: keys.events, queryFn: () => runnerApi.events(), refetchInterval: 3000 })
  const tasksQuery = useQuery({ queryKey: keys.tasks, queryFn: () => runnerApi.tasks(200), refetchInterval: 5000 })

  const refreshAll = () => qc.invalidateQueries({ queryKey: ['runner'] })

  const control = useMutation({
    mutationFn: (action: 'start' | 'restart' | 'pause' | 'resume') => runnerApi[action](),
    onSuccess: () => {
      pushToast('success', t('runner.actions.ok'))
      // 命令由 Runner 进程每秒轮询处理（start 则直接拉起任务），稍等后刷新状态。
      setTimeout(refreshAll, 1500)
    },
    onError: (err) => pushToast('error', err instanceof Error ? err.message : t('runner.actions.failed')),
  })

  const info = infoQuery.data
  const status = info?.status ?? null
  const stateKey: RunnerState | 'unknown' = info?.alive && status ? status.state : 'unknown'
  const busy = control.isPending

  return (
    <section className="flex min-h-0 flex-1 flex-col gap-4">
      <div className="flex shrink-0 flex-wrap items-start justify-between gap-3">
        <div>
          <h2 className="text-lg font-semibold">{t('runner.title')}</h2>
          <p className="text-xs text-muted-foreground">{t('runner.subtitle')}</p>
        </div>
        {info?.configured && (
          <div className="flex flex-wrap items-center gap-2">
            <Button variant="outline" onClick={refreshAll} title={t('runner.refresh')}>
              <RefreshCw className="mr-1.5 h-3.5 w-3.5 text-sky-500" />
              {t('runner.refresh')}
            </Button>
            <Button variant="outline" onClick={() => setEditing(true)}>
              <Pencil className="mr-1.5 h-3.5 w-3.5 text-violet-500" />
              {t('runner.actions.edit')}
            </Button>
            {!info.alive && (
              <Button
                variant="outline"
                disabled={busy}
                title={t('runner.actions.startHint')}
                onClick={() => control.mutate('start')}
              >
                <Play className="mr-1.5 h-3.5 w-3.5 text-emerald-500" />
                {t('runner.actions.start')}
              </Button>
            )}
            {info.alive && !info.paused && (
              <Button
                variant="outline"
                disabled={busy}
                title={t('runner.actions.restartHint')}
                onClick={() => control.mutate('restart')}
              >
                <RotateCw className="mr-1.5 h-3.5 w-3.5 text-amber-500" />
                {t('runner.actions.restart')}
              </Button>
            )}
            {info.alive && info.paused && (
              <Button
                disabled={busy}
                title={t('runner.actions.resumeHint')}
                onClick={() => control.mutate('resume')}
              >
                <Play className="mr-1.5 h-3.5 w-3.5" />
                {t('runner.actions.resume')}
              </Button>
            )}
            {info.alive && !info.paused && (
              <Button
                variant="outline"
                disabled={busy}
                title={t('runner.actions.pauseHint')}
                onClick={() => control.mutate('pause')}
              >
                <Pause className="mr-1.5 h-3.5 w-3.5 text-rose-500" />
                {t('runner.actions.pause')}
              </Button>
            )}
          </div>
        )}
      </div>

      {infoQuery.isLoading && (
        <div className="flex items-center gap-2 text-sm text-muted-foreground">
          <Loader2 className="h-4 w-4 animate-spin" />
        </div>
      )}

      {info && !info.configured && (
        <Card className="text-sm text-muted-foreground">{t('runner.notConfigured')}</Card>
      )}

      {info?.configured && !info.alive && (
        <Card className="border-amber-400/40 bg-amber-500/10 text-sm text-amber-700 dark:text-amber-400">
          {t('runner.notAlive')}
        </Card>
      )}

      {info?.configured && (
        <div className="flex shrink-0 gap-1 border-b">
          {(
            [
              ['overview', t('runner.tabs.overview')],
              ['report', t('runner.tabs.report')],
              ['tasks', t('runner.tabs.tasks')],
              ['events', t('runner.tabs.events')],
            ] as [Tab, string][]
          ).map(([id, label]) => {
            const active = tab === id
            return (
              <button
                key={id}
                type="button"
                onClick={() => setTab(id)}
                aria-current={active ? 'page' : undefined}
                className={cn(
                  'relative rounded-t-md px-3 py-1.5 text-xs transition-colors',
                  active ? 'font-medium text-foreground' : 'text-muted-foreground hover:text-foreground',
                )}
              >
                {label}
                {active && (
                  <span aria-hidden className="absolute inset-x-2 bottom-0 h-0.5 translate-y-px rounded-full bg-primary" />
                )}
              </button>
            )
          })}
        </div>
      )}

      {info?.configured && tab === 'overview' && (
        <div className="grid min-h-0 gap-4 overflow-auto lg:grid-cols-2">
          <Card className="space-y-3">
            <h3 className="text-sm font-semibold">{t('runner.info.title')}</h3>
            <div className="grid gap-3 sm:grid-cols-2">
              <Field label={t('runner.info.workerId')} mono>
                {info.identity?.worker_id || t('runner.info.none')}
              </Field>
              <Field label={t('runner.info.machineId')} mono>
                {info.identity?.machine_id}
              </Field>
              <Field label={t('runner.info.workspaceId')} mono>
                {info.identity?.workspace_id}
              </Field>
              <Field label={t('runner.info.token')} mono>
                {info.identity?.token_set ? info.identity.token_masked : t('runner.info.tokenUnset')}
              </Field>
              <Field label={t('runner.info.serverUrl')}>{info.identity?.server_url}</Field>
              <Field label={t('runner.info.wsEndpoint')} mono>
                {status?.ws_endpoint || t('runner.info.none')}
              </Field>
              <Field label={t('runner.info.version')}>{info.runner_version}</Field>
              <Field label={t('runner.info.pid')}>{status?.pid || t('runner.info.none')}</Field>
              <Field label={t('runner.info.startedAt')}>{fmtTime(status?.started_at)}</Field>
            </div>
          </Card>

          <Card className="space-y-3">
            <div className="flex items-center justify-between">
              <h3 className="text-sm font-semibold">{t('runner.status.title')}</h3>
              <Badge tone={stateTone[stateKey]}>{t(`runner.state.${stateKey}`)}</Badge>
            </div>
            <div className="grid gap-3 sm:grid-cols-2">
              <Field label={t('runner.status.connectedAt')}>{fmtTime(status?.connected_at)}</Field>
              <Field label={t('runner.status.lastHeartbeat')}>{fmtTime(status?.last_heartbeat_at)}</Field>
              <Field label={t('runner.status.heartbeatCount')}>{status?.heartbeat_count ?? 0}</Field>
              <Field label={t('runner.status.heartbeatInterval')}>
                {t('runner.status.seconds', { n: info.heartbeat_interval_secs })}
              </Field>
              <Field label={t('runner.status.lastScan')}>{fmtTime(status?.last_scan_at)}</Field>
              <Field label={t('runner.status.reconnectCount')}>{status?.reconnect_count ?? 0}</Field>
            </div>
            {status?.last_error && (
              <Field label={t('runner.status.lastError')}>
                <span className="text-rose-600 dark:text-rose-400">{status.last_error}</span>
              </Field>
            )}
          </Card>

        </div>
      )}

      {info?.configured && tab === 'report' && (
          <Card className="space-y-3">
            <h3 className="text-sm font-semibold">{t('runner.report.title')}</h3>
            <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
              <Field label={t('runner.report.computerName')}>{info.report.computer_name || '—'}</Field>
              <Field label={t('runner.report.os')}>
                {[info.report.os_name, info.report.os_version].filter(Boolean).join(' ') || '—'}
              </Field>
              <Field label={t('runner.report.internalIps')} mono>
                {info.report.internal_ips || '—'}
              </Field>
              <Field label={t('runner.report.mac')} mono>
                {info.report.mac_addresses || '—'}
              </Field>
              <Field label={t('runner.report.cpu')}>{info.report.cpu || '—'}</Field>
              <Field label={t('runner.report.memory')}>{info.report.memory || '—'}</Field>
            </div>
          </Card>
      )}

      {info?.configured && tab === 'tasks' && <TasksCard
          tasks={tasksQuery.data ?? []}
          refreshing={tasksQuery.isFetching}
          onRefresh={() => void tasksQuery.refetch()}
          onOpen={setTaskId}
        />}
      {info?.configured && tab === 'events' && <EventsCard events={eventsQuery.data ?? []} />}

      <EditDialog open={editing} info={info} onClose={() => setEditing(false)} onSaved={refreshAll} />
      <TaskDialog id={taskId} onClose={() => setTaskId(null)} />
    </section>
  )
}

const SELECT_CLASS =
  'flex h-9 rounded-md border border-input bg-background px-3 py-2 text-xs text-foreground ring-offset-background focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2'

function TasksCard({
  tasks,
  refreshing,
  onRefresh,
  onOpen,
}: {
  tasks: RunnerTask[]
  refreshing: boolean
  onRefresh: () => void
  onOpen: (id: string) => void
}) {
  const { t } = useI18n()
  const [keyword, setKeyword] = useState('')
  const [purposeFilter, setPurposeFilter] = useState('all')
  const [providerFilter, setProviderFilter] = useState('all')
  const [statusFilter, setStatusFilter] = useState('all')
  const [reportFilter, setReportFilter] = useState('all')
  const purposeLabel = (purpose: string) =>
    purpose === 'agent_task' || purpose === 'model_test' ? t(`runner.tasks.${purpose}`) : purpose
  const reportKey = (task: RunnerTask) =>
    task.report_status === 'accepted' || task.report_status === 'failed' ? task.report_status : 'pending'
  const reportLabel = (task: RunnerTask) => {
    if (task.report_status === 'accepted') return <Badge tone="success">{t('runner.tasks.reportAccepted')}</Badge>
    if (task.report_status === 'failed')
      return (
        <Badge tone="danger" title={task.report_error ?? undefined}>
          {t('runner.tasks.reportFailed')}
        </Badge>
      )
    return <Badge>{t('runner.tasks.reportPending')}</Badge>
  }
  const options = useMemo(() => {
    const uniq = (pick: (task: RunnerTask) => string) =>
      Array.from(new Set(tasks.map(pick).filter(Boolean))).sort()
    return {
      purposes: uniq((task) => task.purpose),
      providers: uniq((task) => task.provider),
      statuses: uniq((task) => task.status),
    }
  }, [tasks])
  const filtered = useMemo(() => {
    const kw = keyword.trim().toLowerCase()
    return tasks.filter((task) => {
      if (purposeFilter !== 'all' && task.purpose !== purposeFilter) return false
      if (providerFilter !== 'all' && task.provider !== providerFilter) return false
      if (statusFilter !== 'all' && task.status !== statusFilter) return false
      if (reportFilter !== 'all' && reportKey(task) !== reportFilter) return false
      if (kw) {
        const haystack = [task.model_id, task.id, task.correlation_id, task.error_message]
          .filter(Boolean)
          .join(' ')
          .toLowerCase()
        if (!haystack.includes(kw)) return false
      }
      return true
    })
  }, [tasks, keyword, purposeFilter, providerFilter, statusFilter, reportFilter])
  const filterActive =
    keyword !== '' ||
    purposeFilter !== 'all' ||
    providerFilter !== 'all' ||
    statusFilter !== 'all' ||
    reportFilter !== 'all'
  const resetFilters = () => {
    setKeyword('')
    setPurposeFilter('all')
    setProviderFilter('all')
    setStatusFilter('all')
    setReportFilter('all')
  }
  const [page, setPage] = useState(0)
  const maxPage = Math.max(0, Math.ceil(filtered.length / TASK_PAGE_SIZE) - 1)
  useEffect(() => {
    if (page > maxPage) setPage(maxPage)
  }, [page, maxPage])
  // 筛选条件变化后回到第一页。
  useEffect(() => {
    setPage(0)
  }, [keyword, purposeFilter, providerFilter, statusFilter, reportFilter])
  const pageTasks = filtered.slice(page * TASK_PAGE_SIZE, (page + 1) * TASK_PAGE_SIZE)
  return (
    <Card className="flex min-h-0 flex-1 flex-col gap-3">
      <h3 className="shrink-0 text-sm font-semibold">{t('runner.tasks.title')}</h3>
      <div className="flex shrink-0 flex-wrap items-center gap-2">
        <Input
          value={keyword}
          onChange={(event) => setKeyword(event.target.value)}
          placeholder={t('runner.tasks.searchPlaceholder')}
          className="h-9 w-64"
        />
        <select value={purposeFilter} onChange={(event) => setPurposeFilter(event.target.value)} className={SELECT_CLASS}>
          <option value="all">{t('runner.tasks.allPurposes')}</option>
          {options.purposes.map((value) => (
            <option key={value} value={value}>
              {purposeLabel(value)}
            </option>
          ))}
        </select>
        <select value={providerFilter} onChange={(event) => setProviderFilter(event.target.value)} className={SELECT_CLASS}>
          <option value="all">{t('runner.tasks.allProviders')}</option>
          {options.providers.map((value) => (
            <option key={value} value={value}>
              {value}
            </option>
          ))}
        </select>
        <select value={statusFilter} onChange={(event) => setStatusFilter(event.target.value)} className={SELECT_CLASS}>
          <option value="all">{t('runner.tasks.allStatuses')}</option>
          {options.statuses.map((value) => (
            <option key={value} value={value}>
              {value}
            </option>
          ))}
        </select>
        <select value={reportFilter} onChange={(event) => setReportFilter(event.target.value)} className={SELECT_CLASS}>
          <option value="all">{t('runner.tasks.allReports')}</option>
          <option value="pending">{t('runner.tasks.reportPending')}</option>
          <option value="accepted">{t('runner.tasks.reportAccepted')}</option>
          <option value="failed">{t('runner.tasks.reportFailed')}</option>
        </select>
        <Button variant="outline" className="h-9" onClick={onRefresh} disabled={refreshing}>
          <RefreshCw className={cn('h-4 w-4', refreshing && 'animate-spin')} />
          {t('runner.tasks.refresh')}
        </Button>
        <Button variant="outline" className="h-9" onClick={resetFilters} disabled={!filterActive}>
          <RotateCcw className="h-4 w-4" />
          {t('runner.tasks.resetFilters')}
        </Button>
      </div>
      {filtered.length === 0 ? (
        <p className="text-xs text-muted-foreground">
          {tasks.length === 0 ? t('runner.tasks.empty') : t('runner.tasks.noMatch')}
        </p>
      ) : (
        <div className="min-h-0 flex-1 overflow-auto">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>{t('runner.tasks.startedAt')}</TableHead>
              <TableHead>{t('runner.tasks.purpose')}</TableHead>
              <TableHead>{t('runner.tasks.provider')}</TableHead>
              <TableHead>{t('runner.tasks.model')}</TableHead>
              <TableHead>{t('runner.tasks.status')}</TableHead>
              <TableHead>{t('runner.tasks.duration')}</TableHead>
              <TableHead>{t('runner.tasks.report')}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {pageTasks.map((task) => (
              <TableRow key={task.id} className="cursor-pointer" onClick={() => onOpen(task.id)}>
                <TableCell className="whitespace-nowrap text-xs">{fmtTime(task.started_at)}</TableCell>
                <TableCell className="text-xs">{purposeLabel(task.purpose)}</TableCell>
                <TableCell className="text-xs">{task.provider}</TableCell>
                <TableCell className="text-xs">{task.model_id || '—'}</TableCell>
                <TableCell>
                  <Badge tone={task.status === 'success' || task.status === 'completed' ? 'success' : 'danger'}>
                    {task.status}
                  </Badge>
                </TableCell>
                <TableCell className="text-xs">{fmtDuration(task.duration_ms)}</TableCell>
                <TableCell>{reportLabel(task)}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
        </div>
      )}
      <Pagination className="shrink-0" page={page} limit={TASK_PAGE_SIZE} total={filtered.length} onPageChange={setPage} />
    </Card>
  )
}

function EventsCard({ events }: { events: { id: number; ts: string; level: string; message: string }[] }) {
  const { t } = useI18n()
  const color = (level: string) =>
    level === 'error' ? 'text-rose-400' : level === 'warn' ? 'text-amber-400' : 'text-zinc-300'
  return (
    <Card className="flex min-h-0 flex-1 flex-col gap-3">
      <div className="flex shrink-0 items-center justify-between">
        <h3 className="text-sm font-semibold">{t('runner.events.title')}</h3>
        <span className="text-xs text-muted-foreground">{t('runner.events.count', { n: events.length })}</span>
      </div>
      <div className="min-h-0 flex-1 overflow-auto rounded-md bg-black p-3 font-mono text-xs leading-5">
        {events.length === 0 ? (
          <span className="text-zinc-500">{t('runner.events.empty')}</span>
        ) : (
          events.map((event) => (
            <div key={event.id} className={color(event.level)}>
              <span className="text-zinc-500">{fmtTime(event.ts)}</span> {event.message}
            </div>
          ))
        )}
      </div>
    </Card>
  )
}

function TaskDialog({ id, onClose }: { id: string | null; onClose: () => void }) {
  const { t } = useI18n()
  const { data } = useQuery({
    queryKey: ['runner', 'task', id],
    queryFn: () => runnerApi.task(id as string),
    enabled: !!id,
  })
  const block = (label: string, text?: string | null) =>
    text ? (
      <div className="space-y-1">
        <div className="text-xs text-muted-foreground">{label}</div>
        <pre className="max-h-64 overflow-auto whitespace-pre-wrap break-all rounded-md bg-black p-3 font-mono text-xs text-zinc-200">
          {text}
        </pre>
      </div>
    ) : null
  return (
    <Dialog open={!!id} title={t('runner.tasks.detail')} onClose={onClose} className="max-w-3xl">
      {!data ? (
        <Loader2 className="h-4 w-4 animate-spin" />
      ) : (
        <div className="space-y-3">
          <div className="grid gap-3 sm:grid-cols-2">
            <Field label={t('runner.tasks.correlation')} mono>
              {data.correlation_id}
            </Field>
            <Field label={t('runner.tasks.status')}>
              {data.status}
              {data.exit_code !== null ? ` (exit ${data.exit_code})` : ''}
            </Field>
            <Field label={t('runner.tasks.provider')}>{data.provider}</Field>
            <Field label={t('runner.tasks.duration')}>{fmtDuration(data.duration_ms)}</Field>
          </div>
          {block(t('runner.tasks.args'), data.args)}
          {block(t('runner.tasks.error'), data.error_message)}
          {block(t('runner.tasks.stdout'), data.stdout_tail)}
          {block(t('runner.tasks.stderr'), data.stderr_tail)}
          {block(t('runner.tasks.report'), data.report_error)}
        </div>
      )}
    </Dialog>
  )
}

function EditDialog({
  open,
  info,
  onClose,
  onSaved,
}: {
  open: boolean
  info?: RunnerInfo
  onClose: () => void
  onSaved: () => void
}) {
  const { t } = useI18n()
  const [workerId, setWorkerId] = useState('')
  const [token, setToken] = useState('')
  const [serverUrl, setServerUrl] = useState('')
  const [lastOpen, setLastOpen] = useState(false)

  // 每次打开弹窗时用当前配置重置表单。
  if (open !== lastOpen) {
    setLastOpen(open)
    if (open) {
      setWorkerId(info?.identity?.worker_id ?? '')
      setToken('')
      setServerUrl(info?.identity?.server_url ?? '')
    }
  }

  const save = useMutation({
    mutationFn: () =>
      runnerApi.updateConfig({
        worker_id: workerId.trim() || undefined,
        token: token.trim() || undefined,
        server_url: serverUrl.trim() || undefined,
      }),
    onSuccess: () => {
      pushToast('success', t('runner.edit.saved'))
      onClose()
      setTimeout(onSaved, 1500)
    },
    onError: (err) => pushToast('error', err instanceof Error ? err.message : t('runner.actions.failed')),
  })

  return (
    <Dialog
      open={open}
      title={t('runner.edit.title')}
      onClose={onClose}
      className="max-w-lg"
      footer={
        <>
          <Button variant="outline" onClick={onClose}>
            {t('runner.edit.cancel')}
          </Button>
          <Button disabled={save.isPending} onClick={() => save.mutate()}>
            {save.isPending && <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />}
            {t('runner.edit.save')}
          </Button>
        </>
      }
    >
      <div className="space-y-3">
        <label className="block space-y-1">
          <span className="text-xs text-muted-foreground">{t('runner.edit.workerId')}</span>
          <Input value={workerId} onChange={(e) => setWorkerId(e.target.value)} className="font-mono" />
        </label>
        <label className="block space-y-1">
          <span className="text-xs text-muted-foreground">{t('runner.edit.token')}</span>
          <Input
            type="password"
            autoComplete="off"
            value={token}
            placeholder={t('runner.edit.tokenPlaceholder')}
            onChange={(e) => setToken(e.target.value)}
            className="font-mono"
          />
        </label>
        <label className="block space-y-1">
          <span className="text-xs text-muted-foreground">{t('runner.edit.serverUrl')}</span>
          <Input value={serverUrl} onChange={(e) => setServerUrl(e.target.value)} placeholder="https://" />
        </label>
        <p className="text-xs text-muted-foreground">{t('runner.edit.hint')}</p>
      </div>
    </Dialog>
  )
}
