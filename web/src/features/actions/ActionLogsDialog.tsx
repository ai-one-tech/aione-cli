import { useLayoutEffect, useRef } from 'react'
import ArrowDownToLine from 'lucide-react/dist/esm/icons/arrow-down-to-line'
import Eraser from 'lucide-react/dist/esm/icons/eraser'
import { Dialog } from '../../components/ui/dialog'
import { Button } from '../../components/ui/button'
import { scrollElementToBottom, stripAnsi } from '../../lib/logs'
import type { ActionRun } from '../../types'

export function ActionLogsDialog({
  run,
  open,
  clearLogsPending,
  onClose,
  onScrollToBottom,
  onClearLogs,
}: {
  run?: ActionRun
  open: boolean
  clearLogsPending: boolean
  onClose: () => void
  onScrollToBottom: () => void
  onClearLogs: () => void
}) {
  const logRef = useRef<HTMLDivElement | null>(null)
  const hasLogs = Boolean(run?.logs.length)

  useLayoutEffect(() => {
    if (!open) return
    const frame = requestAnimationFrame(() => scrollElementToBottom(logRef.current))
    return () => cancelAnimationFrame(frame)
  }, [open, run?.id, run?.logs.length])

  return (
    <Dialog
      open={open}
      title={run?.action_name ? `${run.action_name} Logs` : 'Logs'}
      onClose={onClose}
      className="max-w-5xl"
    >
      <div className="space-y-3">
        <div className="flex items-center gap-2">
          <div className="min-w-0 flex-1 rounded-md border border-border bg-muted px-3 py-2">
            <p className="truncate text-xs text-muted-foreground">{run?.rendered_command ?? 'No run selected'}</p>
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
            aria-label="Scroll log to bottom"
            title="Scroll log to bottom"
          >
            <ArrowDownToLine className="h-4 w-4" />
          </Button>
          <Button
            type="button"
            variant="outline"
            className="h-9 w-9 shrink-0 px-0"
            onClick={onClearLogs}
            disabled={!hasLogs || clearLogsPending}
            aria-label="Clear logs"
            title="Clear logs"
          >
            <Eraser className="h-4 w-4" />
          </Button>
        </div>
        <div ref={logRef} className="max-h-[65vh] overflow-auto rounded-md border border-border bg-slate-950 p-4 font-mono text-xs">
          {run?.logs.length ? (
            run.logs.map((event, index) => (
              <div
                key={`${event.created_at}-${index}`}
                className={event.stream === 'stderr' ? 'whitespace-pre-wrap text-rose-400' : event.kind === 'status' ? 'whitespace-pre-wrap text-amber-400' : 'whitespace-pre-wrap text-slate-300'}
              >
                <span className="text-muted-foreground/50">{new Date(event.created_at).toLocaleTimeString()} </span>
                <span className="text-muted-foreground/80">[{event.stream}] </span>
                {stripAnsi(event.data)}
              </div>
            ))
          ) : (
            <p className="text-muted-foreground/80">No log output yet.</p>
          )}
        </div>
      </div>
    </Dialog>
  )
}
