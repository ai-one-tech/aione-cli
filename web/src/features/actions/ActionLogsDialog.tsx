import { useLayoutEffect, useRef } from 'react'
import ArrowDownToLine from 'lucide-react/dist/esm/icons/arrow-down-to-line'
import Eraser from 'lucide-react/dist/esm/icons/eraser'
import Play from 'lucide-react/dist/esm/icons/play'
import RefreshCw from 'lucide-react/dist/esm/icons/refresh-cw'
import Square from 'lucide-react/dist/esm/icons/square'
import { Dialog } from '../../components/ui/dialog'
import { Button } from '../../components/ui/button'
import { scrollElementToBottom, stripAnsi } from '../../lib/logs'
import type { ActionDefinition, ActionRun } from '../../types'
import { useI18n } from '../../i18n'

export function ActionLogsDialog({
  action,
  run,
  open,
  runPending,
  restartPending,
  stopPending,
  clearLogsPending,
  logLineLimit,
  onClose,
  onRun,
  onRestart,
  onStop,
  onScrollToBottom,
  onClearLogs,
}: {
  action?: ActionDefinition
  run?: ActionRun
  open: boolean
  runPending: boolean
  restartPending: boolean
  stopPending: boolean
  clearLogsPending: boolean
  logLineLimit: number
  onClose: () => void
  onRun: (actionId: string) => void
  onRestart: (runId: string) => void
  onStop: (runId: string) => void
  onScrollToBottom: () => void
  onClearLogs: () => void
}) {
  const { language, t } = useI18n()
  const logRef = useRef<HTMLDivElement | null>(null)
  const logs = run?.logs?.slice(-logLineLimit) ?? []
  const hasLogs = Boolean(logs.length)
  const status = run?.status ?? 'not_run'
  const isRunning = status === 'running'

  useLayoutEffect(() => {
    if (!open) return
    const frame = requestAnimationFrame(() => scrollElementToBottom(logRef.current))
    return () => cancelAnimationFrame(frame)
  }, [open, run?.id, run?.logs?.length])

  return (
    <Dialog
      open={open}
      title={run?.action_name ? t('action.logsTitle', { name: run.action_name }) : t('action.logs')}
      onClose={onClose}
      className="max-w-5xl"
    >
      <div className="space-y-3">
        <div className="flex flex-wrap items-center gap-2">
          <div className="min-w-0 flex-1 rounded-md border border-border bg-muted px-3 py-2">
            <p className="truncate text-xs text-muted-foreground">{run?.rendered_command ?? t('action.noRunSelected')}</p>
          </div>
          <Button
            type="button"
            onClick={() => action && onRun(action.id)}
            disabled={isRunning || !action || runPending}
            aria-label={t('action.run')}
            title={t('action.run')}
          >
            <Play className="h-4 w-4" />
            {t('action.run')}
          </Button>
          <Button
            type="button"
            variant="secondary"
            onClick={() => run && onRestart(run.id)}
            disabled={!run || restartPending}
            aria-label={t('action.restart')}
            title={t('action.restart')}
          >
            <RefreshCw className="h-4 w-4" />
            {t('action.restart')}
          </Button>
          <Button
            type="button"
            variant="outline"
            onClick={() => run && onStop(run.id)}
            disabled={!isRunning || !run || stopPending}
            aria-label={t('action.stop')}
            title={t('action.stop')}
          >
            <Square className="h-4 w-4" />
            {t('action.stop')}
          </Button>
          <Button
            type="button"
            variant="outline"
            className="h-9 w-9 shrink-0 px-0"
            onClick={() => {
              onScrollToBottom()
              scrollElementToBottom(logRef.current)
            }}
            disabled={!hasLogs}
            aria-label={t('action.scrollLogBottom')}
            title={t('action.scrollLogBottom')}
          >
            <ArrowDownToLine className="h-4 w-4" />
          </Button>
          <Button
            type="button"
            variant="outline"
            className="h-9 w-9 shrink-0 px-0"
            onClick={onClearLogs}
            disabled={!hasLogs || clearLogsPending}
            aria-label={t('action.clearLogs')}
            title={t('action.clearLogs')}
          >
            <Eraser className="h-4 w-4" />
          </Button>
        </div>
        <div ref={logRef} className="h-[65vh] overflow-auto rounded-md border border-border bg-slate-950 p-4 font-mono text-xs">
          {logs.length ? (
            logs.map((event, index) => (
              <div
                key={`${event.created_at}-${index}`}
                className={event.stream === 'stderr' ? 'whitespace-pre-wrap text-rose-400' : event.kind === 'status' ? 'whitespace-pre-wrap text-amber-400' : 'whitespace-pre-wrap text-slate-300'}
              >
                <span className="text-muted-foreground/50">{new Date(event.created_at).toLocaleTimeString(language)} </span>
                <span className="text-muted-foreground/80">[{event.stream}] </span>
                {stripAnsi(event.data)}
              </div>
            ))
          ) : (
            <p className="text-muted-foreground/80">{t('action.noLogOutput')}</p>
          )}
        </div>
      </div>
    </Dialog>
  )
}
