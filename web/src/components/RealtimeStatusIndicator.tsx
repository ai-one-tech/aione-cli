import { useEffect, useMemo, useState, type ReactNode } from 'react'

import {
  REALTIME_TOPICS,
  useRealtimeDiagnostics,
  useRealtimeControls,
  type RealtimeDiagnostics,
  type RealtimeConnectionState,
  type RealtimeTopic,
} from '../lib/useRealtime'
import { useI18n } from '../i18n'
import { Badge } from './ui/badge'

/**
 * 把 Realtime 连接状态映射到 Badge 组件的色调。
 */
function stateTone(state: RealtimeConnectionState): 'success' | 'warning' | 'danger' {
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
 * Compact dot-and-popover indicator for the single `/api/realtime`
 * WebSocket connection. Renders a green dot while `state === 'open'`, red otherwise.
 * Clicking the dot opens a popover with: endpoint URL (copyable), subscribed
 * topics, connected-at / uptime, and reconnect count + manual reconnect
 * button.
 */
export function RealtimeStatusIndicator({
  okLabel,
  degradedLabel,
}: {
  okLabel: string
  degradedLabel: string
}): ReactNode {
  const diagnostics = useRealtimeDiagnostics()
  const { forceReconnect } = useRealtimeControls()
  const [open, setOpen] = useState(false)
  const anyDegraded = diagnostics.state !== 'open'
  const dotClass = anyDegraded ? 'bg-red-500' : 'bg-emerald-500'
  const ariaLabel = anyDegraded ? degradedLabel : okLabel

  // Close popover on outside click.
  useEffect(() => {
    if (!open) return undefined
    const onDocClick = (event: MouseEvent) => {
      const target = event.target
      if (!(target instanceof Element)) return
      if (target.closest('[data-realtime-popover]')) return
      setOpen(false)
    }
    document.addEventListener('mousedown', onDocClick)
    return () => document.removeEventListener('mousedown', onDocClick)
  }, [open])

  return (
    <div className="relative">
      <button
        type="button"
        className="flex h-9 items-center gap-2 rounded-md px-2 text-xs font-medium text-muted-foreground hover:bg-muted"
        onClick={() => setOpen((value) => !value)}
        aria-label={ariaLabel}
        title={ariaLabel}
        data-realtime-popover
      >
        <span className={`h-2.5 w-2.5 rounded-full ${dotClass}`} aria-hidden="true" />
        <span className="hidden sm:inline">{anyDegraded ? degradedLabel : okLabel}</span>
      </button>
      {open && (
        <RealtimePopover
          diagnostics={diagnostics}
          onReconnect={() => {
            forceReconnect()
          }}
          onClose={() => setOpen(false)}
        />
      )}
    </div>
  )
}

interface RealtimePopoverProps {
  readonly diagnostics: RealtimeDiagnostics
  readonly onReconnect: () => void
  readonly onClose: () => void
}

function RealtimePopover({ diagnostics, onReconnect }: RealtimePopoverProps): ReactNode {
  const t = useTranslations()
  const [copied, setCopied] = useState(false)

  useEffect(() => {
    if (!copied) return undefined
    const timer = setTimeout(() => setCopied(false), 1500)
    return () => clearTimeout(timer)
  }, [copied])

  const copyUrl = async () => {
    try {
      if (typeof navigator !== 'undefined' && navigator.clipboard) {
        await navigator.clipboard.writeText(diagnostics.url)
        setCopied(true)
      }
    } catch (err) {
      console.warn('realtime: clipboard write failed', err)
    }
  }

  const topics = useMemo(() => {
    return REALTIME_TOPICS.map((topic) => ({
      topic,
      subscribed: diagnostics.topics.includes(topic),
    }))
  }, [diagnostics.topics])

  return (
    <div
      role="dialog"
      aria-label={t.realtime.connectionOk}
      data-realtime-popover
      className="absolute right-0 z-50 mt-2 w-[22rem] max-w-[calc(100vw-1rem)] rounded-md border bg-popover p-3 text-popover-foreground shadow-md"
    >
      {/* Header: state + endpoint URL */}
      <div className="mb-3 flex items-start justify-between gap-2">
        <div className="min-w-0 flex-1">
          <p className="text-xs font-semibold">
            {diagnostics.state === 'open'
              ? t.realtime.connectionOk
              : diagnostics.state === 'connecting'
                ? t.realtime.connectionDegraded
                : t.realtime.connectionDegraded}
          </p>
          <p className="mt-0.5 break-all font-mono text-[11px] text-muted-foreground">
            {diagnostics.url}
          </p>
        </div>
        <Badge tone={stateTone(diagnostics.state)} className="h-5 shrink-0 px-1.5 text-[10px] uppercase">
          {diagnostics.state}
        </Badge>
      </div>

      {/* Endpoint controls */}
      <div className="mb-3 flex items-center gap-2">
        <button
          type="button"
          onClick={copyUrl}
          className="rounded border border-border px-2 py-1 text-[11px] hover:bg-muted"
        >
          {copied ? t.realtime.copied : t.realtime.copyUrl}
        </button>
        <button
          type="button"
          onClick={onReconnect}
          className="rounded border border-border px-2 py-1 text-[11px] hover:bg-muted"
        >
          {t.realtime.reconnect}
        </button>
      </div>

      {/* Topics grid */}
      <div className="mb-3">
        <p className="mb-1 text-[10px] font-semibold uppercase tracking-wide text-muted-foreground">
          {t.realtime.topics}
        </p>
        {topics.every((row) => !row.subscribed) ? (
          <p className="text-[11px] text-muted-foreground">{t.realtime.inboxEmpty}</p>
        ) : (
          <ul className="grid grid-cols-2 gap-x-2 gap-y-0.5 text-[11px]">
            {topics.map((row) => (
              <li key={row.topic} className="flex items-center gap-1.5">
                <span
                  className={`h-1.5 w-1.5 rounded-full ${
                    row.subscribed ? 'bg-emerald-500' : 'bg-zinc-300 dark:bg-zinc-700'
                  }`}
                  aria-hidden="true"
                />
                <span className={row.subscribed ? 'text-foreground' : 'text-muted-foreground'}>
                  {topicLabel(row.topic, t)}
                </span>
              </li>
            ))}
          </ul>
        )}
      </div>

      {/* Connection metadata */}
      <dl className="grid grid-cols-[auto_1fr] gap-x-2 gap-y-0.5 text-[11px]">
        <dt className="text-muted-foreground">{t.realtime.connectedAt}</dt>
        <dd className="font-mono">{formatTime(diagnostics.lastConnectedAt, t)}</dd>

        <dt className="text-muted-foreground">{t.realtime.uptime}</dt>
        <dd className="font-mono">{formatUptime(diagnostics)}</dd>

        <dt className="text-muted-foreground">{t.realtime.reconnectCount}</dt>
        <dd className="font-mono">{diagnostics.reconnectAttempts}</dd>
      </dl>

      {/* Latency block — primary diagnostic; shows last sample and rolling average over up to 10 samples. */}
      <div className="mt-3 rounded border border-border bg-muted/40 p-2">
        <p className="mb-1 text-[10px] font-semibold uppercase tracking-wide text-muted-foreground">
          {t.realtime.latency}
        </p>
        {diagnostics.avgRttMs === null ? (
          <p className="font-mono text-[11px] text-muted-foreground">{t.realtime.never}</p>
        ) : (
          <div className="flex items-baseline gap-3 font-mono text-[11px]">
            <div>
              <span className="text-muted-foreground">{t.realtime.lastLatency} </span>
              <span className="text-foreground">{diagnostics.lastRttMs}ms</span>
            </div>
            <div className="h-3 w-px bg-border" aria-hidden="true" />
            <div>
              <span className="text-muted-foreground">{t.realtime.avgOfN(diagnostics.probeCount)} </span>
              <span className="text-base font-semibold text-foreground">{diagnostics.avgRttMs}ms</span>
            </div>
          </div>
        )}
      </div>
    </div>
  )
}

function formatTime(ts: number | null, t: Translations): string {
  if (ts === null) return t.realtime.never
  const date = new Date(ts)
  const hh = String(date.getHours()).padStart(2, '0')
  const mm = String(date.getMinutes()).padStart(2, '0')
  const ss = String(date.getSeconds()).padStart(2, '0')
  return `${hh}:${mm}:${ss}`
}

function formatUptime(diagnostics: RealtimeDiagnostics): string {
  if (diagnostics.lastConnectedAt === null) return '—'
  const ms = Date.now() - diagnostics.lastConnectedAt
  if (ms < 0) return '0s'
  const totalSec = Math.floor(ms / 1000)
  const h = Math.floor(totalSec / 3600)
  const m = Math.floor((totalSec % 3600) / 60)
  const s = totalSec % 60
  if (h > 0) return `${h}h ${String(m).padStart(2, '0')}m`
  if (m > 0) return `${m}m ${String(s).padStart(2, '0')}s`
  return `${s}s`
}

function topicLabel(topic: RealtimeTopic, t: Translations): string {
  switch (topic) {
    case 'action_runs':
      return t.realtime.actionRuns
    case 'runs':
      return t.realtime.runsHistory
    case 'pm2_processes':
      return t.realtime.pm2Processes
    case 'term_grid_actions':
      return t.realtime.termGridActions
    case 'probe_events':
      return t.realtime.probeEvents
    default:
      return topic
  }
}

/* ---------- i18n shim ---------- */

interface Translations {
  readonly realtime: {
    readonly connectionOk: string
    readonly connectionDegraded: string
    readonly actionRuns: string
    readonly pm2Processes: string
    readonly termGridActions: string
    readonly runsHistory: string
    readonly probeEvents: string
    readonly topics: string
    readonly connectedAt: string
    readonly uptime: string
    readonly reconnectCount: string
    readonly latency: string
    readonly lastLatency: string
    /** Localized "Avg of last N" — receives the current probe count, ≤ 10. */
    readonly avgOfN: (n: number) => string
    readonly copyUrl: string
    readonly copied: string
    readonly reconnect: string
    readonly never: string
    readonly inboxEmpty: string
  }
}

/**
 * Pulls the realtime-related strings out of the app-wide i18n context. Kept
 * here so the popover is self-contained; the actual translations still live
 * in `web/src/i18n.tsx`.
 */
function useTranslations(): Translations {
  const t = useAppT()
  return useMemo<Translations>(
    () => ({
      realtime: {
        connectionOk: t('realtime.connectionOk'),
        connectionDegraded: t('realtime.connectionDegraded'),
        actionRuns: t('realtime.actionRuns'),
        pm2Processes: t('realtime.pm2Processes'),
        termGridActions: t('realtime.termGridActions'),
        runsHistory: t('realtime.runsHistory'),
        probeEvents: t('realtime.probeEvents'),
        topics: t('realtime.topics'),
        connectedAt: t('realtime.connectedAt'),
        uptime: t('realtime.uptime'),
        reconnectCount: t('realtime.reconnectCount'),
        latency: t('realtime.latency'),
        lastLatency: t('realtime.lastLatency'),
        avgOfN: (n: number) => t('realtime.avgOfN', { n }),
        copyUrl: t('realtime.copyUrl'),
        copied: t('realtime.copied'),
        reconnect: t('realtime.reconnect'),
        never: t('realtime.never'),
        inboxEmpty: t('realtime.inboxEmpty'),
      },
    }),
    [t],
  )
}

function useAppT(): (key: string, values?: Record<string, string | number>) => string {
  return useI18n().t
}

