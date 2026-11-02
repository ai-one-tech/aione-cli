// web/src/features/agent-provider/InstallationDialog.tsx
import { useEffect, useMemo, useRef, useState } from 'react'
import { AlertCircle, Loader2 } from 'lucide-react'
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
  onRetry,
  retryPending = false,
}: {
  open: boolean
  agent: Agent | null
  installation: Installation | null
  onClose: (status?: ApStatus | null) => void
  /**
   * 点击底部「取消」按钮且没有正在运行的 install 时触发：默认回退到 onClose。
   * 父组件如果想在取消时刷新 agent 安装状态，可传入此回调。
   */
  onCancel?: () => void
  onRetry?: () => void
  retryPending?: boolean
}) {
  const { t } = useI18n()
  const [lines, setLines] = useState<LogLine[]>([])
  const [status, setStatus] = useState<ApStatus | null>(installation?.status ?? null)
  const [errorMessage, setErrorMessage] = useState<string | null>(null)
  const [stopPending, setStopPending] = useState(false)
  const [stopError, setStopError] = useState<string | null>(null)
  const logRef = useRef<HTMLDivElement | null>(null)
  const stickToBottomRef = useRef(true)

  // open 变化时重置状态
  useEffect(() => {
    if (!open) return
    setLines([])
    setStatus(installation?.status ?? null)
    setErrorMessage(null)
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
          error?: string | null
        }
        const merged: LogLine[] = [
          ...payload.slice.stdout_lines.map((l) => ({ ...l, stream: 'stdout' as const })),
          ...payload.slice.stderr_lines.map((l) => ({ ...l, stream: 'stderr' as const })),
        ].sort((a, b) => a.seq - b.seq)
        setLines(merged)
        setStatus(payload.status)
        if (payload.error) {
          setErrorMessage(payload.error)
        }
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
        const payload = JSON.parse((ev as MessageEvent).data) as {
          status: ApStatus
          error?: string | null
        }
        setStatus(payload.status)
        if (payload.error) {
          setErrorMessage(payload.error)
        }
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
    const actionText =
      installation?.kind === 'upgrade'
        ? t('agentProvider.installations.upgradeTitle')
        : t('agentProvider.installations.installTitle')
    // 失败状态不要显示在窗口标题上（不明显）；移到日志区域下方突出展示
    if (status === 'failed') {
      return `${agent.display_name} · ${actionText}`
    }
    const statusLabel = status ? t(`agentProvider.installations.status.${status}`) : ''
    return statusLabel ? `${agent.display_name} · ${statusLabel}` : `${agent.display_name} · ${actionText}`
  }, [agent, status, installation?.kind, t])

  function handleClose() {
    onClose(status)
  }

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
      handleClose()
    }
  }

  if (!open || !installation) return null

  return (
    <Dialog open={open} title={title} onClose={handleClose}>
      <div className="space-y-3">
        {stopError && (
          <div className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-xs text-destructive">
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

        {status === 'failed' && (
          <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">
            <div className="flex items-center gap-2 font-medium">
              <AlertCircle className="h-3.5 w-3.5 shrink-0" />
              <span>
                {installation?.kind === 'upgrade'
                  ? t('agentProvider.installations.upgradeFailed')
                  : t('agentProvider.installations.installFailed')}
              </span>
            </div>
            <p className="mt-1.5 text-xs text-destructive/90 pl-6 leading-relaxed">
              {errorMessage ||
                (installation?.kind === 'upgrade'
                  ? t('agentProvider.installations.upgradeFailedDefault')
                  : t('agentProvider.installations.installFailedDefault'))}
            </p>
          </div>
        )}
      </div>

      <div className="mt-4 flex items-center justify-end gap-2 border-t pt-3">
        {status === 'running' && (
          <Button className="h-8 px-2.5 text-xs"
            type="button"
            variant="destructive"
            onClick={handleCancel}
            disabled={stopPending}
          >
            {stopPending ? t('common.loading') : t('agentProvider.installations.cancel')}
          </Button>
        )}
        {status === 'failed' && onRetry && (
          <Button className="h-8 px-2.5 text-xs"
            type="button"
            onClick={onRetry}
            disabled={retryPending}
          >
            {retryPending && (
              <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" aria-hidden="true" />
            )}
            {t('agentProvider.installations.retry')}
          </Button>
        )}
        <Button className="h-8 px-2.5 text-xs" type="button" variant="ghost" onClick={handleClose}>
          {t('agentProvider.installations.close')}
        </Button>
      </div>
    </Dialog>
  )
}
