import { useState } from 'react'
import Globe from 'lucide-react/dist/esm/icons/globe'

import { Button } from '../../components/ui/button'
import { usePortsForTarget } from '../../lib/ports'
import { useI18n } from '../../i18n'
import { cn } from '../../lib/utils'
import { PortsDialog } from './PortsDialog'

/**
 * 目标（action run / pm2 进程）监听端口的入口图标。
 *
 * - 放在卡片状态徽章旁：检测到端口时地球为绿色，未检测到为灰色。
 * - 绿色时可点击，打开 `PortsDialog` 查看/配置所有监听端口的动态域名。
 *
 * 端口本身仍通过 `usePortsForTarget` 只读订阅，数据源是 realtime `ports` topic。
 */
export function PortsBar({
  targetKind,
  targetId,
}: {
  targetKind: 'action' | 'pm2'
  targetId: string
}) {
  const { t } = useI18n()
  const ports = usePortsForTarget(targetKind, targetId)
  const [open, setOpen] = useState(false)

  const hasPorts = ports.length > 0

  return (
    <>
      <Button
        type="button"
        variant="ghost"
        className={cn(
          'h-5 w-5 px-0',
          hasPorts
            ? 'text-emerald-600 hover:text-emerald-600 hover:bg-emerald-500/10 dark:text-emerald-400'
            : 'text-muted-foreground hover:text-muted-foreground hover:bg-muted/50',
        )}
        onClick={(event) => {
          event.stopPropagation()
          setOpen(true)
        }}
        aria-label={t('ports.dialogTitle', { target: targetId })}
        title={t('ports.dialogTitle', { target: targetId })}
        disabled={!hasPorts}
      >
        <Globe className="h-3.5 w-3.5" />
      </Button>
      {open && (
        <PortsDialog targetKind={targetKind} targetId={targetId} onClose={() => setOpen(false)} />
      )}
    </>
  )
}
