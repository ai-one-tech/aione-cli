import { useEffect, useRef, useState, type ComponentType } from 'react'
import type { MutableRefObject } from 'react'
import ArrowDownToLine from 'lucide-react/dist/esm/icons/arrow-down-to-line'
import Eraser from 'lucide-react/dist/esm/icons/eraser'
import History from 'lucide-react/dist/esm/icons/history'
import Maximize2 from 'lucide-react/dist/esm/icons/maximize-2'
import Pencil from 'lucide-react/dist/esm/icons/pencil'
import Play from 'lucide-react/dist/esm/icons/play'
import RefreshCw from 'lucide-react/dist/esm/icons/refresh-cw'
import Square from 'lucide-react/dist/esm/icons/square'
import Terminal from 'lucide-react/dist/esm/icons/terminal'
import Trash2 from 'lucide-react/dist/esm/icons/trash-2'
import Eye from 'lucide-react/dist/esm/icons/eye'
import Copy from 'lucide-react/dist/esm/icons/copy'
import Loader2 from 'lucide-react/dist/esm/icons/loader-2'
import { Badge } from '../../components/ui/badge'
import { Button } from '../../components/ui/button'
import { Card } from '../../components/ui/card'
import { Kbd } from '../../components/ui/kbd'
import { statusTone } from '../../lib/actions'
import { formatDuration } from '../../lib/duration'
import { isScrolledToBottom, scrollElementToBottom, stripAnsi } from '../../lib/logs'
import { useLogPagination } from '../../lib/useLogPagination'
import type { LogEvent } from '../../lib/useLogPagination'
import { cn } from '../../lib/utils'
import type { ActionDefinition, ActionRun, ActionRunEvent } from '../../types'
import { statusLabel, useI18n } from '../../i18n'

/**
 * 选中态浮层里的单个操作格子：键帽（数字） + 图标 + 文字标签。
 * 用 lucide icon 类型以保留 SVG 的 size 推断能力。
 *
 * `disabled` 与对应卡片按钮的 `disabled` 同步：true 时灰显 + cursor-not-allowed，
 * 提示用户当前 cell 状态下该操作不可触发；键盘层面是否拦截由 useCellShortcuts 的
 * `isOperationAvailable` 统一控制（见 Panels 调用处）。
 */
function ShortcutOpCell({
  digit,
  icon: Icon,
  label,
  disabled,
}: {
  digit: string
  icon: ComponentType<{ className?: string }>
  label: string
  disabled?: boolean
}) {
  return (
    <div
      aria-disabled={disabled || undefined}
      className={cn(
        'flex flex-col items-center gap-1.5 transition-opacity',
        disabled && 'cursor-not-allowed opacity-40',
      )}
    >
      <Kbd
        className={cn(
          'h-8 min-w-[2rem] px-2 font-mono text-base font-semibold',
          disabled && 'text-muted-foreground/70',
        )}
      >
        {digit}
      </Kbd>
      <Icon className={cn('h-5 w-5 text-primary', disabled && 'text-muted-foreground/70')} />
      <span className={cn('text-xs font-medium', disabled && 'text-muted-foreground/70')}>
        {label}
      </span>
    </div>
  )
}

