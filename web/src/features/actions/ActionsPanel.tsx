import { useEffect, useRef, type MutableRefObject, type ReactNode } from 'react'
import FilterX from 'lucide-react/dist/esm/icons/filter-x'
import LayoutGrid from 'lucide-react/dist/esm/icons/layout-grid'
import List from 'lucide-react/dist/esm/icons/list'
import Plus from 'lucide-react/dist/esm/icons/plus'
import Sparkles from 'lucide-react/dist/esm/icons/sparkles'
import { Button } from '../../components/ui/button'
import { Card } from '../../components/ui/card'
import { Checkbox } from '../../components/ui/checkbox'
import { Kbd } from '../../components/ui/kbd'
import { ViewModeSwitcher, type ViewModeOption } from '../../components/ui/view-mode-switcher'
import { groupName, statusFilters } from '../../lib/actions'
import { useCellShortcuts } from '../../lib/useCellShortcuts'
import { useViewMode, type ViewMode } from '../../lib/useViewMode'
import { cn } from '../../lib/utils'
import type { ActionDefinition, ActionRun, ActionStatusFilter } from '../../types'
import { ActionCard } from './ActionCard'
import { ActionListRow } from './ActionListRow'
import { statusLabel, useI18n } from '../../i18n'

export function ActionsPanel({
  actions,
  visibleActions,
  statusCountActions,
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
  deleteLabel,
  autoStartSet,
  title,
  description,
  headerAction,
  headerSlot,
  searchInput,
  searchPosition,
  beforeGroups,
  trailingCards,
  accentColorOf,
  hidePanelHeader = false,
  highlightedActionId = null,
}: {
  actions: ActionDefinition[]
  visibleActions: ActionDefinition[]
  /** 用于计算"运行状态"徽标数字的基准列表：按分组 + 名称搜索过滤，但不按状态过滤。省略时退化为 `actions`（不随筛选变化）。 */
  statusCountActions?: ActionDefinition[]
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
  /** 覆盖卡片上“删除”按钮的提示文案（TermGrid 里语义是“清空”）。 */
  deleteLabel?: string
  /** Set of `${target_kind}:${target_id}` for items currently configured to auto-start. */
  autoStartSet?: Set<string>
  title?: string
  description?: string
  headerAction?: ReactNode
  headerSlot?: ReactNode
  searchInput?: ReactNode
  searchPosition?: 'before' | 'after' | 'before-tabs'
  beforeGroups?: ReactNode
  /** 追加在卡片列表末尾的节点（TermGrid 的空槽位占位卡）；非空时不显示“无匹配”提示。 */
  trailingCards?: ReactNode
  /** 返回某个 action 的边框强调色；省略则不着色。 */
  accentColorOf?: (action: ActionDefinition) => string | null | undefined
  hidePanelHeader?: boolean
  /** 从别处跳转过来时要高亮 + 滚动到可视区域的 action id；命中后由调用方在展示一段时间后清空。 */
  highlightedActionId?: string | null
}) {
  const { t } = useI18n()
  const { viewMode, setViewMode } = useViewMode()
  const viewModeOptions: ViewModeOption<ViewMode>[] = [
    { value: 'grid', label: t('common.viewMode.grid'), icon: LayoutGrid },
    { value: 'list', label: t('common.viewMode.list'), icon: List },
  ]
  const clearGroupsActive = selectedGroups.length > 0
  const clearStatusesActive = selectedStatuses.length > 0
  // 各运行状态下的卡片数量：随分组勾选 / 名称搜索实时变化，但故意不受状态
  // 勾选本身影响——否则选中某个状态后，其它未选中状态的数字会被自身过滤
  // 掉而失真，用户也就看不出切换到其它状态会命中多少条了。
  const statusCounts = (statusCountActions ?? actions).reduce<Partial<Record<ActionStatusFilter, number>>>((acc, action) => {
    const status = (latestRun(action.id)?.status ?? 'not_run') as ActionStatusFilter
    acc[status] = (acc[status] ?? 0) + 1
    return acc
  }, {})
  // 快捷键始终启用 —— readOnly 只影响按钮展示（新建/编辑/删除），不影响快捷键入口。
  // 之前因为担心 TermGrid 等只读场景误触 mutation 把 enabled 设成 !readOnly，结果整个 TermGrid
  // 面板都收不到快捷键；改成始终启用后，readOnly 面板的快捷键会和按钮语义对齐：
  // 按数字键执行的是回调（如 onRunAction / onRestartAction 等），这些回调在 readOnly 面板
  // 里仍然指向 mutation 接口，由 App.tsx 决定是否真的执行（readOnly 面板通常不会挂 mutation）。
  const shortcutsEnabled = true
  // 快捷键只覆盖前 9 个可见 cell；超出仍然可点击操作，但不参与编号。
  const shortcutCellCount = Math.min(visibleActions.length, 9)
  // 用 ref 取最新 visibleActions / latestRun，避免 useCellShortcuts 频繁重注册监听
  const visibleActionsRef = useRef(visibleActions)
  visibleActionsRef.current = visibleActions
  const latestRunRef = useRef(latestRun)
  latestRunRef.current = latestRun
  const { selectedIndex, isReady: shortcutReady } = useCellShortcuts({
    enabled: shortcutsEnabled,
    cellCount: shortcutCellCount,
    onRun: (index) => {
      const action = visibleActionsRef.current[index]
      if (action) onRunAction(action.id)
    },
    onRestart: (index) => {
      const action = visibleActionsRef.current[index]
      if (!action) return
      const run = latestRunRef.current(action.id)
      onRestartAction(action, run)
    },
    onStop: (index) => {
      const action = visibleActionsRef.current[index]
      if (!action) return
      const run = latestRunRef.current(action.id)
      if (run) onStopRun(run.id)
    },
    onClearLogs: (index) => {
      const action = visibleActionsRef.current[index]
      if (!action) return
      const run = latestRunRef.current(action.id)
      if (run) onClearLogs(action.id, run.id)
    },
    // 与 ActionCard 上对应按钮的 `disabled` 同步：键盘按下 1/2/3/4 时若 op 不可用
    // 直接吞掉按键，不 reset、不调用 onXxx，与卡片按钮 / 弹窗灰显三方保持一致。
    // 状态判断使用 ref 持有最新值，避免 useCellShortcuts 频繁重注册监听。
    isOperationAvailable: (op, index) => {
      const action = visibleActionsRef.current[index]
      if (!action) return false
      const run = latestRunRef.current(action.id)
      const status = run?.status
      const isLive = status === 'running' || status === 'stopping'
      const hasLogs = !!run && (run.logs?.length ?? 0) > 0
      switch (op) {
        case 'run':
          return !isLive
        case 'restart':
          return true
        case 'stop':
          return isLive && !!run
        case 'clearLogs':
          return hasLogs && !clearLogsPending
      }
      return false
    },
  })
  const shortcutActive = selectedIndex !== null

  // 从其它面板跳转过来时，一旦目标卡片出现在当前渲染结果里就滚动到可视
  // 区域。依赖 visibleActions 而不只是 highlightedActionId 本身，是因为
  // 面板刚切换过来时数据可能还没加载完——数据到位后 visibleActions 引用
  // 变化会重新触发这个 effect，再试一次查找目标卡片。
  useEffect(() => {
    if (!highlightedActionId) return
    const target = document.querySelector(
      `[data-card-id="${highlightedActionId}"]`,
    )
    target?.scrollIntoView({ behavior: 'smooth', block: 'center' })
  }, [highlightedActionId, visibleActions])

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
              <Button className="h-8 px-2.5 text-xs" onClick={onOpenCreate}>
                <Plus className="h-3.5 w-3.5" />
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
          <div className="flex h-6 items-center justify-between gap-3">
            <h3 className="text-xs font-medium">{t('action.groups')}</h3>
            <Button
              variant="ghost"
              className={clearGroupsActive ? 'h-6 w-6 px-0 text-muted-foreground hover:text-foreground' : 'invisible h-6 w-6 px-0'}
              onClick={onClearGroups}
              disabled={!clearGroupsActive}
              aria-label={t('action.clearGroupFilter')}
              title={t('action.clearGroupFilter')}
            >
              <FilterX className="h-3.5 w-3.5" />
            </Button>
          </div>
          <div className="flex flex-wrap gap-2">
            {groups.map((group) => (
              <label
                key={group}
                className="inline-flex h-8 cursor-pointer items-center gap-2 rounded-md border bg-card px-2.5 text-xs transition-colors hover:bg-accent hover:text-accent-foreground"
              >
                <Checkbox checked={selectedGroups.includes(group)} onChange={() => onToggleGroup(group)} />
                <span>{group}</span>
              </label>
            ))}
          </div>
        </div>
        <div className="space-y-2">
          <div className="flex h-6 items-center justify-between gap-3">
            <h3 className="text-xs font-medium">{t('action.runningStatus')}</h3>
            <Button
              variant="ghost"
              className={
                clearStatusesActive ? 'h-6 w-6 px-0 text-muted-foreground hover:text-foreground' : 'invisible h-6 w-6 px-0'
              }
              onClick={onClearStatuses}
              disabled={!clearStatusesActive}
              aria-label={t('action.clearStatusFilter')}
              title={t('action.clearStatusFilter')}
            >
              <FilterX className="h-3.5 w-3.5" />
            </Button>
          </div>
          <div className="flex flex-wrap gap-2">
            {statusFilters.map((status) => {
              const count = statusCounts[status] ?? 0
              return (
                <label
                  key={status}
                  className={cn(
                    'inline-flex h-8 cursor-pointer items-center gap-2 rounded-md border bg-card px-2.5 text-xs transition-colors hover:bg-accent hover:text-accent-foreground',
                    count === 0 && 'border-dashed bg-muted/40 text-muted-foreground opacity-70 hover:bg-muted/60',
                  )}
                >
                  <Checkbox checked={selectedStatuses.includes(status)} onChange={() => onToggleStatus(status)} />
                  <span>{statusLabel(t, status)}</span>
                  {count > 0 && (
                    <span className="rounded-full bg-muted px-1.5 text-[10px] font-medium text-muted-foreground">
                      {count}
                    </span>
                  )}
                </label>
              )
            })}
          </div>
        </div>
      </section>

      {searchPosition === 'after' && searchInput}

      {/* 快捷键提示 + 视图切换 —— 始终显示，不随列表是否为空而隐藏 */}
      <div
        role="note"
        className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-dashed border-primary/40 bg-primary/5 px-2.5 py-1.5 text-[11px] text-muted-foreground"
      >
        <div className="flex flex-wrap items-center gap-x-1 gap-y-0.5">
          <Sparkles className="h-3 w-3 text-primary" aria-hidden />
          <span className="font-medium text-foreground">{t('action.shortcutHint.tip')}</span>
          <span>{t('action.shortcutHint.doubleTap')}</span>
          <Kbd className="h-4 min-w-[1rem] px-1 text-[9px]">1</Kbd><span>{t('action.run')}</span>
          <span aria-hidden className="text-border">·</span>
          <Kbd className="h-4 min-w-[1rem] px-1 text-[9px]">2</Kbd><span>{t('action.restart')}</span>
          <span aria-hidden className="text-border">·</span>
          <Kbd className="h-4 min-w-[1rem] px-1 text-[9px]">3</Kbd><span>{t('action.stop')}</span>
          <span aria-hidden className="text-border">·</span>
          <Kbd className="h-4 min-w-[1rem] px-1 text-[9px]">4</Kbd><span>{t('action.clearLogs')}</span>
          <span aria-hidden className="text-border">·</span>
          <Kbd className="h-4 min-w-[1rem] px-1 text-[9px]">Esc</Kbd><span>{t('action.shortcutHint.cancel')}</span>
        </div>
        <ViewModeSwitcher value={viewMode} options={viewModeOptions} onChange={setViewMode} label={t('common.viewMode.switch')} />
      </div>

      <section className={viewMode === 'grid' ? 'grid content-start gap-4 lg:grid-cols-2' : 'flex flex-col gap-2'}>
        {visibleActions.map((action, index) => {
          const commonProps = {
            action,
            run: latestRun(action.id),
            onSelect: onSelectAction,
            onEdit: onEditAction,
            onView: onViewAction,
            onDelete: onDeleteAction,
            onRun: onRunAction,
            onRestart: onRestartAction,
            onStop: onStopRun,
            onClearLogs,
            onExpandLogs,
            onOpenHistory,
            readOnly,
            deleteLabel,
            autoStart: autoStartSet
              ? autoStartSet.has(
                  action.id.startsWith('term-grid:')
                    ? `term_grid:${action.id}`
                    : `action:${action.id}`,
                )
              : false,
            // 快捷键编号仅前 9 个 cell 有效；位置 ≥ 9 的 cell 仍可用鼠标操作
            shortcutIndex: index < 9 ? index + 1 : undefined,
            shortcutSelected: selectedIndex === index,
            shortcutReady: selectedIndex === index ? shortcutReady : true,
            shortcutDimmed: shortcutActive && selectedIndex !== index,
            highlighted: highlightedActionId === action.id,
            accentColor: accentColorOf?.(action),
          }
          return viewMode === 'grid' ? (
            <ActionCard
              key={action.id}
              {...commonProps}
              logRefs={logRefs}
              stickyLogRefs={stickyLogRefs}
              clearLogsPending={clearLogsPending}
              logLineLimit={logLineLimit}
              onScrollLogToBottom={onScrollLogToBottom}
            />
          ) : (
            <ActionListRow key={action.id} {...commonProps} clearLogsPending={clearLogsPending} />
          )
        })}
        {trailingCards}
        {!visibleActions.length && !trailingCards && (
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
