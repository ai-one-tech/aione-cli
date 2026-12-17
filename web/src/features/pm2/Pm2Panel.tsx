import { useEffect, useRef, type MutableRefObject, type ReactNode } from 'react'
import AlertTriangle from 'lucide-react/dist/esm/icons/alert-triangle'
import Eraser from 'lucide-react/dist/esm/icons/eraser'
import FilterX from 'lucide-react/dist/esm/icons/filter-x'
import LayoutGrid from 'lucide-react/dist/esm/icons/layout-grid'
import List from 'lucide-react/dist/esm/icons/list'
import Plus from 'lucide-react/dist/esm/icons/plus'
import Save from 'lucide-react/dist/esm/icons/save'
import Sparkles from 'lucide-react/dist/esm/icons/sparkles'
import { Button } from '../../components/ui/button'
import { Card } from '../../components/ui/card'
import { Checkbox } from '../../components/ui/checkbox'
import { Kbd } from '../../components/ui/kbd'
import { ViewModeSwitcher, type ViewModeOption } from '../../components/ui/view-mode-switcher'
import { useCellShortcuts } from '../../lib/useCellShortcuts'
import { useViewMode, type ViewMode } from '../../lib/useViewMode'
import type { Pm2LogEvent, Pm2Process } from '../../types'
import { Pm2ListRow } from './Pm2ListRow'
import { Pm2ProcessCard } from './Pm2ProcessCard'
import { statusLabel, useI18n } from '../../i18n'

