import Eraser from 'lucide-react/dist/esm/icons/eraser'
import Eye from 'lucide-react/dist/esm/icons/eye'
import History from 'lucide-react/dist/esm/icons/history'
import Maximize2 from 'lucide-react/dist/esm/icons/maximize-2'
import Pencil from 'lucide-react/dist/esm/icons/pencil'
import Play from 'lucide-react/dist/esm/icons/play'
import RefreshCw from 'lucide-react/dist/esm/icons/refresh-cw'
import Square from 'lucide-react/dist/esm/icons/square'
import Trash2 from 'lucide-react/dist/esm/icons/trash-2'
import { Badge } from '../../components/ui/badge'
import { Button } from '../../components/ui/button'
import { Kbd } from '../../components/ui/kbd'
import { ShortcutOverlay, type ShortcutOperation } from '../../components/ui/shortcut-overlay'
import { PortsBar } from '../ports/PortsBar'
import { GitStatusLine } from '../git/GitStatusLine'
import { statusTone } from '../../lib/actions'
import { formatDuration } from '../../lib/duration'
import { useRunningDuration } from '../../lib/useRunningDuration'
import { cn } from '../../lib/utils'
import type { ActionDefinition, ActionRun } from '../../types'
import { statusLabel, useI18n } from '../../i18n'

/**
 * 紧凑列表行 —— list 显示方式下 ActionCard 的替代渲染，不内嵌终端日志面板
 * （日志通过「展开日志」弹窗查看），其余状态/操作与 ActionCard 保持一致。
 */
