import { useEffect, useMemo, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import Loader2 from 'lucide-react/dist/esm/icons/loader-2'
import Copy from 'lucide-react/dist/esm/icons/copy'
import ExternalLink from 'lucide-react/dist/esm/icons/external-link'

import { Button } from '../../components/ui/button'
import { Checkbox } from '../../components/ui/checkbox'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { api } from '../../lib/api'
import { pushToast } from '../../lib/toast'
import { deletePortTunnel, portsStore, setPortTunnel } from '../../lib/ports'
import { useI18n } from '../../i18n'
import type { AppSettings, PortEntry, PortTunnelStatus } from '../../types'

/**
 * 单个端口的动态域名编辑弹窗：填子域名（留空=随机）、保存起隧道 / 取消删隧道，
 * 实时显示 lt 分配到的公网 URL 与状态。
 *
 * 由 PortsDialog 在每个端口行的「设置」按钮里打开。渲染方需要保证传入的
 * `entry` 在其打开期间引用稳定（配合 `key={entry.port}`）。
 */
export function TunnelEditorDialog({
  targetKind,
  targetId,
  entry,
  onClose,
}: {
  targetKind: 'action' | 'pm2'
  targetId: string
  entry: PortEntry
  onClose: () => void
}) {
  const { t } = useI18n()
  const tunnel = entry.tunnel
  const [subdomain, setSubdomain] = useState(tunnel?.subdomain ?? '')
  const [autoStart, setAutoStart] = useState(tunnel?.auto_start ?? false)
  const [saving, setSaving] = useState(false)
  const [removing, setRemoving] = useState(false)

  // 编辑其它端口时组件复用，重挂 entry 后同步一次输入框初值。
  useEffect(() => {
    setSubdomain(entry.tunnel?.subdomain ?? '')
    setAutoStart(entry.tunnel?.auto_start ?? false)
  }, [entry.port, entry.tunnel?.subdomain, entry.tunnel?.auto_start])

  const settingsQuery = useQuery({
    queryKey: ['settings'],
    queryFn: ({ signal }) => api<AppSettings>('/api/settings', { signal }),
  })
  const suffix = settingsQuery.data?.lt_domain_suffix?.trim() ?? ''

  const trimmedSubdomain = subdomain.trim()
  const preview = useMemo(() => {
    if (!suffix) return null
    const label = trimmedSubdomain || t('ports.randomLabel')
    return `${label}.${suffix}`
  }, [suffix, trimmedSubdomain, t])

  async function handleSave() {
    setSaving(true)
    try {
      // 后端会同步等待 lt 分配好域名再返回；拿返回的 tunnel 立刻刷新本地端口列表，
      // 不必等 realtime delta，避免保存后短暂闪「未分配」。
      const info = await setPortTunnel(
        targetKind,
        targetId,
        entry.port,
        trimmedSubdomain || undefined,
        autoStart,
      )
      portsStore.applyTunnelUpdate(targetKind, targetId, entry.port, info)
      pushToast('success', t('ports.tunnelSaved'))
      onClose()
    } catch (err) {
      pushToast('error', err instanceof Error ? err.message : t('ports.tunnelSaveFailed'))
    } finally {
      setSaving(false)
    }
  }

  async function handleRemove() {
    setRemoving(true)
    try {
      await deletePortTunnel(targetKind, targetId, entry.port)
      pushToast('success', t('ports.tunnelRemoved'))
      onClose()
    } catch (err) {
      pushToast('error', err instanceof Error ? err.message : t('ports.tunnelRemoveFailed'))
    } finally {
      setRemoving(false)
    }
  }

  async function copyUrl(url: string) {
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(url)
        pushToast('success', t('ports.urlCopied'))
      }
    } catch {
      // 剪贴板不可用时静默：用户仍可手动选中链接复制。
    }
  }

  const busy = saving || removing

  return (
    <Dialog
      open
      title={t('ports.tunnelTitle', { port: entry.port })}
      onClose={onClose}
      className="max-w-md"
      footer={
        <>
          {tunnel?.enabled && (
            <Button
              type="button"
              variant="destructive"
              className="h-8 px-2.5 text-xs mr-auto"
              onClick={handleRemove}
              disabled={busy}
            >
              {removing ? t('common.saving') : t('ports.removeTunnel')}
            </Button>
          )}
          <Button className="h-8 px-2.5 text-xs" type="button" variant="outline" onClick={onClose} disabled={busy}>
            {t('common.cancel')}
          </Button>
          <Button className="h-8 px-2.5 text-xs" type="button" onClick={handleSave} disabled={busy}>
            {saving ? t('common.saving') : t('ports.saveTunnel')}
          </Button>
        </>
      }
    >
      <div className="space-y-4">
        <div className="space-y-2">
          <label htmlFor="tunnel-subdomain" className="block text-xs font-medium">
            {t('ports.subdomainLabel')}
          </label>
          <Input className="h-8 text-xs"
            id="tunnel-subdomain"
            value={subdomain}
            onChange={(event) => setSubdomain(event.target.value)}
            placeholder={t('ports.subdomainPlaceholder')}
            autoFocus
          />
          <p className="text-xs text-muted-foreground">{t('ports.subdomainHint')}</p>
          {preview && (
            <p className="text-xs text-muted-foreground">
              {t('ports.preview')}{' '}
              <span className="font-mono text-foreground">{preview}</span>
            </p>
          )}
        </div>

        <label className="flex cursor-pointer items-center gap-2 rounded-md border bg-card px-3 py-2">
          <Checkbox
            checked={autoStart}
            onChange={(event) => setAutoStart(event.target.checked)}
          />
          <div className="space-y-0.5">
            <span className="text-xs font-medium">{t('ports.autoStartLabel')}</span>
            <p className="text-xs text-muted-foreground">{t('ports.autoStartHint')}</p>
          </div>
        </label>

        {tunnel != null && (
          <div className="space-y-2 rounded-md border border-border/60 bg-muted/30 p-3">
            <div className="flex items-center gap-2 text-xs">
              <span className="text-muted-foreground">{t('ports.status')}</span>
              <TunnelStatusLabel status={tunnel.status} />
            </div>
            {tunnel.url && (
              <div className="flex items-center gap-2">
                <a
                  href={tunnel.url}
                  target="_blank"
                  rel="noreferrer"
                  className="flex min-w-0 items-center gap-1 text-xs text-primary hover:underline"
                >
                  <span className="truncate font-mono">{tunnel.url}</span>
                  <ExternalLink className="h-3.5 w-3.5 shrink-0" aria-hidden />
                </a>
                <button
                  type="button"
                  onClick={() => copyUrl(tunnel.url as string)}
                  className="shrink-0 text-muted-foreground hover:text-foreground"
                  title={t('ports.copyUrl')}
                >
                  <Copy className="h-3.5 w-3.5" aria-hidden />
                </button>
              </div>
            )}
            {tunnel.error && (
              <p className="text-xs text-destructive">{tunnel.error}</p>
            )}
          </div>
        )}
      </div>
    </Dialog>
  )
}

function TunnelStatusLabel({ status }: { status: PortTunnelStatus }) {
  const { t } = useI18n()
  if (status === 'starting') {
    return (
      <span className="inline-flex items-center gap-1 text-primary">
        <Loader2 className="h-3 w-3 animate-spin" aria-hidden />
        {t('ports.statusStarting')}
      </span>
    )
  }
  if (status === 'active') {
    return <span className="text-emerald-600 dark:text-emerald-400">{t('ports.statusActive')}</span>
  }
  if (status === 'error') {
    return <span className="text-destructive">{t('ports.statusError')}</span>
  }
  return <span className="text-muted-foreground">{t('ports.statusStopped')}</span>
}