export function Pm2Panel({
  visibleProcesses,
  pm2Statuses,
  pm2Namespaces,
  selectedStatuses,
  selectedNamespaces,
  pm2LoadFailed,
  logsByProcess,
  logLineLimit,
  pm2LogRefs,
  stickyPm2LogRefs,
  flushAllPending,
  savePending,
  pm2ActionPending,
  flushProcessLogsPending,
  onFlushAll,
  onSave,
  onOpenCreate,
  onToggleStatus,
  onClearStatuses,
  onToggleNamespace,
  onClearNamespaces,
  onAction,
  onDelete,
  onScrollLogToBottom,
  onClearProcessLogs,
  onExpandLogs,
  searchInput,
  highlightedProcessName = null,
}: {
  visibleProcesses: Pm2Process[]
  pm2Statuses: string[]
  pm2Namespaces: string[]
  selectedStatuses: string[]
  selectedNamespaces: string[]
  pm2LoadFailed: boolean
  logsByProcess: Record<number, Pm2LogEvent[]>
  logLineLimit: number
  pm2LogRefs: MutableRefObject<Record<number, HTMLDivElement | null>>
  stickyPm2LogRefs: MutableRefObject<Record<number, boolean>>
  flushAllPending: boolean
  savePending: boolean
  pm2ActionPending: boolean
  flushProcessLogsPending: boolean
  onFlushAll: () => void
  onSave: () => void
  onOpenCreate: () => void
  onToggleStatus: (status: string) => void
  onClearStatuses: () => void
  onToggleNamespace: (namespace: string) => void
  onClearNamespaces: () => void
  onAction: (id: number, action: 'start' | 'stop' | 'restart' | 'reload') => void
  onDelete: (process: Pm2Process) => void
  onScrollLogToBottom: (processId: number) => void
  onClearProcessLogs: (processId: number) => void
  onExpandLogs: (process: Pm2Process) => void
  searchInput?: ReactNode
  /** 从别处跳转过来时要高亮 + 滚动到可视区域的进程名；命中后由调用方在展示一段时间后清空。 */
  highlightedProcessName?: string | null
}) {
  const { t } = useI18n()
  const { viewMode, setViewMode } = useViewMode()
  const viewModeOptions: ViewModeOption<ViewMode>[] = [
    { value: 'grid', label: t('common.viewMode.grid'), icon: LayoutGrid },
    { value: 'list', label: t('common.viewMode.list'), icon: List },
  ]
  const clearNamespacesActive = selectedNamespaces.length > 0
  const clearStatusesActive = selectedStatuses.length > 0
  const pm2Unavailable = pm2LoadFailed

  // 快捷键：双击 1-9 选中进程，再按 1=start / 2=restart / 3=stop / 4=clearLogs
  // reload 不进入快捷键映射（不常用，仍可鼠标点击）
  // 快捷键只覆盖前 9 个可见进程；超出仍可点击操作，但不参与编号。
  const shortcutCellCount = Math.min(visibleProcesses.length, 9)
  // 用 ref 取最新 visibleProcesses 避免 useCellShortcuts 频繁重注册监听
  const visibleProcessesRef = useRef(visibleProcesses)
  visibleProcessesRef.current = visibleProcesses
  const { selectedIndex, isReady: shortcutReady } = useCellShortcuts({
    enabled: true,
    cellCount: shortcutCellCount,
    onRun: (index) => {
      const process = visibleProcessesRef.current[index]
      if (process) onAction(process.id, 'start')
    },
    onRestart: (index) => {
      const process = visibleProcessesRef.current[index]
      if (process) onAction(process.id, 'restart')
    },
    onStop: (index) => {
      const process = visibleProcessesRef.current[index]
      if (process) onAction(process.id, 'stop')
    },
    onClearLogs: (index) => {
      const process = visibleProcessesRef.current[index]
      if (process) onClearProcessLogs(process.id)
    },
    // 与 Pm2ProcessCard 上对应按钮的 `disabled` 同步：键盘按下 1/2/3/4 时若 op 不可用
    // 直接吞掉按键，不 reset、不调用 onXxx，与卡片按钮 / 弹窗灰显三方保持一致。
    isOperationAvailable: (op, index) => {
      const process = visibleProcessesRef.current[index]
      if (!process) return false
      const isOnline = process.status === 'online'
      const hasLogs = (logsByProcess[process.id]?.length ?? 0) > 0
      switch (op) {
        case 'run':
          return !isOnline && !pm2ActionPending
        case 'restart':
          return !pm2ActionPending
        case 'stop':
          return isOnline && !pm2ActionPending
        case 'clearLogs':
          return hasLogs && !flushProcessLogsPending
      }
      return false
    },
  })
  const shortcutActive = selectedIndex !== null

  // 从其它面板跳转过来时，一旦目标进程出现在当前渲染结果里就滚动到可视
  // 区域；依赖 visibleProcesses 是因为数据可能还没加载完，加载完成后
  // visibleProcesses 引用变化会重新触发这个 effect，再试一次查找目标卡片。
  useEffect(() => {
    if (!highlightedProcessName) return
    const target = document.querySelector(
      `[data-card-id="${highlightedProcessName}"]`,
    )
    target?.scrollIntoView({ behavior: 'smooth', block: 'center' })
  }, [highlightedProcessName, visibleProcesses])

  return (
    <section className="space-y-4 pb-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="text-lg font-semibold">PM2</h2>
          <p className="text-xs text-muted-foreground">{t('pm2.description')}</p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button variant="outline" className="h-8 px-2.5 text-xs" onClick={onFlushAll} disabled={pm2Unavailable || flushAllPending}>
            <Eraser className="h-3.5 w-3.5" />
            {t('pm2.flushLogs')}
          </Button>
          <Button variant="secondary" className="h-8 px-2.5 text-xs" onClick={onSave} disabled={pm2Unavailable || savePending}>
            <Save className="h-3.5 w-3.5" />
            {t('common.save')}
          </Button>
          <Button className="h-8 px-2.5 text-xs" onClick={onOpenCreate} disabled={pm2Unavailable}>
            <Plus className="h-3.5 w-3.5" />
            {t('pm2.addTask')}
          </Button>
        </div>
      </div>

      {searchInput}

      <section className="grid gap-4 lg:grid-cols-2">
        <div className="space-y-2">
          <div className="flex h-6 items-center justify-between gap-3">
            <h3 className="text-xs font-medium">{t('pm2.namespaces')}</h3>
            <Button
              variant="ghost"
              className={
                clearNamespacesActive ? 'h-6 w-6 px-0 text-muted-foreground hover:text-foreground' : 'invisible h-6 w-6 px-0'
              }
              onClick={onClearNamespaces}
              disabled={!clearNamespacesActive}
              aria-label={t('pm2.clearNamespaceFilter')}
              title={t('pm2.clearNamespaceFilter')}
            >
              <FilterX className="h-3.5 w-3.5" />
            </Button>
          </div>
          <div className="flex flex-wrap gap-2">
            {(pm2Namespaces.length ? pm2Namespaces : ['default']).map((namespace) => (
              <label
                key={namespace}
                className="inline-flex h-8 cursor-pointer items-center gap-2 rounded-md border bg-card px-2.5 text-xs transition-colors hover:bg-accent hover:text-accent-foreground"
              >
                <Checkbox checked={selectedNamespaces.includes(namespace)} onChange={() => onToggleNamespace(namespace)} />
                <span>{namespace}</span>
              </label>
            ))}
          </div>
        </div>
        <div className="space-y-2">
          <div className="flex h-6 items-center justify-between gap-3">
            <h3 className="text-xs font-medium">{t('pm2.processStatus')}</h3>
            <Button
              variant="ghost"
              className={
                clearStatusesActive ? 'h-6 w-6 px-0 text-muted-foreground hover:text-foreground' : 'invisible h-6 w-6 px-0'
              }
              onClick={onClearStatuses}
              disabled={!clearStatusesActive}
              aria-label={t('pm2.clearStatusFilter')}
              title={t('pm2.clearStatusFilter')}
            >
              <FilterX className="h-3.5 w-3.5" />
            </Button>
          </div>
          <div className="flex flex-wrap gap-2">
            {(pm2Statuses.length ? pm2Statuses : ['online', 'stopped', 'errored']).map((status) => (
              <label
                key={status}
                className="inline-flex h-8 cursor-pointer items-center gap-2 rounded-md border bg-card px-2.5 text-xs transition-colors hover:bg-accent hover:text-accent-foreground"
              >
                <Checkbox checked={selectedStatuses.includes(status)} onChange={() => onToggleStatus(status)} />
                <span>{statusLabel(t, status)}</span>
              </label>
            ))}
          </div>
        </div>
      </section>

      {/* 快捷键提示 + 视图切换 —— 始终显示，不随列表是否为空而隐藏 */}
      <div
        role="note"
        className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-dashed border-primary/40 bg-primary/5 px-2.5 py-1.5 text-[11px] text-muted-foreground"
      >
        <div className="flex flex-wrap items-center gap-x-1 gap-y-0.5">
          <Sparkles className="h-3 w-3 text-primary" aria-hidden />
          <span className="font-medium text-foreground">{t('pm2.shortcutHint.tip')}</span>
          <span>{t('pm2.shortcutHint.doubleTap')}</span>
          <Kbd className="h-4 min-w-[1rem] px-1 text-[9px]">1</Kbd><span>{t('pm2.start')}</span>
          <span aria-hidden className="text-border">·</span>
          <Kbd className="h-4 min-w-[1rem] px-1 text-[9px]">2</Kbd><span>{t('pm2.restart')}</span>
          <span aria-hidden className="text-border">·</span>
          <Kbd className="h-4 min-w-[1rem] px-1 text-[9px]">3</Kbd><span>{t('pm2.stop')}</span>
          <span aria-hidden className="text-border">·</span>
          <Kbd className="h-4 min-w-[1rem] px-1 text-[9px]">4</Kbd><span>{t('pm2.clearLogs')}</span>
          <span aria-hidden className="text-border">·</span>
          <Kbd className="h-4 min-w-[1rem] px-1 text-[9px]">Esc</Kbd><span>{t('pm2.shortcutHint.cancel')}</span>
        </div>
        <ViewModeSwitcher value={viewMode} options={viewModeOptions} onChange={setViewMode} label={t('common.viewMode.switch')} />
      </div>

      <section className={viewMode === 'grid' ? 'grid content-start gap-4 lg:grid-cols-2' : 'flex flex-col gap-2'}>
        {visibleProcesses.map((process, index) => {
          const logs = logsByProcess[process.id] ?? []
          const shortcutProps = {
            shortcutIndex: index < 9 ? index + 1 : undefined,
            shortcutSelected: selectedIndex === index,
            shortcutReady: selectedIndex === index ? shortcutReady : true,
            shortcutDimmed: shortcutActive && selectedIndex !== index,
            highlighted: highlightedProcessName === process.name,
          }
          return viewMode === 'grid' ? (
            <Pm2ProcessCard
              key={process.id}
              process={process}
              logs={logs.slice(-logLineLimit)}
              logLineLimit={logLineLimit}
              pm2LogRefs={pm2LogRefs}
              stickyPm2LogRefs={stickyPm2LogRefs}
              pm2ActionPending={pm2ActionPending}
              flushLogsPending={flushProcessLogsPending}
              onAction={onAction}
              onDelete={onDelete}
              onScrollLogToBottom={onScrollLogToBottom}
              onClearLogs={onClearProcessLogs}
              onExpandLogs={onExpandLogs}
              {...shortcutProps}
            />
          ) : (
            <Pm2ListRow
              key={process.id}
              process={process}
              hasLogs={logs.length > 0}
              pm2ActionPending={pm2ActionPending}
              flushLogsPending={flushProcessLogsPending}
              onAction={onAction}
              onDelete={onDelete}
              onClearLogs={onClearProcessLogs}
              onExpandLogs={onExpandLogs}
              {...shortcutProps}
            />
          )
        })}
        {!visibleProcesses.length && (
          <Card className="lg:col-span-2">
            {pm2Unavailable ? (
              <div className="space-y-3">
                <div className="flex items-start gap-3">
                  <AlertTriangle className="mt-0.5 h-5 w-5 flex-shrink-0 text-amber-500" />
                  <div className="space-y-1">
                    <p className="text-sm font-medium">{t('pm2.notInstalled')}</p>
                    <p className="text-sm text-muted-foreground">{t('pm2.installHint')}</p>
                  </div>
                </div>
                <div className="grid gap-2 rounded-md border bg-muted/50 p-3 text-sm">
                  <code className="font-mono">npm install -g pm2</code>
                  <code className="font-mono">pm2 -v</code>
                </div>
              </div>
            ) : (
              <p className="text-sm text-muted-foreground">{t('pm2.noMatches')}</p>
            )}
          </Card>
        )}
      </section>
    </section>
  )
}
