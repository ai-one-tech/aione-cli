import { useState } from 'react'
import { Button } from '../../components/ui/button'
import { Checkbox } from '../../components/ui/checkbox'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { useI18n } from '../../i18n'
import { createIntranetTunnel, updateIntranetTunnel, type IntranetTunnelRecord } from '../../lib/api'
import { pushToast } from '../../lib/toast'

const DEFAULT_FORWARD_HOST = '127.0.0.1'

/**
 * 「内网穿透」的新建/编辑表单弹窗，由 `IntranetTunnelTool` 挂载。
 *
 * 类型字段用 Select 而不是纯文本展示——目前唯一取值是 `localtunnel`，为未来
 * 接入 ngrok/frp 等实现方式预留同一个交互位置，避免到时候重新设计表单布局。
 *
 * 传入 `record` 即进入编辑模式：只对 `source = manual` 的记录开放（由调用方
 * 保证），字段用该记录的当前值初始化，保存时调 `updateIntranetTunnel` 而不是
 * `createIntranetTunnel`；不带 `provider`——编辑不允许更换实现方式。
 */
export function IntranetTunnelFormDialog({
  record,
  onClose,
  onCreated,
}: {
  record?: IntranetTunnelRecord
  onClose: () => void
  onCreated: () => void
}) {
  const { t } = useI18n()
  const isEditing = record !== undefined
  const [name, setName] = useState(record?.name ?? '')
  const [subdomain, setSubdomain] = useState(record?.subdomain ?? '')
  const [forwardHost, setForwardHost] = useState(record?.forward_host ?? DEFAULT_FORWARD_HOST)
  const [port, setPort] = useState(record ? String(record.port) : '')
  const [autoStart, setAutoStart] = useState(record?.auto_start ?? false)
  const [saving, setSaving] = useState(false)

  async function handleSave() {
    const trimmedName = name.trim()
    if (!trimmedName) {
      pushToast('error', t('localTools.intranetTunnel.form.nameRequired'))
      return
    }
    const trimmedHost = forwardHost.trim()
    if (!trimmedHost) {
      pushToast('error', t('localTools.intranetTunnel.form.forwardHostRequired'))
      return
    }
    const trimmedPort = port.trim()
    if (!trimmedPort) {
      pushToast('error', t('localTools.intranetTunnel.form.portRequired'))
      return
    }
    const portNum = Number(trimmedPort)
    if (!Number.isInteger(portNum) || portNum < 1 || portNum > 65535) {
      pushToast('error', t('localTools.intranetTunnel.form.portInvalid'))
      return
    }
    const trimmedSubdomain = subdomain.trim()

    setSaving(true)
    try {
      if (isEditing) {
        const updated = await updateIntranetTunnel(record.id, {
          name: trimmedName,
          forward_host: trimmedHost,
          port: portNum,
          subdomain: trimmedSubdomain || undefined,
          auto_start: autoStart,
        })
        pushToast(
          'success',
          t('localTools.intranetTunnel.updateSuccess', { name: updated.name || trimmedName }),
        )
      } else {
        const created = await createIntranetTunnel({
          provider: 'localtunnel',
          name: trimmedName,
          forward_host: trimmedHost,
          port: portNum,
          subdomain: trimmedSubdomain || undefined,
          auto_start: autoStart,
        })
        pushToast('success', t('localTools.intranetTunnel.createSuccess', { name: created.name || trimmedName }))
      }
      onCreated()
      onClose()
    } catch (err) {
      pushToast(
        'error',
        err instanceof Error
          ? err.message
          : isEditing
            ? t('localTools.intranetTunnel.updateFailedGeneric')
            : t('localTools.intranetTunnel.form.saveFailedGeneric'),
      )
    } finally {
      setSaving(false)
    }
  }

  return (
    <Dialog
      open
      title={isEditing ? t('localTools.intranetTunnel.form.editTitle') : t('localTools.intranetTunnel.form.title')}
      onClose={onClose}
      className="max-w-md"
      footer={
        <>
          <Button className="h-8 px-2.5 text-xs" type="button" variant="outline" onClick={onClose} disabled={saving}>
            {t('common.cancel')}
          </Button>
          <Button className="h-8 px-2.5 text-xs" type="button" onClick={() => void handleSave()} disabled={saving}>
            {saving ? t('common.saving') : t('localTools.intranetTunnel.form.save')}
          </Button>
        </>
      }
    >
      <div className="space-y-4">
        <div className="space-y-2">
          <label htmlFor="intranet-tunnel-provider" className="block text-xs font-medium">
            {t('localTools.intranetTunnel.form.providerLabel')}
          </label>
          <select
            id="intranet-tunnel-provider"
            value="localtunnel"
            onChange={() => {}}
            className="flex h-9 w-full rounded-md border border-input bg-background px-3 py-2 text-xs text-foreground ring-offset-background focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2"
          >
            <option value="localtunnel">{t('localTools.intranetTunnel.provider.localtunnel')}</option>
          </select>
        </div>

        <div className="space-y-2">
          <label htmlFor="intranet-tunnel-name" className="block text-xs font-medium">
            {t('localTools.intranetTunnel.form.nameLabel')}
          </label>
          <Input className="h-8 text-xs"
            id="intranet-tunnel-name"
            value={name}
            onChange={(event) => setName(event.target.value)}
            placeholder={t('localTools.intranetTunnel.form.namePlaceholder')}
            autoFocus
          />
        </div>

        <div className="space-y-2">
          <label htmlFor="intranet-tunnel-subdomain" className="block text-xs font-medium">
            {t('localTools.intranetTunnel.form.subdomainLabel')}
          </label>
          <Input className="h-8 text-xs"
            id="intranet-tunnel-subdomain"
            value={subdomain}
            onChange={(event) => setSubdomain(event.target.value)}
            placeholder={t('localTools.intranetTunnel.form.subdomainPlaceholder')}
          />
          <p className="text-xs text-muted-foreground">
            {t('localTools.intranetTunnel.form.subdomainHint')}
          </p>
        </div>

        <div className="grid grid-cols-2 gap-3">
          <div className="space-y-2">
            <label htmlFor="intranet-tunnel-forward-host" className="block text-xs font-medium">
              {t('localTools.intranetTunnel.form.forwardHostLabel')}
            </label>
            <Input className="h-8 text-xs"
              id="intranet-tunnel-forward-host"
              value={forwardHost}
              onChange={(event) => setForwardHost(event.target.value)}
              placeholder={t('localTools.intranetTunnel.form.forwardHostPlaceholder')}
            />
          </div>
          <div className="space-y-2">
            <label htmlFor="intranet-tunnel-port" className="block text-xs font-medium">
              {t('localTools.intranetTunnel.form.portLabel')}
            </label>
            <Input className="h-8 text-xs"
              id="intranet-tunnel-port"
              type="number"
              min={1}
              max={65535}
              value={port}
              onChange={(event) => setPort(event.target.value)}
              placeholder={t('localTools.intranetTunnel.form.portPlaceholder')}
            />
          </div>
        </div>

        <label className="flex cursor-pointer items-center gap-2 rounded-md border bg-card px-3 py-2">
          <Checkbox
            checked={autoStart}
            onChange={(event) => setAutoStart(event.target.checked)}
          />
          <div className="space-y-0.5">
            <span className="text-xs font-medium">
              {t('localTools.intranetTunnel.form.autoStartLabel')}
            </span>
            <p className="text-xs text-muted-foreground">
              {t('localTools.intranetTunnel.form.autoStartHint')}
            </p>
          </div>
        </label>
      </div>
    </Dialog>
  )
}
