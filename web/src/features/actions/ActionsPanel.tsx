import type { MutableRefObject, ReactNode } from 'react'
import FilterX from 'lucide-react/dist/esm/icons/filter-x'
import Plus from 'lucide-react/dist/esm/icons/plus'
import { Button } from '../../components/ui/button'
import { Card } from '../../components/ui/card'
import { Checkbox } from '../../components/ui/checkbox'
import { groupName, statusFilters } from '../../lib/actions'
import type { ActionDefinition, ActionRun, ActionStatusFilter } from '../../types'
import { ActionCard } from './ActionCard'
import { statusLabel, useI18n } from '../../i18n'

export function ActionsPanel({
  actions,
  visibleActions,
  groups,
  selectedGroups,
  selectedStatuses,
  actionsLoadFailed,
  logRefs,
  stickyLogRefs,
  clearLogsPending,
  logLineLimit,
  latestRun,
  onOpenCreate,
  onToggleGroup,
  onClearGroups,
  onToggleStatus,
  onClearStatuses,
  onSelectAction,
  onCopyField,
  onEditAction,
  onViewAction,
  onDeleteAction,
  onRunAction,
  onRestartAction,
  onStopRun,
  onScrollLogToBottom,
  onClearLogs,
  onExpandLogs,
  onOpenHistory,
  readOnly = false,
  autoStartSet,
  title,
  description,
  headerAction,
  headerSlot,
  searchInput,
  searchPosition,
  beforeGroups,
  hidePanelHeader = false,
}: {
  actions: ActionDefinition[]
  visibleActions: ActionDefinition[]
  groups: string[]
  selectedGroups: string[]
  selectedStatuses: ActionStatusFilter[]
  actionsLoadFailed: boolean
  logRefs: MutableRefObject<Record<string, HTMLDivElement | null>>
  stickyLogRefs: MutableRefObject<Record<string, boolean>>
  clearLogsPending: boolean
  logLineLimit: number
  latestRun: (actionId: string) => ActionRun | undefined
  onOpenCreate: () => void
  onToggleGroup: (group: string) => void
  onClearGroups: () => void
  onToggleStatus: (status: ActionStatusFilter) => void
  onClearStatuses: () => void
  onSelectAction: (action: ActionDefinition, run?: ActionRun) => void
  onCopyField: (action: ActionDefinition, field: 'cwd' | 'env' | 'env_file') => void
  onEditAction: (action: ActionDefinition) => void
  onViewAction: (action: ActionDefinition) => void
  onDeleteAction: (action: ActionDefinition) => void
  onRunAction: (actionId: string) => void
  onRestartAction: (action: ActionDefinition, run?: ActionRun) => void
  onStopRun: (runId: string) => void
  onScrollLogToBottom: (actionId: string) => void
  onClearLogs: (actionId: string, runId: string) => void
  onExpandLogs: (runId: string) => void
  onOpenHistory: (action: ActionDefinition) => void
  readOnly?: boolean
  /** Set of `${target_kind}:${target_id}` for items currently configured to auto-start. */
  autoStartSet?: Set<string>
  title?: string
  description?: string
  headerAction?: ReactNode
  headerSlot?: ReactNode
  searchInput?: ReactNode
  searchPosition?: 'before' | 'after' | 'before-tabs'
  beforeGroups?: ReactNode
  hidePanelHeader?: boolean
}) {
  const { t } = useI18n()
  const clearGroupsActive = selectedGroups.length > 0
  const clearStatusesActive = selectedStatuses.length > 0

  return (
    <section className="space-y-4 pb-5">
      {!hidePanelHeader && (
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <h2 className="text-lg font-semibold">{title ?? t('app.actions')}</h2>
            <p className="text-xs text-muted-foreground">{description ?? t('action.description')}</p>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {headerAction}
            {!readOnly && (
              <Button onClick={onOpenCreate}>
                <Plus className="h-4 w-4" />
                {t('action.add')}
              </Button>
            )}
          </div>
        </div>
      )}

      {searchPosition === 'before-tabs' && searchInput}

      {headerSlot}

      {searchPosition !== 'after' && searchPosition !== 'before-tabs' && searchInput}

      {beforeGroups}

      <section className="grid gap-4 lg:grid-cols-2">
        <div className="space-y-2">
          <div className="flex h-7 items-center justify-between gap-3">
            <h3 className="text-sm font-medium">{t('action.groups')}</h3>
            <Button
              variant="ghost"
              className={clearGroupsActive ? 'h-7 w-7 px-0 text-muted-foreground hover:text-foreground' : 'invisible h-7 w-7 px-0'}
              onClick={onClearGroups}
              disabled={!clearGroupsActive}
              aria-label={t('action.clearGroupFilter')}
              title={t('action.clearGroupFilter')}
            >
              <FilterX className="h-4 w-4" />
            </Button>
          </div>
          <div className="flex flex-wrap gap-2">
            {groups.map((group) => (
              <label
                key={group}
                className="inline-flex h-9 cursor-pointer items-center gap-2 rounded-md border bg-card px-3 text-sm transition-colors hover:bg-accent hover:text-accent-foreground"
              >
                <Checkbox checked={selectedGroups.includes(group)} onChange={() => onToggleGroup(group)} />
                <span>{group}</span>
              </label>
            ))}
          </div>
        </div>
        <div className="space-y-2">
          <div className="flex h-7 items-center justify-between gap-3">
            <h3 className="text-sm font-medium">{t('action.runningStatus')}</h3>
            <Button
              variant="ghost"
              className={
                clearStatusesActive ? 'h-7 w-7 px-0 text-muted-foreground hover:text-foreground' : 'invisible h-7 w-7 px-0'
              }
              onClick={onClearStatuses}
              disabled={!clearStatusesActive}
              aria-label={t('action.clearStatusFilter')}
              title={t('action.clearStatusFilter')}
            >
              <FilterX className="h-4 w-4" />
            </Button>
          </div>
          <div className="flex flex-wrap gap-2">
            {statusFilters.map((status) => (
              <label
                key={status}
                className="inline-flex h-9 cursor-pointer items-center gap-2 rounded-md border bg-card px-3 text-sm transition-colors hover:bg-accent hover:text-accent-foreground"
              >
                <Checkbox checked={selectedStatuses.includes(status)} onChange={() => onToggleStatus(status)} />
                <span>{statusLabel(t, status)}</span>
              </label>
            ))}
          </div>
        </div>
      </section>

      {searchPosition === 'after' && searchInput}

      <section className="grid content-start gap-4 lg:grid-cols-2">
        {visibleActions.map((action) => (
          <ActionCard
            key={action.id}
            action={action}
            run={latestRun(action.id)}
            logRefs={logRefs}
            stickyLogRefs={stickyLogRefs}
            clearLogsPending={clearLogsPending}
            logLineLimit={logLineLimit}
            onSelect={onSelectAction}
            onCopyField={onCopyField}
            onEdit={onEditAction}
            onView={onViewAction}
            onDelete={onDeleteAction}
            onRun={onRunAction}
            onRestart={onRestartAction}
            onStop={onStopRun}
            onScrollLogToBottom={onScrollLogToBottom}
            onClearLogs={onClearLogs}
            onExpandLogs={onExpandLogs}
            onOpenHistory={onOpenHistory}
            readOnly={readOnly}
            autoStart={
              autoStartSet
                ? autoStartSet.has(
                    action.id.startsWith('term-grid:')
                      ? `term_grid:${action.id}`
                      : `action:${action.id}`,
                  )
                : false
            }
          />
        ))}
        {!visibleActions.length && (
          <Card className="lg:col-span-2">
            <p className="text-sm text-muted-foreground">{t('action.noMatches')}</p>
          </Card>
        )}
      </section>

      {actionsLoadFailed && (
        <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{t('action.loadFailed')}</div>
      )}
    </section>
  )
}