export function ActionListRow({
  action,
  run,
  clearLogsPending,
  onSelect,
  onEdit,
  onView,
  onDelete,
  onRun,
  onRestart,
  onStop,
  onClearLogs,
  onExpandLogs,
  onOpenHistory,
  readOnly = false,
  deleteLabel,
  autoStart = false,
  shortcutIndex,
  shortcutSelected = false,
  shortcutReady = true,
  shortcutDimmed = false,
  highlighted = false,
  accentColor,
}: {
  action: ActionDefinition
  run?: ActionRun
  clearLogsPending: boolean
  onSelect: (action: ActionDefinition, run?: ActionRun) => void
  onEdit: (action: ActionDefinition) => void
  onView: (action: ActionDefinition) => void
  onDelete: (action: ActionDefinition) => void
  onRun: (actionId: string) => void
  onRestart: (action: ActionDefinition, run?: ActionRun) => void
  onStop: (runId: string) => void
  onClearLogs: (actionId: string, runId: string) => void
  onExpandLogs: (runId: string) => void
  onOpenHistory: (action: ActionDefinition) => void
  readOnly?: boolean
  deleteLabel?: string
  autoStart?: boolean
  shortcutIndex?: number
  shortcutSelected?: boolean
  shortcutReady?: boolean
  shortcutDimmed?: boolean
  highlighted?: boolean
  /** 边框强调色（TermGrid cell 的 borderColor，#rrggbb）；无则用默认边框。 */
  accentColor?: string | null
}) {
  const { t } = useI18n()
  const status = run?.status ?? 'not_run'
  const isRunning = status === 'running'
  const isLive = isRunning || status === 'stopping'
  const hasLogs = !!run && (run.logs?.length ?? 0) > 0
  const runningSecs = useRunningDuration(run?.uptime_secs, isRunning)
  const runningForLabel =
    isRunning && runningSecs !== null
      ? t('action.runningFor', {
          duration: formatDuration(runningSecs * 1000, {
            days: t('action.duration.days'),
            hours: t('action.duration.hours'),
            minutes: t('action.duration.minutes'),
            seconds: t('action.duration.seconds'),
          }),
        })
      : null

  const shortcutOperations: ShortcutOperation[] = [
    { digit: '1', icon: Play, label: t('action.run'), disabled: isLive },
    { digit: '2', icon: RefreshCw, label: t('action.restart') },
    { digit: '3', icon: Square, label: t('action.stop'), disabled: !isLive || !run },
    { digit: '4', icon: Eraser, label: t('action.clearLogs'), disabled: !hasLogs || clearLogsPending },
  ]

  return (
    <div
      data-shortcut-selected={shortcutSelected || undefined}
      data-card-id={action.id}
      className={cn(
        'relative flex min-w-0 flex-wrap items-center gap-x-3 gap-y-2 rounded-lg border bg-card px-3 py-2.5 text-card-foreground shadow-sm transition-all duration-150',
        shortcutSelected && 'ring-2 ring-primary shadow-md',
        shortcutDimmed && 'opacity-50',
        highlighted && 'ring-2 ring-amber-400 shadow-md',
      )}
      style={accentColor ? { borderColor: accentColor } : undefined}
      onClick={() => onSelect(action, run)}
    >
      <div className="flex min-w-0 flex-1 items-center gap-2">
        {shortcutIndex !== undefined && (
          <Kbd
            aria-label={t('action.shortcutHint.cellLabel', { index: shortcutIndex })}
            className="shrink-0 border-border bg-muted/50 px-2 font-mono text-xs font-normal text-muted-foreground shadow-none"
          >
            {shortcutIndex}
          </Kbd>
        )}
        {autoStart && (
          <Badge
            className="shrink-0"
            tone="warning"
            title={t('autoStart.badgeTooltip')}
            aria-label={t('autoStart.badgeTooltip')}
          >
            {t('autoStart.badge')}
          </Badge>
        )}
        <Badge className="shrink-0" tone="default" title={action.group}>
          {action.group}
        </Badge>
        <h2 className="min-w-0 flex-1 truncate text-sm font-semibold" title={action.name}>
          {action.name}
        </h2>
      </div>

      <div className="flex shrink-0 flex-wrap items-center gap-1">
        {runningForLabel && (
          <span className="shrink-0 text-xs font-medium text-primary tabular-nums" title={runningForLabel}>
            {runningForLabel}
          </span>
        )}
        <Badge tone={statusTone(status)}>{statusLabel(t, status)}</Badge>
        <PortsBar targetKind="action" targetId={action.id} />
        <Button
          variant="ghost"
          className="h-6 w-6 px-0"
          onClick={(event) => {
            event.stopPropagation()
            onView(action)
          }}
          aria-label={t('action.view')}
          title={t('action.view')}
        >
          <Eye className="h-4 w-4" />
        </Button>
        <Button
          variant="ghost"
          className="h-6 w-6 px-0"
          onClick={(event) => {
            event.stopPropagation()
            onRun(action.id)
          }}
          disabled={isLive}
          aria-label={t('action.run')}
          title={t('action.run')}
        >
          <Play className="h-4 w-4" />
        </Button>
        <Button
          variant="ghost"
          className="h-6 w-6 px-0"
          onClick={(event) => {
            event.stopPropagation()
            onRestart(action, run)
          }}
          aria-label={t('action.restart')}
          title={t('action.restart')}
        >
          <RefreshCw className="h-4 w-4" />
        </Button>
        <Button
          variant="ghost"
          className="h-6 w-6 px-0"
          onClick={(event) => {
            event.stopPropagation()
            if (run) onStop(run.id)
          }}
          disabled={!isLive || !run}
          aria-label={t('action.stop')}
          title={t('action.stop')}
        >
          <Square className="h-4 w-4" />
        </Button>
        <Button
          variant="ghost"
          className="h-6 w-6 px-0"
          onClick={(event) => {
            event.stopPropagation()
            onOpenHistory(action)
          }}
          aria-label={t('action.history')}
          title={t('action.history')}
        >
          <History className="h-4 w-4" />
        </Button>
        <Button
          variant="ghost"
          className="h-6 w-6 px-0"
          onClick={(event) => {
            event.stopPropagation()
            if (run) onClearLogs(action.id, run.id)
          }}
          disabled={!hasLogs || clearLogsPending}
          aria-label={t('action.clearLogs')}
          title={t('action.clearLogs')}
        >
          <Eraser className="h-4 w-4" />
        </Button>
        <Button
          variant="ghost"
          className="h-6 w-6 px-0"
          onClick={(event) => {
            event.stopPropagation()
            if (run) onExpandLogs(run.id)
          }}
          disabled={!run}
          aria-label={t('action.expandLogs')}
          title={t('action.expandLogs')}
        >
          <Maximize2 className="h-4 w-4" />
        </Button>
        {!readOnly && (
          <>
            <Button
              variant="ghost"
              className="h-6 w-6 px-0"
              onClick={(event) => {
                event.stopPropagation()
                onEdit(action)
              }}
              aria-label={t('action.edit')}
              title={t('action.edit')}
            >
              <Pencil className="h-4 w-4" />
            </Button>
            <Button
              variant="ghost"
              className="h-6 w-6 px-0 text-destructive hover:text-destructive hover:bg-destructive/10"
              onClick={(event) => {
                event.stopPropagation()
                onDelete(action)
              }}
              aria-label={deleteLabel ?? t('action.delete')}
              title={deleteLabel ?? t('action.delete')}
            >
              <Trash2 className="h-4 w-4" />
            </Button>
          </>
        )}
      </div>

      <GitStatusLine cellId={action.id} className="basis-full" />

      {shortcutSelected && (
        <ShortcutOverlay
          ready={shortcutReady}
          title={t('action.shortcutHint.title')}
          escapeHint={t('action.shortcutHint.escape')}
          loadingHint={t('action.shortcutHint.loading')}
          operations={shortcutOperations}
        />
      )}
    </div>
  )
}
