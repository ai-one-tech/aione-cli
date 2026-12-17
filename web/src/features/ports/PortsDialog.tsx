import { useState } from 'react'
import Globe from 'lucide-react/dist/esm/icons/globe'
import ExternalLink from 'lucide-react/dist/esm/icons/external-link'
import Settings2 from 'lucide-react/dist/esm/icons/settings-2'

import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '../../components/ui/table'
import { usePortsForTarget } from '../../lib/ports'
import { useI18n } from '../../i18n'
import type { PortEntry } from '../../types'
import { TunnelEditorDialog } from './TunnelEditorDialog'

/**
 * 目标（action run / pm2 进程）监听端口的弹窗。
 *
 * - 只读订阅 `usePortsForTarget(kind, id)`，以表格列出端口与公网域名。
 * - 每行末的「设置域名」按钮打开 `TunnelEditorDialog`，为该端口配置 / 移除
 *   动态域名（localtunnel）。
 * - 域名列显示 lt 分配到的公网 URL（可点击打开 / 复制），无配置时显示占位。
 */
export function PortsDialog({
  targetKind,
  targetId,
  onClose,
}: {
  targetKind: 'action' | 'pm2'
  targetId: string
  onClose: () => void
}) {
  const { t } = useI18n()
  const ports = usePortsForTarget(targetKind, targetId)
  const [editingPort, setEditingPort] = useState<number | null>(null)

  const editingEntry = ports.find((p) => p.port === editingPort) ?? null

  return (
    <Dialog
      open
      title={t('ports.dialogTitle', { target: targetId })}
      onClose={onClose}
      className="max-w-2xl"
    >
      {ports.length === 0 ? (
        <div className="flex flex-col items-center gap-2 py-10 text-muted-foreground">
          <Globe className="h-6 w-6 opacity-40" aria-hidden />
          <p className="text-xs">{t('ports.dialogEmpty')}</p>
        </div>
      ) : (
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead className="w-24">{t('ports.colPort')}</TableHead>
              <TableHead>{t('ports.colDomain')}</TableHead>
              <TableHead className="w-20">{t('ports.colAutoStart')}</TableHead>
              <TableHead className="w-12" aria-label={t('ports.colAction')} />
            </TableRow>
          </TableHeader>
          <TableBody>
            {ports.map((entry) => (
              <PortRow
                key={entry.port}
                entry={entry}
                onEdit={() => setEditingPort(entry.port)}
              />
            ))}
          </TableBody>
        </Table>
      )}

      {editingEntry && (
        <TunnelEditorDialog
          targetKind={targetKind}
          targetId={targetId}
          entry={editingEntry}
          onClose={() => setEditingPort(null)}
        />
      )}
    </Dialog>
  )
}

function PortRow({
  entry,
  onEdit,
}: {
  entry: PortEntry
  onEdit: () => void
}) {
  const { t } = useI18n()
  const tunnel = entry.tunnel

  return (
    <TableRow>
      <TableCell className="font-mono text-xs font-medium">{entry.port}</TableCell>
      <TableCell>
        {tunnel?.url ? (
          <span className="flex min-w-0 items-center gap-1.5">
            <a
              href={tunnel.url}
              target="_blank"
              rel="noreferrer"
              className="truncate font-mono text-xs text-primary hover:underline"
            >
              {tunnel.url}
            </a>
            <ExternalLink className="h-3.5 w-3.5 shrink-0 text-muted-foreground" aria-hidden />
          </span>
        ) : (
          <span className="text-xs text-muted-foreground">{t('ports.dialogNoDomain')}</span>
        )}
      </TableCell>
      <TableCell>
        {tunnel ? (
          <span
            className={
              tunnel.auto_start
                ? 'text-xs text-emerald-600 dark:text-emerald-400'
                : 'text-xs text-muted-foreground'
            }
          >
            {tunnel.auto_start ? t('ports.autoStartOn') : t('ports.autoStartOff')}
          </span>
        ) : (
          <span className="text-xs text-muted-foreground">—</span>
        )}
      </TableCell>
      <TableCell>
        <Button
          type="button"
          variant="ghost"
          className="h-6 w-6 px-0"
          onClick={onEdit}
          aria-label={t('ports.dialogEdit', { port: entry.port })}
          title={t('ports.dialogEdit', { port: entry.port })}
        >
          <Settings2 className="h-3.5 w-3.5" />
        </Button>
      </TableCell>
    </TableRow>
  )
}
