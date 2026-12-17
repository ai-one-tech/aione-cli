import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import ArrowDownToLine from 'lucide-react/dist/esm/icons/arrow-down-to-line'
import Eraser from 'lucide-react/dist/esm/icons/eraser'
import Play from 'lucide-react/dist/esm/icons/play'
import RefreshCw from 'lucide-react/dist/esm/icons/refresh-cw'
import Square from 'lucide-react/dist/esm/icons/square'
import { Dialog } from '../../components/ui/dialog'
import { Button } from '../../components/ui/button'
import { Checkbox } from '../../components/ui/checkbox'
import { isScrolledToBottom, scrollElementToBottom, stripAnsi } from '../../lib/logs'
import { useLogPagination } from '../../lib/useLogPagination'
import type { LogEvent } from '../../lib/useLogPagination'
import type { ActionDefinition, ActionRun, ActionRunEvent } from '../../types'
import { cn } from '../../lib/utils'
import { useI18n } from '../../i18n'

export function ActionLogsDialog({
  action,
  run,
  open,
  runPending,
  restartPending,
  stopPending,
  clearLogsPending,
  logLineLimit,
  onClose,
  onRun,
  onRestart,
  onStop,
  onScrollToBottom,
  onClearLogs,
}: {
  action?: ActionDefinition
  run?: ActionRun
  open: boolean
  runPending: boolean
  restartPending: boolean
  stopPending: boolean
  clearLogsPending: boolean
  logLineLimit: number
  onClose: () => void
  onRun: (actionId: string) => void
  onRestart: (runId: string) => void
  onStop: (runId: string) => void
  onScrollToBottom: () => void
  onClearLogs: () => void
}) {
  const { t } = useI18n()
  // 默认不换行（长行横向滚动），勾选后自动换行；每次打开弹窗重置
  const [wrapLines, setWrapLines] = useState(false)
  
  const logRef = useRef<HTMLDivElement | null>(null)
  // 当用户向上滚动查看历史日志时, 暂停自动置底; 仅在贴底时才跟随新输出。
  // 默认 true 让首次打开 Dialog 时滚到底部, 之后由 onScroll 实时更新。
  const stickToBottomRef = useRef(true)
  const liveLogs = run?.logs ?? []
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
  // 游标初值 —— WS 帧与 SQLite 落库共用同一份字面量 (见 spawn_reader),
  // 严格小于比较保证历史分页第一页跳过"已通过 WS 实时推送看到的行",
  // 即便 icmp_seq 重复输出 stream+data 各异也不再有"重复行"。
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
  const logs: (ActionRunEvent | LogEvent)[] = olderLogs.length > 0
    ? [...olderLogs, ...liveLogs.slice(-pageSize)]
    : liveLogs.slice(-pageSize)
  const hasLogs = Boolean(logs.length)
  const status = run?.status ?? 'not_run'
  const isRunning = status === 'running'

  useLayoutEffect(() => {
    if (!open) return
    // 打开 / 切换 run 时强制贴底, 并把 sticky 标记复位为 true。
    stickToBottomRef.current = true
    const frame = requestAnimationFrame(() => {
      scrollElementToBottom(logRef.current)
    })
    return () => cancelAnimationFrame(frame)
  }, [open, run?.id])

  // 单独用一个 effect 绑定/重绑滚动监听 —— `attachLogPagination` 在
  // `beforeCreatedAt` 游标推进后会拿到新的引用 (它的 useCallback 依赖
  // 分页游标), 必须让这个 effect 跟着重跑, 否则 DOM 上绑的 onScroll 闭包
  // 永远是"打开 Dialog 那一刻"的 loadOlder, 之后每次滚动触发的都是同一个
  // 过期游标 —— 翻页请求永远带着同一个 before_created_at, 翻不到更早的
  // 历史。之前把这一步和上面的"强制贴底"合并成一个 effect、又特意把
  // attachLogPagination 排除出 deps 来避免这个重绑, 就是这里卡住的根因。
  // `attach` 自身用 boundElementRef/boundListenerRef 保证了重复调用时先
  // 卸载旧监听器再挂新的, 所以这里放心让它随游标一起重绑。
  useEffect(() => {
    if (!open) return
    attachLogPagination(logRef.current)
  }, [open, attachLogPagination])

  // 新日志追加时: 只有用户当前仍贴在底部才自动滚到底,
  // 否则保持原 viewport 不动, 让用户能继续阅读历史。
  useLayoutEffect(() => {
    if (!open) return
    if (!stickToBottomRef.current) return
    const frame = requestAnimationFrame(() => {
      scrollElementToBottom(logRef.current)
    })
    return () => cancelAnimationFrame(frame)
  }, [open, run?.logs?.length])

  return (
    <Dialog
      open={open}
      title={run?.action_name ? t('action.logsTitle', { name: run.action_name }) : t('action.logs')}
      onClose={onClose}
      className="max-w-5xl"
    >
      <div className="space-y-3">
        <div className="flex flex-wrap items-center gap-2">
          <div className="min-w-0 flex-1 rounded-md border border-border bg-muted px-2.5 py-1.5">
            <p className="truncate text-xs text-muted-foreground">{run?.rendered_command ?? t('action.noRunSelected')}</p>
          </div>
          <Button
            type="button"
            className="h-8 px-2.5 text-xs"
            onClick={() => action && onRun(action.id)}
            disabled={isRunning || !action || runPending}
            aria-label={t('action.run')}
            title={t('action.run')}
          >
            <Play className="h-3.5 w-3.5" />
            {t('action.run')}
          </Button>
          <Button
            type="button"
            variant="secondary"
            className="h-8 px-2.5 text-xs"
            onClick={() => run && onRestart(run.id)}
            disabled={!run || restartPending}
            aria-label={t('action.restart')}
            title={t('action.restart')}
          >
            <RefreshCw className="h-3.5 w-3.5" />
            {t('action.restart')}
          </Button>
          <Button
            type="button"
            variant="outline"
            className="h-8 px-2.5 text-xs"
            onClick={() => run && onStop(run.id)}
            disabled={!isRunning || !run || stopPending}
            aria-label={t('action.stop')}
            title={t('action.stop')}
          >
            <Square className="h-3.5 w-3.5" />
            {t('action.stop')}
          </Button>
          <Button
            type="button"
            variant="outline"
            className="h-8 w-8 shrink-0 px-0"
            onClick={() => {
              onScrollToBottom()
              scrollElementToBottom(logRef.current)
            }}
            disabled={!hasLogs}
            aria-label={t('action.scrollLogBottom')}
            title={t('action.scrollLogBottom')}
          >
            <ArrowDownToLine className="h-3.5 w-3.5" />
          </Button>
          <Button
            type="button"
            variant="outline"
            className="h-8 w-8 shrink-0 px-0"
            onClick={onClearLogs}
            disabled={!hasLogs || clearLogsPending}
            aria-label={t('action.clearLogs')}
            title={t('action.clearLogs')}
          >
            <Eraser className="h-3.5 w-3.5" />
          </Button>
          <label className="inline-flex h-8 shrink-0 cursor-pointer items-center gap-1.5 rounded-md border bg-card px-2.5 text-xs transition-colors hover:bg-accent hover:text-accent-foreground">
            <Checkbox checked={wrapLines} onChange={(event) => setWrapLines(event.target.checked)} />
            <span>{t('action.wrapLines')}</span>
          </label>
        </div>
        <div
          ref={logRef}
          onScroll={(event) => {
            stickToBottomRef.current = isScrolledToBottom(event.currentTarget)
          }}
          className="h-[65vh] min-w-0 max-w-full overflow-auto rounded-md border border-border bg-slate-950 p-4 font-mono text-xs"
        >
          {/* 不换行时内层撑到最长行宽度（w-max），外层 overflow-auto 即出现横向滚动条 */}
          <div className={wrapLines ? undefined : 'w-max min-w-full'}>
          {olderLogs.length > 0 || loadingMore ? (
            <div className="mb-2 text-muted-foreground/80">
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
                className={cn(
                  wrapLines ? 'whitespace-pre-wrap' : 'whitespace-pre',
                  event.stream === 'stderr' ? 'text-rose-400' : event.kind === 'status' ? 'text-amber-400' : 'text-slate-300',
                )}
              >
                <span className="text-muted-foreground/80">[{event.stream}] </span>
                {stripAnsi(event.data)}
              </div>
            ))
          ) : (
            <p className="text-muted-foreground/80">{t('action.noLogOutput')}</p>
          )}
          </div>
        </div>
      </div>
    </Dialog>
  )
}
