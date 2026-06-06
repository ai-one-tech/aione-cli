import type { MutableRefObject } from 'react'
import Eraser from 'lucide-react/dist/esm/icons/eraser'
import Plus from 'lucide-react/dist/esm/icons/plus'
import Save from 'lucide-react/dist/esm/icons/save'
import { Button } from '../../components/ui/button'
import { Card } from '../../components/ui/card'
import { Checkbox } from '../../components/ui/checkbox'
import type { Pm2LogEvent, Pm2Process } from '../../types'
import { Pm2ProcessCard } from './Pm2ProcessCard'

export function Pm2Panel({
  visibleProcesses,
  pm2Statuses,
  selectedStatuses,
  pm2LoadFailed,
  logsByProcess,
  pm2LogRefs,
  stickyPm2LogRefs,
  flushAllPending,
  savePending,
  pm2ActionPending,
  flushProcessLogsPending,
  onFlushAll,
  onSave,
  onOpenCreate,
  onToggleStatus,
  onClearStatuses,
  onAction,
  onDelete,
  onScrollLogToBottom,
  onClearProcessLogs,
  onExpandLogs,
}: {
  visibleProcesses: Pm2Process[]
  pm2Statuses: string[]
  selectedStatuses: string[]
  pm2LoadFailed: boolean
  logsByProcess: Record<number, Pm2LogEvent[]>
  pm2LogRefs: MutableRefObject<Record<number, HTMLDivElement | null>>
  stickyPm2LogRefs: MutableRefObject<Record<number, boolean>>
  flushAllPending: boolean
  savePending: boolean
  pm2ActionPending: boolean
  flushProcessLogsPending: boolean
  onFlushAll: () => void
  onSave: () => void
  onOpenCreate: () => void
  onToggleStatus: (status: string) => void
  onClearStatuses: () => void
  onAction: (id: number, action: 'start' | 'stop' | 'restart' | 'reload') => void
  onDelete: (process: Pm2Process) => void
  onScrollLogToBottom: (processId: number) => void
  onClearProcessLogs: (processId: number) => void
  onExpandLogs: (process: Pm2Process) => void
}) {
  return (
    <section className="space-y-4 pb-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="text-lg font-semibold text-slate-100">PM2</h2>
          <p className="text-xs text-slate-500">Managed PM2 processes and lifecycle controls.</p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button variant="outline" onClick={onFlushAll} disabled={flushAllPending}>
            <Eraser className="h-4 w-4" />
            Flush Logs
          </Button>
          <Button variant="secondary" onClick={onSave} disabled={savePending}>
            <Save className="h-4 w-4" />
            Save
          </Button>
          <Button onClick={onOpenCreate}>
            <Plus className="h-4 w-4" />
            Add PM2 Task
          </Button>
        </div>
      </div>

      <section className="grid gap-4 lg:grid-cols-2">
        <div className="space-y-2">
          <div className="flex items-center justify-between gap-3">
            <h3 className="text-sm font-medium text-slate-200">进程状态</h3>
            {selectedStatuses.length > 0 && (
              <Button variant="ghost" className="h-7 px-2 text-xs" onClick={onClearStatuses}>
                Clear
              </Button>
            )}
          </div>
          <div className="flex flex-wrap gap-2">
            {(pm2Statuses.length ? pm2Statuses : ['online', 'stopped', 'errored']).map((status) => (
              <label
                key={status}
                className="inline-flex h-9 cursor-pointer items-center gap-2 rounded-md border border-slate-800 bg-slate-900 px-3 text-sm text-slate-200 transition-colors hover:bg-slate-800"
              >
                <Checkbox checked={selectedStatuses.includes(status)} onChange={() => onToggleStatus(status)} />
                <span>{status}</span>
              </label>
            ))}
          </div>
        </div>
      </section>

      <section className="grid content-start gap-4 lg:grid-cols-2">
        {visibleProcesses.map((process) => (
          <Pm2ProcessCard
            key={process.id}
            process={process}
            logs={logsByProcess[process.id]?.slice(-500) ?? []}
            pm2LogRefs={pm2LogRefs}
            stickyPm2LogRefs={stickyPm2LogRefs}
            pm2ActionPending={pm2ActionPending}
            flushLogsPending={flushProcessLogsPending}
            onAction={onAction}
            onDelete={onDelete}
            onScrollLogToBottom={onScrollLogToBottom}
            onClearLogs={onClearProcessLogs}
            onExpandLogs={onExpandLogs}
          />
        ))}
        {!visibleProcesses.length && (
          <Card className="lg:col-span-2">
            <p className="text-sm text-slate-400">
              {pm2LoadFailed ? 'PM2 processes failed to load.' : 'No PM2 processes match the selected filters or search.'}
            </p>
          </Card>
        )}
      </section>
    </section>
  )
}