export function ActionCard({
  action,
  run,
  logRefs,
  stickyLogRefs,
  clearLogsPending,
  logLineLimit,
  onSelect,
  onCopyField,
  onEdit,
  onView,
  onDelete,
  onRun,
  onRestart,
  onStop,
  onScrollLogToBottom,
  onClearLogs,
  onExpandLogs,
  onOpenHistory,
  readOnly = false,
  autoStart = false,
  /** 该 cell 的快捷键编号 1-9。undefined 表示位置 > 9，不参与快捷键定位（仍可用鼠标操作）。 */
  shortcutIndex,
  /** 是否当前被「修饰键+N」选中（等待下一步操作）。 */
  shortcutSelected = false,
  /** 选中后是否度过了 500ms 冷却期。false 时浮窗显示「加载中...」占位。 */
  shortcutReady = true,
  /** 全局「等待操作」状态下，非选中的其他 cell 是否应该灰显以突出焦点。 */
  shortcutDimmed = false,
}: {
  action: ActionDefinition
  run?: ActionRun
  logRefs: MutableRefObject<Record<string, HTMLDivElement | null>>
  stickyLogRefs: MutableRefObject<Record<string, boolean>>
  clearLogsPending: boolean
  logLineLimit: number
  onSelect: (action: ActionDefinition, run?: ActionRun) => void
  onCopyField: (action: ActionDefinition, field: 'cwd' | 'env' | 'env_file') => void
  onEdit: (action: ActionDefinition) => void
  onView: (action: ActionDefinition) => void
  onDelete: (action: ActionDefinition) => void
  onRun: (actionId: string) => void
  onRestart: (action: ActionDefinition, run?: ActionRun) => void
  onStop: (runId: string) => void
  onScrollLogToBottom: (actionId: string) => void
  onClearLogs: (actionId: string, runId: string) => void
  onExpandLogs: (runId: string) => void
  onOpenHistory: (action: ActionDefinition) => void
  readOnly?: boolean
  /** 是否已开启自启动。开启时在卡片标题左侧显示「自动启动」徽章。 */
  autoStart?: boolean
  shortcutIndex?: number
  shortcutSelected?: boolean
  /** 选中后是否度过了 500ms 冷却期。false 时浮窗显示「加载中...」占位。 */
  shortcutReady?: boolean
  shortcutDimmed?: boolean
}) {
  const { t } = useI18n()
  const status = run?.status ?? 'not_run'
  const isRunning = status === 'running'
  // stopping 是一个用户已点 stop 但子进程尚未真正退出的中间态：停止按钮
  // 应禁用以避免重复点击，运行按钮同理。
  const isLive = isRunning || status === 'stopping'
  const liveLogs = run?.logs ?? []
  // Page size for "load older history" requests: use the same cap as the
  // live tail so each older chunk matches what the user can already see.
  const pageSize = Math.max(1, logLineLimit)
  // Bump every time a new live-tail row is appended so the pagination
  // hook can distinguish "prepended older rows" (shift scrollTop) from
  // "appended live rows" (preserve scrollTop so the sticky-bottom UX
  // keeps the user pinned to the latest output).
  const tailGrew = liveLogs.length
  // clear-logs 完成后父组件给 run.logsClearedAt 自增, 此 effect 侦测到
  // 「同 runId 下 logsClearedAt 变化」时自增 clearEpoch, 让 useLogPagination
  // 立即丢弃 prepended olderLogs / cursor / hasMore, 让 UI 与清空后的
  // run_log_chunks 表保持一致, 无需刷新页面。runId 切换走 hook 自身的
  // reset 分支。
  // 不能靠"logs 从非空变为空"这个长度跳变来判断——run 进入终态后,
  // App.tsx 的 'status' 分支会 invalidateQueries(['action-runs']),
  // 触发的 summary 重拉对不在内存里的 run 永远返回 logs: []（见
  // action.rs ActionRunManager::list 的方案 B PR4 注释), 这会让
  // liveLogs 在用户点"清空日志"之前就已经变成 0——再点一次清空时
  // 0 -> 0 不会触发跳变, olderLogs 里翻页缓存的历史行就永远清不掉。
  const [clearEpoch, setClearEpoch] = useState(0)
  const prevLogsClearedAtRef = useRef(run?.logsClearedAt)
  const prevRunIdRef = useRef<string | null | undefined>(run?.id ?? null)
  useEffect(() => {
    if (
      run?.id === prevRunIdRef.current &&
      run?.logsClearedAt !== undefined &&
      run.logsClearedAt !== prevLogsClearedAtRef.current
    ) {
      setClearEpoch((e) => e + 1)
    }
    prevLogsClearedAtRef.current = run?.logsClearedAt
    prevRunIdRef.current = run?.id ?? null
  }, [run?.id, run?.logsClearedAt])
  // 方案 B (PR 5): 把 liveLogs 中最小的 created_at 作为 before_created_at
  // 游标初值 —— 严格小于比较保证历史分页跳过"已通过 WS 实时推送看到的行".
  const initialBeforeCreatedAt = liveLogs.length > 0
    ? liveLogs.reduce(
        (acc, ev) => (acc && acc < ev.created_at ? acc : ev.created_at),
        liveLogs[0].created_at,
      )
    : null
  const { olderLogs, loadingMore, hasMore, attach: attachLogPagination } = useLogPagination({
    runId: run?.id ?? null,
    pageSize,
    tailGrew,
    initialBeforeCreatedAt,
    resetKey: clearEpoch,
  })
  // Compose the visible list: older prepended rows (chronologically
  // earlier) + the live tail (chronologically later). Live tail is
  // capped at logLineLimit so we slice it after splicing.
  const logs: (ActionRunEvent | LogEvent)[] = olderLogs.length > 0
    ? [...olderLogs, ...liveLogs.slice(-pageSize)]
    : liveLogs.slice(-pageSize)
  // 服务端在 snapshot / heartbeat / log / status 帧里都携带当下 uptime_secs
  // （见 src/action.rs::compute_uptime_secs，push_event / push_op_event /
  // push_created_event 共用）；同时 ActionCard 本地起一个 1s setInterval
  // 在服务端推送间隔里继续走表，避免静默 run、切换 tab 等场景下出现
  // "卡在首帧秒数不动"的问题。
  const baseUptime = run?.uptime_secs
  const [tickSecs, setTickSecs] = useState(0)
  // 服务端推来的 uptime_secs 变化时（snapshot / log / status 任意帧），
  // 把本地累加起点归零，确保"baseUptime + tickSecs"始终等于真实时长。
  useEffect(() => {
    setTickSecs(0)
  }, [baseUptime])
  useEffect(() => {
    if (!isRunning) return
    const id = window.setInterval(() => setTickSecs((s) => s + 1), 1000)
    return () => window.clearInterval(id)
  }, [isRunning])
  const runningForLabel =
    isRunning && typeof baseUptime === 'number'
      ? t('action.runningFor', {
          duration: formatDuration((baseUptime + tickSecs) * 1000, {
            days: t('action.duration.days'),
            hours: t('action.duration.hours'),
            minutes: t('action.duration.minutes'),
            seconds: t('action.duration.seconds'),
          }),
        })
      : null

  return (
    <Card
      data-shortcut-selected={shortcutSelected || undefined}
      className={cn(
        'relative flex h-[400px] min-w-0 flex-col gap-3 transition-all duration-150',
        shortcutSelected && 'ring-2 ring-primary shadow-md',
        shortcutDimmed && 'opacity-50',
      )}
      onClick={() => onSelect(action, run)}
    >
      {/* 选中后的全卡遮罩 —— 让中央浮窗视觉上更聚焦。注意 z-index 比浮窗低 */}
      {shortcutSelected && (
        <div
          aria-hidden
          className="pointer-events-none absolute inset-0 z-10 rounded-lg bg-background/60 backdrop-blur-[1px]"
        />
      )}
      {/* 快捷键提示 —— 始终显示在卡片左上角标题行；被选中后再展开 1/2/3/4 操作键帽 */}
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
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
            <h2 className="truncate text-base font-semibold">{action.name}</h2>
          </div>
          {shortcutSelected && (
            <div
              role="dialog"
              aria-label={t('action.shortcutHint.title')}
              className="absolute left-[10%] top-[30%] z-20 flex w-[80%] flex-col gap-3 rounded-lg border-2 border-primary bg-card/95 p-4 shadow-xl backdrop-blur"
              aria-live="polite"
            >
              {shortcutReady ? (
                <>
                  <p className="text-sm font-semibold text-primary">
                    {t('action.shortcutHint.title')}
                  </p>
                  <div className="grid grid-cols-4 gap-2">
                    <ShortcutOpCell digit="1" icon={Play} label={t('action.run')} disabled={isLive} />
                    <ShortcutOpCell digit="2" icon={RefreshCw} label={t('action.restart')} />
                    <ShortcutOpCell
                      digit="3"
                      icon={Square}
                      label={t('action.stop')}
                      disabled={!isLive || !run}
                    />
                    <ShortcutOpCell
                      digit="4"
                      icon={Eraser}
                      label={t('action.clearLogs')}
                      disabled={!run || !logs.length || clearLogsPending}
                    />
                  </div>
                  <p className="text-xs text-muted-foreground">{t('action.shortcutHint.escape')}</p>
                </>
              ) : (
                <div className="flex items-center justify-center gap-2 py-6 text-sm text-muted-foreground">
                  <Loader2 className="h-4 w-4 animate-spin text-primary" aria-hidden />
                  <span>{t('action.shortcutHint.loading')}</span>
                </div>
              )}
            </div>
          )}
          <p className="mt-1 truncate text-xs text-muted-foreground">{action.id}</p>
        </div>
        <div className="flex shrink-0 items-center gap-1">
          {runningForLabel && (
            <span
              className="text-xs font-medium text-primary tabular-nums"
              title={runningForLabel}
              aria-live="polite"
            >
              {runningForLabel}
            </span>
          )}
          <Badge tone={statusTone(status)}>{statusLabel(t, status)}</Badge>
          <Button variant="ghost" className="h-8 w-8 px-0" onClick={(event) => { event.stopPropagation(); onView(action) }} aria-label={t('action.view')} title={t('action.view')}>
            <Eye className="h-4 w-4" />
          </Button>
          {!readOnly && (
            <>
              <Button
                variant="ghost"
                className="h-8 w-8 px-0"
                onClick={(event) => {
                  event.stopPropagation()
                  onEdit(action)
                }}
                aria-label={t('action.edit')}
              >
                <Pencil className="h-4 w-4" />
              </Button>
              <Button
                variant="ghost"
                className="h-8 w-8 px-0 text-destructive hover:text-destructive hover:bg-destructive/10"
                onClick={(event) => {
                  event.stopPropagation()
                  onDelete(action)
                }}
                aria-label={t('action.delete')}
              >
                <Trash2 className="h-4 w-4" />
              </Button>
            </>
          )}
        </div>
      </div>
      <div className="relative shrink-0">
        <pre className="max-h-16 overflow-hidden rounded-md bg-muted p-3 pr-12 text-xs text-muted-foreground">{action.command}</pre>
        <Button
          variant="ghost"
          className="absolute right-1 top-1 h-8 w-8 px-0"
          onClick={(event) => {
            event.stopPropagation()
            console.log('action.command', action.command)
            void navigator.clipboard?.writeText(action.command)
          }}
          aria-label={t('action.copyCommand')}
          title={t('action.copyCommand')}
        >
          <Copy className="h-4 w-4" />
        </Button>
      </div>
      <div className="grid shrink-0 gap-1 text-xs text-muted-foreground sm:grid-cols-2">
        <div className="flex min-w-0 items-center gap-1">
          <p className="truncate" title={action.cwd || '-'}>cwd: {action.cwd || '-'}</p>
          <Button
            variant="ghost"
            className="cursor-pointer h-6 w-6 shrink-0 px-0"
            disabled={readOnly || !action.cwd}
            onClick={(event) => {
              event.stopPropagation()
              onCopyField(action, 'cwd')
            }}
            aria-label={t('action.copyField.cwd')}
            title={t('action.copyField.cwd')}
          >
            <Copy className="h-3.5 w-3.5" />
          </Button>
        </div>
        <div className="flex min-w-0 items-center gap-1">
          <p className="truncate" title={Object.entries(action.env ?? {}).map(([key, value]) => `${key}=${value}`).join(', ') || '-'}>env: {Object.keys(action.env ?? {}).length ? Object.keys(action.env).join(', ') : '-'}</p>
          <Button
            variant="ghost"
            className="cursor-pointer h-6 w-6 shrink-0 px-0"
            disabled={readOnly || !Object.keys(action.env ?? {}).length}
            onClick={(event) => {
              event.stopPropagation()
              onCopyField(action, 'env')
            }}
            aria-label={t('action.copyField.env')}
            title={t('action.copyField.env')}
          >
            <Copy className="h-3.5 w-3.5" />
          </Button>
        </div>
        <div className="flex min-w-0 items-center gap-1 sm:col-span-2">
          <p className="truncate" title={[...(action.env_files ?? []), action.env_file].filter(Boolean).join(', ') || '-'}>env file: {[...(action.env_files ?? []), action.env_file].filter(Boolean).join(', ') || '-'}</p>
          <Button
            variant="ghost"
            className="cursor-pointer h-6 w-6 shrink-0 px-0"
            disabled={readOnly || !(action.env_file || (action.env_files ?? []).length)}
            onClick={(event) => {
              event.stopPropagation()
              onCopyField(action, 'env_file')
            }}
            aria-label={t('action.copyField.envFile')}
            title={t('action.copyField.envFile')}
          >
            <Copy className="h-3.5 w-3.5" />
          </Button>
        </div>
      </div>
      <div className="flex shrink-0 flex-wrap items-center gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <Button
            onClick={(event) => {
              event.stopPropagation()
              onRun(action.id)
            }}
            disabled={isLive}
          >
            <Play className="h-4 w-4" />
            {t('action.run')}
          </Button>
          <Button
            variant="secondary"
            onClick={(event) => {
              event.stopPropagation()
              onRestart(action, run)
            }}
          >
            <RefreshCw className="h-4 w-4" />
            {t('action.restart')}
          </Button>
          <Button
            variant="outline"
            onClick={(event) => {
              event.stopPropagation()
              if (run) onStop(run.id)
            }}
            disabled={!isLive || !run}
          >
            <Square className="h-4 w-4" />
            {t('action.stop')}
          </Button>
        </div>
        <div className="ml-auto flex items-center gap-2">
          <Button
            variant="outline"
            className="h-9 w-9 px-0"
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
            variant="outline"
            className="h-9 w-9 px-0"
            onClick={(event) => {
              event.stopPropagation()
              onScrollLogToBottom(action.id)
            }}
            disabled={!run || !logs.length}
            aria-label={t('action.scrollLogBottom')}
            title={t('action.scrollLogBottom')}
          >
            <ArrowDownToLine className="h-4 w-4" />
          </Button>
          <Button
            variant="outline"
            className="h-9 w-9 px-0"
            onClick={(event) => {
              event.stopPropagation()
              if (run) onClearLogs(action.id, run.id)
            }}
            disabled={!run || !logs.length || clearLogsPending}
            aria-label={t('action.clearLogs')}
            title={t('action.clearLogs')}
          >
            <Eraser className="h-4 w-4" />
          </Button>
          <Button
            variant="outline"
            className="h-9 w-9 px-0"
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
        </div>
      </div>
      <div
        ref={(element) => {
          logRefs.current[action.id] = element
          if (element && stickyLogRefs.current[action.id] === undefined) {
            stickyLogRefs.current[action.id] = true
          }
          if (element && stickyLogRefs.current[action.id]) {
            scrollElementToBottom(element)
          }
          attachLogPagination(element)
        }}
        onScroll={(event) => {
          stickyLogRefs.current[action.id] = isScrolledToBottom(event.currentTarget)
        }}
        className="min-h-0 flex-1 overflow-auto rounded-md border bg-black p-3 font-mono text-xs dark:bg-slate-950"
      >
        <div className="mb-2 flex items-center gap-2 text-slate-500">
          <Terminal className="h-3.5 w-3.5 text-primary" />
          <span className="text-slate-400">{t('action.logOutput')}</span>
        </div>
        {olderLogs.length > 0 || loadingMore ? (
          <div className="mb-2 text-slate-500">
            {loadingMore
              ? t('action.loadingOlderLogs')
              : hasMore
                ? t('action.scrollUpForMore')
                : t('action.noMoreHistory')}
          </div>
        ) : null}
        {logs.length ? (
          logs.map((event, index) => (
            <div
              key={`${event.created_at}-${index}`}
              className={event.stream === 'stderr' ? 'text-rose-400' : event.kind === 'status' ? 'text-amber-300' : 'text-slate-300'}
            >
              <span className="text-slate-500">[{event.stream}] </span>
              {stripAnsi(event.data)}
            </div>
          ))
        ) : (
          <p className="text-slate-500">{t('action.noLogOutput')}</p>
        )}
      </div>
    </Card>
  )
}
