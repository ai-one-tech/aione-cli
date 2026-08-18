import type { MutableRefObject } from 'react'
import ArrowDownToLine from 'lucide-react/dist/esm/icons/arrow-down-to-line'
import Eraser from 'lucide-react/dist/esm/icons/eraser'
import Maximize2 from 'lucide-react/dist/esm/icons/maximize-2'
import Play from 'lucide-react/dist/esm/icons/play'
import RefreshCw from 'lucide-react/dist/esm/icons/refresh-cw'
import RotateCw from 'lucide-react/dist/esm/icons/rotate-cw'
import Square from 'lucide-react/dist/esm/icons/square'
import Terminal from 'lucide-react/dist/esm/icons/terminal'
import Trash2 from 'lucide-react/dist/esm/icons/trash-2'
import { Badge } from '../../components/ui/badge'
import { Button } from '../../components/ui/button'
import { Card } from '../../components/ui/card'
import { isBlankLogLine, isScrolledToBottom, pm2LogClassName, scrollElementToBottom, stripAnsi } from '../../lib/logs'
import { formatBytes, formatUptime, pm2Tone } from '../../lib/pm2'
import type { Pm2LogEvent, Pm2Process } from '../../types'
import { statusLabel, useI18n } from '../../i18n'

export function Pm2ProcessCard({
  process,
  logs,
  logLineLimit,
  pm2LogRefs,
  stickyPm2LogRefs,
  pm2ActionPending,
  flushLogsPending,
  onAction,
  onDelete,
  onScrollLogToBottom,
  onClearLogs,
  onExpandLogs,
}: {
  process: Pm2Process
  logs: Pm2LogEvent[]
  logLineLimit: number
  pm2LogRefs: MutableRefObject<Record<number, HTMLDivElement | null>>
  stickyPm2LogRefs: MutableRefObject<Record<number, boolean>>
  pm2ActionPending: boolean
  flushLogsPending: boolean
  onAction: (id: number, action: 'start' | 'stop' | 'restart' | 'reload') => void
  onDelete: (process: Pm2Process) => void
  onScrollLogToBottom: (processId: number) => void
  onClearLogs: (processId: number) => void
  onExpandLogs: (process: Pm2Process) => void
}) {
  const { t } = useI18n()
  const isOnline = process.status === 'online'

  return (
    <Card className="flex h-[400px] min-w-0 flex-col gap-3">
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <h2 className="truncate text-base font-semibold">{process.name}</h2>
          <p className="mt-1 truncate text-xs text-muted-foreground">
            pm_id: {process.id} · namespace: {process.namespace || 'default'}
          </p>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          {process.uptime ? (
            <span className="text-xs font-medium text-primary tabular-nums">
              {t('pm2.uptime')}: {formatUptime(process.uptime)}
            </span>
          ) : null}
          <Badge tone={pm2Tone(process.status)}>{statusLabel(t, process.status)}</Badge>
          <Button
            variant="ghost"
            className="h-8 w-8 px-0 text-destructive hover:text-destructive hover:bg-destructive/10"
            onClick={() => onDelete(process)}
            aria-label={t('pm2.deleteProcess')}
            title={t('pm2.deleteProcess')}
          >
            <Trash2 className="h-4 w-4" />
          </Button>
        </div>
      </div>

      <div className="grid shrink-0 gap-2 text-xs text-muted-foreground sm:grid-cols-2">
        <p className="truncate">{t('pm2.cpu')}: {process.cpu.toFixed(1)}%</p>
        <p className="truncate">{t('pm2.memory')}: {formatBytes(process.memory)}</p>
        <p className="truncate">{t('pm2.restarts')}: {process.restarts}</p>
        <p className="truncate sm:col-span-2">cwd: {process.cwd || '-'}</p>
        <p className="truncate sm:col-span-2">{t('pm2.script')}: {process.script || '-'}</p>
      </div>

      <div className="flex shrink-0 flex-wrap items-center gap-2">
        <Button onClick={() => onAction(process.id, 'start')} disabled={isOnline || pm2ActionPending}>
          <Play className="h-4 w-4" />
          {t('pm2.start')}
        </Button>
        <Button variant="outline" onClick={() => onAction(process.id, 'stop')} disabled={!isOnline || pm2ActionPending}>
          <Square className="h-4 w-4" />
          {t('pm2.stop')}
        </Button>
        <Button variant="secondary" onClick={() => onAction(process.id, 'restart')} disabled={pm2ActionPending}>
          <RefreshCw className="h-4 w-4" />
          {t('pm2.restart')}
        </Button>
        <Button variant="outline" onClick={() => onAction(process.id, 'reload')} disabled={pm2ActionPending}>
          <RotateCw className="h-4 w-4" />
          {t('pm2.reload')}
        </Button>
        <div className="ml-auto flex items-center gap-2">
          <Button
            variant="outline"
            className="h-9 w-9 px-0"
            onClick={() => onScrollLogToBottom(process.id)}
            disabled={!logs.length}
            aria-label={t('pm2.scrollLogBottom')}
            title={t('pm2.scrollLogBottom')}
          >
            <ArrowDownToLine className="h-4 w-4" />
          </Button>
          <Button
            variant="outline"
            className="h-9 w-9 px-0"
            onClick={() => onClearLogs(process.id)}
            disabled={!logs.length || flushLogsPending}
            aria-label={t('pm2.clearLogs')}
            title={t('pm2.clearLogs')}
          >
            <Eraser className="h-4 w-4" />
          </Button>
          <Button
            variant="outline"
            className="h-9 w-9 px-0"
            onClick={() => onExpandLogs(process)}
            disabled={!logs.length}
            aria-label={t('pm2.expandLogs')}
            title={t('pm2.expandLogs')}
          >
            <Maximize2 className="h-4 w-4" />
          </Button>
        </div>
      </div>

      <div
        ref={(element) => {
          pm2LogRefs.current[process.id] = element
          if (element && stickyPm2LogRefs.current[process.id] === undefined) {
            stickyPm2LogRefs.current[process.id] = true
          }
          if (element && stickyPm2LogRefs.current[process.id]) {
            scrollElementToBottom(element)
          }
        }}
        onScroll={(event) => {
          stickyPm2LogRefs.current[process.id] = isScrolledToBottom(event.currentTarget)
        }}
        className="min-h-0 flex-1 overflow-auto rounded-md border bg-black p-3 font-mono text-xs dark:bg-slate-950"
      >
        <div className="mb-2 flex items-center gap-2 text-slate-500">
          <Terminal className="h-3.5 w-3.5 text-primary" />
          <span className="text-slate-400">{t('action.lastLogLines', { count: logLineLimit })}</span>
        </div>
        {logs.length ? (
          logs
            .filter((event) => !isBlankLogLine(event.data))
            .map((event, index) => (
              <div key={`${event.stream}-${index}`} className={pm2LogClassName(event.stream)}>
                <span className="text-slate-500">[{event.stream}] </span>
                {stripAnsi(event.data)}
              </div>
            ))
        ) : (
          <p className="text-slate-500">{t('pm2.waitingLogs')}</p>
        )}
      </div>
    </Card>
  )
}
