// web/src/features/agent-provider/InstallationDialog.tsx
import { useEffect, useMemo, useRef, useState } from 'react'
import { Dialog } from '../../components/ui/dialog'
import { Button } from '../../components/ui/button'
import { isScrolledToBottom, scrollElementToBottom, stripAnsi } from '../../lib/logs'
import { useI18n } from '../../i18n'
import type { Agent, Installation } from './types'

type ApStatus = 'running' | 'success' | 'failed' | 'stopped'

type LogLine = {
  seq: number
  created_at: string
  stream: 'stdout' | 'stderr'
  data: string
}

function eventStreamUrl(installationId: string): string {
  const base = (import.meta.env.VITE_API_BASE_URL ??
    (import.meta.env.DEV ? 'http://127.0.0.1:37891' : '')).replace(/\/$/, '')
  return `${base}/api/agent-provider/installations/${encodeURIComponent(installationId)}/logs/events`
}

export function InstallationDialog({
  open,
  agent,
  installation,
  onClose,
  onCancel,
}: {
  open: boolean
  agent: Agent | null
  installation: Installation | null
  onClose: () => void
  /**
   * 点击底部「取消」按钮且没有正在运行的 install 时触发：默认回退到 onClose。
   * 父组件如果想在取消时刷新 agent 安装状态，可传入此回调。
   */
  onCancel?: () => void
}) {
  const { t } = useI18n()
  const [lines, setLines] = useState<LogLine[]>([])
  const [status, setStatus] = useState<ApStatus | null>(installation?.status ?? null)
  const [stopPending, setStopPending] = useState(false)
  const [stopError, setStopError] = useState<string | null>(null)
  const logRef = useRef<HTMLDivElement | null>(null)
  const stickToBottomRef = useRef(true)

  // open 变化时重置状态
  useEffect(() => {
    if (!open) return
    setLines([])
    setStatus(installation?.status ?? null)
    setStopError(null)
  }, [open, installation?.id])

  // 自动滚到底（用户向上滚时停止）
  useEffect(() => {
    const el = logRef.current
    if (!el) return
    const onScroll = () => {
      stickToBottomRef.current = isScrolledToBottom(el)
    }
    el.addEventListener('scroll', onScroll)
    return () => el.removeEventListener('scroll', onScroll)
  }, [open])

  useEffect(() => {
    const el = logRef.current
    if (el && stickToBottomRef.current) {
      scrollElementToBottom(el)
    }
  }, [lines.length, open])

  // SSE 订阅
  useEffect(() => {
    if (!open || !installation?.id) return
    const url = eventStreamUrl(installation.id)
    const es = new EventSource(url, { withCredentials: true })

    es.addEventListener('snapshot', (ev) => {
      try {
        const payload = JSON.parse((ev as MessageEvent).data) as {
          slice: { stdout_lines: LogLine[]; stderr_lines: LogLine[] }
          status: ApStatus
        }
        const merged: LogLine[] = [
          ...payload.slice.stdout_lines.map((l) => ({ ...l, stream: 'stdout' as const })),
          ...payload.slice.stderr_lines.map((l) => ({ ...l, stream: 'stderr' as const })),
        ].sort((a, b) => a.seq - b.seq)
        setLines(merged)
        setStatus(payload.status)
      } catch (e) {
        console.error('snapshot parse failed', e)
      }
    })

    es.addEventListener('log', (ev) => {
      try {
        const payload = JSON.parse((ev as MessageEvent).data) as {
          slice: { stdout_lines: Omit<LogLine, 'stream'>[]; stderr_lines: Omit<LogLine, 'stream'>[] }
        }
        const incoming: LogLine[] = [
          ...payload.slice.stdout_lines.map((l) => ({ ...l, stream: 'stdout' as const })),
          ...payload.slice.stderr_lines.map((l) => ({ ...l, stream: 'stderr' as const })),
        ]
        setLines((prev) => {
          const known = new Set(prev.map((l) => l.seq))
          const fresh = incoming.filter((l) => !known.has(l.seq))
          if (fresh.length === 0) return prev
          return [...prev, ...fresh].sort((a, b) => a.seq - b.seq)
        })
      } catch (e) {
        console.error('log parse failed', e)
      }
    })

    es.addEventListener('status', (ev) => {
      try {
        const payload = JSON.parse((ev as MessageEvent).data) as { status: ApStatus }
        setStatus(payload.status)
      } catch (e) {
        console.error('status parse failed', e)
      }
    })

    es.onerror = () => {
      // 后端终态会主动关流，这里只关不重连
      es.close()
    }

    return () => {
      es.close()
    }
  }, [open, installation?.id])

  const title = useMemo(() => {
    if (!agent) return t('agentProvider.installations.title')
    const statusLabel = status ? t(`agentProvider.installations.status.${status}`) : ''
    return `${agent.display_name} · ${statusLabel}`
  }, [agent, status, t])

  // 「取消」 = 取消正在运行的安装进程（调 stop），若 install 已经终态就只是关弹窗
  async function handleCancel() {
    if (status === 'running' && installation?.action_run_id) {
      setStopPending(true)
      setStopError(null)
      try {
        const res = await fetch(
          `/api/action-runs/${encodeURIComponent(installation.action_run_id)}/stop`,
          {
            method: 'POST',
            credentials: 'include',
          },
        )
        if (!res.ok) {
          const text = await res.text()
          throw new Error(text || res.statusText)
        }
        // 状态由 SSE 推 'stopped'，此处不需要手动 setStatus
      } catch (e) {
        setStopError(e instanceof Error ? e.message : String(e))
        // 停止失败时不关弹窗，让用户看到错误并重试
        return
      } finally {
        setStopPending(false)
      }
    }
    if (onCancel) {
      onCancel()
    } else {
      onClose()
    }
  }

  if (!open || !installation) return null

  return (
    <Dialog open={open} title={title} onClose={onClose}>
      <div className="space-y-3">
        {stopError && (
          <div className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-sm text-destructive">
            {stopError}
          </div>
        )}
        <div
          ref={logRef}
          className="max-h-[60vh] min-h-[200px] overflow-auto rounded-md border bg-muted/30 p-3 font-mono text-xs leading-5"
        >
          {lines.length === 0 ? (
            <p className="text-muted-foreground">{t('agentProvider.installations.empty')}</p>
          ) : (
            lines.map((l) => (
              <div
                key={`${l.stream}-${l.seq}`}
                className={l.stream === 'stderr' ? 'text-destructive' : 'text-foreground'}
              >
                {stripAnsi(l.data)}
              </div>
            ))
          )}
        </div>
      </div>
      <div className="mt-4 flex items-center justify-end gap-2 border-t pt-3">
        <Button
          type="button"
          variant={status === 'running' ? 'destructive' : 'ghost'}
          onClick={handleCancel}
          disabled={stopPending}
        >
          {stopPending ? t('common.loading') : t('agentProvider.installations.cancel')}
        </Button>
        <Button type="button" variant="ghost" onClick={onClose}>
          {t('agentProvider.installations.close')}
        </Button>
      </div>
    </Dialog>
  )
}
