import type { MutableRefObject, ReactNode } from 'react'
import AlertTriangle from 'lucide-react/dist/esm/icons/alert-triangle'
import Eraser from 'lucide-react/dist/esm/icons/eraser'
import FilterX from 'lucide-react/dist/esm/icons/filter-x'
import Plus from 'lucide-react/dist/esm/icons/plus'
import Save from 'lucide-react/dist/esm/icons/save'
import { Button } from '../../components/ui/button'
import { Card } from '../../components/ui/card'
import { Checkbox } from '../../components/ui/checkbox'
import type { Pm2LogEvent, Pm2Process } from '../../types'
import { Pm2ProcessCard } from './Pm2ProcessCard'
import { statusLabel, useI18n } from '../../i18n'

export function Pm2Panel({
  visibleProcesses,
  pm2Statuses,
  pm2Namespaces,
  selectedStatuses,
  selectedNamespaces,
  pm2LoadFailed,
  logsByProcess,
  logLineLimit,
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
  onToggleNamespace,
  onClearNamespaces,
  onAction,
  onDelete,
  onScrollLogToBottom,
  onClearProcessLogs,
  onExpandLogs,
  searchInput,
}: {
  visibleProcesses: Pm2Process[]
  pm2Statuses: string[]
  pm2Namespaces: string[]
  selectedStatuses: string[]
  selectedNamespaces: string[]
  pm2LoadFailed: boolean
  logsByProcess: Record<number, Pm2LogEvent[]>
  logLineLimit: number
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
  onToggleNamespace: (namespace: string) => void
  onClearNamespaces: () => void
  onAction: (id: number, action: 'start' | 'stop' | 'restart' | 'reload') => void
  onDelete: (process: Pm2Process) => void
  onScrollLogToBottom: (processId: number) => void
  onClearProcessLogs: (processId: number) => void
  onExpandLogs: (process: Pm2Process) => void
  searchInput?: ReactNode
}) {
  const { t } = useI18n()
  const clearNamespacesActive = selectedNamespaces.length > 0
  const clearStatusesActive = selectedStatuses.length > 0
  const pm2Unavailable = pm2LoadFailed

  return (
    <section className="space-y-4 pb-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="text-lg font-semibold">PM2</h2>
          <p className="text-xs text-muted-foreground">{t('pm2.description')}</p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button variant="outline" onClick={onFlushAll} disabled={pm2Unavailable || flushAllPending}>
            <Eraser className="h-4 w-4" />
            {t('pm2.flushLogs')}
          </Button>
          <Button variant="secondary" onClick={onSave} disabled={pm2Unavailable || savePending}>
            <Save className="h-4 w-4" />
            {t('common.save')}
          </Button>
          <Button onClick={onOpenCreate} disabled={pm2Unavailable}>
            <Plus className="h-4 w-4" />
            {t('pm2.addTask')}
          </Button>
        </div>
      </div>

      {searchInput}

      <section className="grid gap-4 lg:grid-cols-2">
        <div className="space-y-2">
          <div className="flex h-7 items-center justify-between gap-3">
            <h3 className="text-sm font-medium">{t('pm2.namespaces')}</h3>
            <Button
              variant="ghost"
              className={
                clearNamespacesActive ? 'h-7 w-7 px-0 text-muted-foreground hover:text-foreground' : 'invisible h-7 w-7 px-0'
              }
              onClick={onClearNamespaces}
              disabled={!clearNamespacesActive}
              aria-label={t('pm2.clearNamespaceFilter')}
              title={t('pm2.clearNamespaceFilter')}
            >
              <FilterX className="h-4 w-4" />
            </Button>
          </div>
          <div className="flex flex-wrap gap-2">
            {(pm2Namespaces.length ? pm2Namespaces : ['default']).map((namespace) => (
              <label
                key={namespace}
                className="inline-flex h-9 cursor-pointer items-center gap-2 rounded-md border bg-card px-3 text-sm transition-colors hover:bg-accent hover:text-accent-foreground"
              >
                <Checkbox checked={selectedNamespaces.includes(namespace)} onChange={() => onToggleNamespace(namespace)} />
                <span>{namespace}</span>
              </label>
            ))}
          </div>
        </div>
        <div className="space-y-2">
          <div className="flex h-7 items-center justify-between gap-3">
            <h3 className="text-sm font-medium">{t('pm2.processStatus')}</h3>
            <Button
              variant="ghost"
              className={
                clearStatusesActive ? 'h-7 w-7 px-0 text-muted-foreground hover:text-foreground' : 'invisible h-7 w-7 px-0'
              }
              onClick={onClearStatuses}
              disabled={!clearStatusesActive}
              aria-label={t('pm2.clearStatusFilter')}
              title={t('pm2.clearStatusFilter')}
            >
              <FilterX className="h-4 w-4" />
            </Button>
          </div>
          <div className="flex flex-wrap gap-2">
            {(pm2Statuses.length ? pm2Statuses : ['online', 'stopped', 'errored']).map((status) => (
              <label
                key={status}
                className="inline-flex h-9 cursor-pointer items-center gap-2 rounded-md border bg-card px-3 text-sm transition-colors hover:bg-accent hover:text-accent-foreground"
              >
                <Checkbox checked={selectedStatuses.includes(status)} onChange={() => onToggleStatus(status)} />
                <span>{statusLabel(t, status)}</span>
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
            logs={logsByProcess[process.id]?.slice(-logLineLimit) ?? []}
            logLineLimit={logLineLimit}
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
            {pm2Unavailable ? (
              <div className="space-y-3">
                <div className="flex items-start gap-3">
                  <AlertTriangle className="mt-0.5 h-5 w-5 flex-shrink-0 text-amber-500" />
                  <div className="space-y-1">
                    <p className="text-sm font-medium">{t('pm2.notInstalled')}</p>
                    <p className="text-sm text-muted-foreground">{t('pm2.installHint')}</p>
                  </div>
                </div>
                <div className="grid gap-2 rounded-md border bg-muted/50 p-3 text-sm">
                  <code className="font-mono">npm install -g pm2</code>
                  <code className="font-mono">pm2 -v</code>
                </div>
              </div>
            ) : (
              <p className="text-sm text-muted-foreground">{t('pm2.noMatches')}</p>
            )}
          </Card>
        )}
      </section>
    </section>
  )
}
