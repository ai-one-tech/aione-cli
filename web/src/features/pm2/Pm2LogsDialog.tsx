import { useLayoutEffect, useRef } from 'react'
import ArrowDownToLine from 'lucide-react/dist/esm/icons/arrow-down-to-line'
import Eraser from 'lucide-react/dist/esm/icons/eraser'
import { Dialog } from '../../components/ui/dialog'
import { Button } from '../../components/ui/button'
import { pm2LogClassName, scrollElementToBottom, stripAnsi } from '../../lib/logs'
import type { Pm2LogEvent, Pm2Process } from '../../types'

export function Pm2LogsDialog({
  process,
  logs,
  flushLogsPending,
  onClose,
  onScrollToBottom,
  onClearLogs,
}: {
  process: Pm2Process | null
  logs: Pm2LogEvent[]
  flushLogsPending: boolean
  onClose: () => void
  onScrollToBottom: () => void
  onClearLogs: () => void
}) {
  const logRef = useRef<HTMLDivElement | null>(null)
  const hasLogs = Boolean(process && logs.length)

  useLayoutEffect(() => {
    if (!process) return
    const frame = requestAnimationFrame(() => scrollElementToBottom(logRef.current))
    return () => cancelAnimationFrame(frame)
  }, [process?.id, logs.length])

  return (
    <Dialog
      open={process !== null}
      title={process ? `${process.name} PM2 Logs` : 'PM2 Logs'}
      onClose={onClose}
      className="max-w-5xl"
    >
      <div className="space-y-3">
        <div className="flex items-center gap-2">
          <div className="min-w-0 flex-1 rounded-md border border-border bg-muted px-3 py-2">
            <p className="truncate text-xs text-muted-foreground">
              {process ? `pm2 logs ${process.id} --raw --lines 200` : 'No process selected'}
            </p>
          </div>
          <Button
            type="button"
            variant="outline"
            className="h-9 w-9 shrink-0 px-0"
            onClick={() => {
              onScrollToBottom()
              scrollElementToBottom(logRef.current)
            }}
            disabled={!hasLogs}
            aria-label="Scroll PM2 log to bottom"
            title="Scroll PM2 log to bottom"
          >
            <ArrowDownToLine className="h-4 w-4" />
          </Button>
          <Button
            type="button"
            variant="outline"
            className="h-9 w-9 shrink-0 px-0"
            onClick={onClearLogs}
            disabled={!hasLogs || flushLogsPending}
            aria-label="Clear PM2 logs"
            title="Clear PM2 logs"
          >
            <Eraser className="h-4 w-4" />
          </Button>
        </div>
        <div ref={logRef} className="max-h-[65vh] min-h-72 overflow-auto rounded-md border border-border bg-slate-950 p-4 font-mono text-xs">
          {process && logs.length ? (
            logs.slice(-500).map((event, index) => (
              <div key={`${event.stream}-${index}`} className={`whitespace-pre-wrap ${pm2LogClassName(event.stream)}`}>
                <span className="text-muted-foreground/80">[{event.stream}] </span>
                {stripAnsi(event.data)}
              </div>
            ))
          ) : (
            <p className="text-muted-foreground/80">Waiting for PM2 log output.</p>
          )}
        </div>
      </div>
    </Dialog>
  )
}
