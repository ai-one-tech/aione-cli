import { useState, type ReactNode } from 'react'
import type { SseConnectionState } from '../lib/useTypedEventSource'
import { Badge } from './ui/badge'

export interface SseStatusEntry {
  readonly label: string
  readonly url: string
  readonly state: SseConnectionState
}

/**
 * 把 SSE 连接状态映射到 Badge 组件的色调，便于在 popover 中一眼区分。
 */
function stateTone(state: SseConnectionState): 'success' | 'warning' | 'danger' {
  switch (state) {
    case 'open':
      return 'success'
    case 'connecting':
      return 'warning'
    case 'closed':
      return 'danger'
  }
}

/**
 * Compact dot-and-popover indicator that aggregates the connection state of
 * every `useTypedEventSource` the app holds. Renders a green dot when all
 * entries are `open`, a red dot otherwise. Clicking the dot opens a popover
 * listing each entry with its URL and current state — see Requirement:
 * 前端 SSE 连接状态指示器 in openspec/specs/realtime-push/spec.md.
 */
export function SseStatusIndicator({
  states,
  okLabel,
  degradedLabel,
}: {
  states: SseStatusEntry[]
  okLabel: string
  degradedLabel: string
}): ReactNode {
  const [open, setOpen] = useState(false)
  const anyDegraded = states.some((entry) => entry.state !== 'open')
  const dotClass = anyDegraded ? 'bg-red-500' : 'bg-emerald-500'
  const ariaLabel = anyDegraded ? degradedLabel : okLabel

  return (
    <div className="relative">
      <button
        type="button"
        className="flex h-9 items-center gap-2 rounded-md px-2 text-xs font-medium text-muted-foreground hover:bg-muted"
        onClick={() => setOpen((value) => !value)}
        aria-label={ariaLabel}
        title={ariaLabel}
      >
        <span className={`h-2.5 w-2.5 rounded-full ${dotClass}`} aria-hidden="true" />
        <span className="hidden sm:inline">{anyDegraded ? degradedLabel : okLabel}</span>
      </button>
      {open && (
        <div
          role="dialog"
          aria-label={ariaLabel}
          className="absolute right-0 z-50 mt-2 w-[28rem] max-w-[calc(100vw-1rem)] rounded-md border bg-popover p-3 text-popover-foreground shadow-md"
        >
          <p className="mb-2 text-xs font-semibold">{ariaLabel}</p>
          <ul className="space-y-1.5 text-xs">
            {states.map((entry) => (
              <li key={entry.url} className="flex flex-col gap-0.5">
                <div className="flex items-center justify-between gap-2">
                  <span className="font-medium">{entry.label}</span>
                  <Badge tone={stateTone(entry.state)} className="h-5 shrink-0 px-1.5 text-[10px] uppercase">
                    {entry.state}
                  </Badge>
                </div>
                <span className="break-all font-mono text-[11px] text-muted-foreground">{entry.url}</span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  )
}
