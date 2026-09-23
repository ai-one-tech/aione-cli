import Eraser from 'lucide-react/dist/esm/icons/eraser'
import Maximize2 from 'lucide-react/dist/esm/icons/maximize-2'
import Play from 'lucide-react/dist/esm/icons/play'
import RefreshCw from 'lucide-react/dist/esm/icons/refresh-cw'
import RotateCw from 'lucide-react/dist/esm/icons/rotate-cw'
import Square from 'lucide-react/dist/esm/icons/square'
import Trash2 from 'lucide-react/dist/esm/icons/trash-2'
import { Badge } from '../../components/ui/badge'
import { Button } from '../../components/ui/button'
import { Kbd } from '../../components/ui/kbd'
import { ShortcutOverlay, type ShortcutOperation } from '../../components/ui/shortcut-overlay'
import { PortsBar } from '../ports/PortsBar'
import { cn } from '../../lib/utils'
import { formatUptime, pm2Tone } from '../../lib/pm2'
import type { Pm2Process } from '../../types'
import { statusLabel, useI18n } from '../../i18n'

/**
 * 紧凑列表行 —— list 显示方式下 Pm2ProcessCard 的替代渲染，不内嵌终端日志
 * 面板（日志通过「展开日志」弹窗查看），其余状态/操作与 Pm2ProcessCard 保持一致。
 */
export function Pm2ListRow({
  process,
  hasLogs,
  pm2ActionPending,
  flushLogsPending,
  onAction,
  onDelete,
  onClearLogs,
  onExpandLogs,
  shortcutIndex,
  shortcutSelected = false,
  shortcutReady = true,
  shortcutDimmed = false,
  highlighted = false,
}: {
  process: Pm2Process
  hasLogs: boolean
  pm2ActionPending: boolean
  flushLogsPending: boolean
  onAction: (id: number, action: 'start' | 'stop' | 'restart' | 'reload') => void
  onDelete: (process: Pm2Process) => void
  onClearLogs: (processId: number) => void
  onExpandLogs: (process: Pm2Process) => void
  shortcutIndex?: number
  shortcutSelected?: boolean
  shortcutReady?: boolean
  shortcutDimmed?: boolean
  highlighted?: boolean
}) {
  const { t } = useI18n()
  const isOnline = process.status === 'online'

  const shortcutOperations: ShortcutOperation[] = [
    { digit: '1', icon: Play, label: t('pm2.start'), disabled: isOnline || pm2ActionPending },
    { digit: '2', icon: RefreshCw, label: t('pm2.restart'), disabled: pm2ActionPending },
    { digit: '3', icon: Square, label: t('pm2.stop'), disabled: !isOnline || pm2ActionPending },
    { digit: '4', icon: Eraser, label: t('pm2.clearLogs'), disabled: !hasLogs || flushLogsPending },
  ]

  return (
    <div
      data-shortcut-selected={shortcutSelected || undefined}
      data-card-id={process.name}
      className={cn(
        'relative flex min-w-0 flex-wrap items-center gap-x-3 gap-y-2 rounded-lg border bg-card px-3 py-2.5 text-card-foreground shadow-sm transition-all duration-150',
        shortcutSelected && 'ring-2 ring-primary shadow-md',
        shortcutDimmed && 'opacity-50',
        highlighted && 'ring-2 ring-amber-400 shadow-md',
      )}
    >
      <div className="flex min-w-0 flex-1 items-center gap-2">
        {shortcutIndex !== undefined && (
          <Kbd
            aria-label={t('pm2.shortcutHint.cellLabel', { index: shortcutIndex })}
            className="shrink-0 border-border bg-muted/50 px-2 font-mono text-xs font-normal text-muted-foreground shadow-none"
          >
            {shortcutIndex}
          </Kbd>
        )}
        <Badge className="shrink-0" tone="default" title={process.namespace || 'default'}>
          {process.namespace || 'default'}
        </Badge>
        <h2 className="min-w-0 flex-1 truncate text-sm font-semibold" title={process.name}>
          {process.name}
        </h2>
        <span className="shrink-0 text-xs text-muted-foreground">pm_id: {process.id}</span>
      </div>

      <div className="flex shrink-0 flex-wrap items-center gap-1">
        {process.uptime ? (
          <span className="shrink-0 text-xs font-medium text-primary tabular-nums">
            {t('pm2.uptime')}: {formatUptime(process.uptime)}
          </span>
        ) : null}
        <Badge tone={pm2Tone(process.status)}>{statusLabel(t, process.status)}</Badge>
        <PortsBar targetKind="pm2" targetId={process.name} />
        <Button
          variant="ghost"
          className="h-6 w-6 px-0"
          onClick={() => onAction(process.id, 'start')}
          disabled={isOnline || pm2ActionPending}
          aria-label={t('pm2.start')}
          title={t('pm2.start')}
        >
          <Play className="h-4 w-4" />
        </Button>
        <Button
          variant="ghost"
          className="h-6 w-6 px-0"
          onClick={() => onAction(process.id, 'stop')}
          disabled={!isOnline || pm2ActionPending}
          aria-label={t('pm2.stop')}
          title={t('pm2.stop')}
        >
          <Square className="h-4 w-4" />
        </Button>
        <Button
          variant="ghost"
          className="h-6 w-6 px-0"
          onClick={() => onAction(process.id, 'restart')}
          disabled={pm2ActionPending}
          aria-label={t('pm2.restart')}
          title={t('pm2.restart')}
        >
          <RefreshCw className="h-4 w-4" />
        </Button>
        <Button
          variant="ghost"
          className="h-6 w-6 px-0"
          onClick={() => onAction(process.id, 'reload')}
          disabled={pm2ActionPending}
          aria-label={t('pm2.reload')}
          title={t('pm2.reload')}
        >
          <RotateCw className="h-4 w-4" />
        </Button>
        <Button
          variant="ghost"
          className="h-6 w-6 px-0"
          onClick={() => onClearLogs(process.id)}
          disabled={!hasLogs || flushLogsPending}
          aria-label={t('pm2.clearLogs')}
          title={t('pm2.clearLogs')}
        >
          <Eraser className="h-4 w-4" />
        </Button>
        <Button
          variant="ghost"
          className="h-6 w-6 px-0"
          onClick={() => onExpandLogs(process)}
          disabled={!hasLogs}
          aria-label={t('pm2.expandLogs')}
          title={t('pm2.expandLogs')}
        >
          <Maximize2 className="h-4 w-4" />
        </Button>
        <Button
          variant="ghost"
          className="h-6 w-6 px-0 text-destructive hover:text-destructive hover:bg-destructive/10"
          onClick={() => onDelete(process)}
          aria-label={t('pm2.deleteProcess')}
          title={t('pm2.deleteProcess')}
        >
          <Trash2 className="h-4 w-4" />
        </Button>
      </div>

      {shortcutSelected && (
        <ShortcutOverlay
          ready={shortcutReady}
          title={t('pm2.shortcutHint.title')}
          escapeHint={t('pm2.shortcutHint.escape')}
          loadingHint={t('pm2.shortcutHint.loading')}
          operations={shortcutOperations}
        />
      )}
    </div>
  )
}
