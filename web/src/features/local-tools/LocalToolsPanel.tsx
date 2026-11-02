import { useCallback, useEffect, useMemo, useState } from "react"
import Loader2 from 'lucide-react/dist/esm/icons/loader-2'
import RefreshCw from 'lucide-react/dist/esm/icons/refresh-cw'
import Search from 'lucide-react/dist/esm/icons/search'
import Square from 'lucide-react/dist/esm/icons/square'
import X from 'lucide-react/dist/esm/icons/x'
import { Button } from '../../components/ui/button'
import { Checkbox } from '../../components/ui/checkbox'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { useI18n, type Translate } from '../../i18n'
import {
  type LocalProcess,
  type LocalProcessPort,
  type LocalToolDescriptor,
  type StopProcessResult,
  listLocalProcesses,
  listLocalTools,
  stopLocalProcess,
} from '../../lib/api'
import { IntranetTunnelTool } from './IntranetTunnelTool'
import { SqlQueryTool } from './SqlQueryTool'

const LAST_ACTIVE_TOOL_STORAGE_KEY = 'aione-cli.local-tools.active-id'

function loadLastActiveToolId(): string | null {
  if (typeof window === 'undefined') return null
  try {
    return window.localStorage.getItem(LAST_ACTIVE_TOOL_STORAGE_KEY)
  } catch {
    return null
  }
}

function saveLastActiveToolId(id: string | null): void {
  if (typeof window === 'undefined') return
  try {
    if (id === null) {
      window.localStorage.removeItem(LAST_ACTIVE_TOOL_STORAGE_KEY)
    } else {
      window.localStorage.setItem(LAST_ACTIVE_TOOL_STORAGE_KEY, id)
    }
  } catch {
    // 忽略存储失败（隐私模式、配额超限等），不影响选中行为。
  }
}

/**
 * 工具名 / 描述的本地化查表。
 *
 * 后端 `/api/tools` 下发的 `name` / `description` 是固定语言的字符串
 * （见 `src/tools.rs::list_tools`），跟随不了前端的语言切换。所以这里
 * 以稳定的 `tool.id` 为准去查 `localTools.items.<id>.<field>`；查不到
 * （后端新增了工具但前端还没补文案）就回退到后端下发的原文，保证列表
 * 永远有内容可显示，而不是露出 i18n key。
 */
function toolLabel(
  t: Translate,
  tool: LocalToolDescriptor,
  field: 'name' | 'description',
): string {
  const key = `localTools.items.${tool.id}.${field}`
  const translated = t(key)
  if (translated !== key) return translated
  return field === 'name' ? tool.name : tool.description
}

/**
 * "Coding Tools → 本地工具" 面板。
 *
 * 左侧列出当前内置的本地工具；右侧展示选中工具的详情。
 * 目前内置的第一个工具是「本地进程」，可列出本机所有进程及监听
 * 端口，并按 PID / 进程名 / 端口 / 可执行路径过滤，一键结束占用
 * 进程。后续新增工具时往 `localTools` 中追加即可。
 */
export function LocalToolsPanel({
  onJumpToLinkedRecord,
}: {
  /** 透传给「内网穿透」工具，点击自动创建记录标题旁的跳转图标时触发。 */
  onJumpToLinkedRecord?: (source: 'action' | 'pm2', targetId: string) => void
}) {
  const { t } = useI18n()
  const [tools, setTools] = useState<LocalToolDescriptor[]>([])
  const [loadFailed, setLoadFailed] = useState(false)
  const [activeId, setActiveId] = useState<string | null>(() => loadLastActiveToolId())

  // activeId 变化时同步写入本地存储，并刷新工具列表。
  // （新持久化逻辑 + 既有 listLocalTools 调用合并到同一个 effect，避免两次触发。）
  useEffect(() => {
    saveLastActiveToolId(activeId)
    const ctrl = new AbortController()
    listLocalTools(ctrl.signal)
      .then((items) => {
        setTools(items)
        setLoadFailed(false)
        if (items.length === 0) return
        // 如果之前保存过 id 且仍在列表中，沿用用户上次的选中；
        // 否则（首次访问 / 保存的 id 已下线）回退到第一个工具。
        setActiveId((prev) => {
          if (prev !== null && items.some((tool) => tool.id === prev)) {
            return prev
          }
          return items[0].id
        })
      })
      .catch(() => setLoadFailed(true))
    return () => ctrl.abort()
  }, [activeId])

  const active = useMemo(
    () => tools.find((tool) => tool.id === activeId) ?? null,
    [tools, activeId],
  )

  return (
    <div className="grid gap-4 lg:grid-cols-[14rem_1fr]">
      <aside className="space-y-1 rounded-md border bg-card p-2">
        <h3 className="px-2 pb-2 pt-1 text-xs font-medium uppercase tracking-wide text-muted-foreground">
          {t('localTools.sidebarTitle')}
        </h3>
        {loadFailed && (
          <p className="px-2 py-3 text-xs text-destructive">
            {t('localTools.loadFailed')}
          </p>
        )}
        {!loadFailed && tools.length === 0 && (
          <p className="px-2 py-3 text-xs text-muted-foreground">
            {t('localTools.empty')}
          </p>
        )}
        <ul className="space-y-1">
          {tools.map((tool) => {
            const selected = tool.id === activeId
            return (
              <li key={tool.id}>
                <button
                  type="button"
                  className={
                    'flex w-full flex-col items-start gap-0.5 rounded-md border px-3 py-2 text-left text-xs transition-colors ' +
                    (selected
                      ? 'border-primary bg-primary/10 text-foreground'
                      : 'border-transparent text-muted-foreground hover:bg-accent hover:text-accent-foreground')
                  }
                  onClick={() => setActiveId(tool.id)}
                >
                  <span className="font-medium">{toolLabel(t, tool, 'name')}</span>
                  <span className="line-clamp-2 text-xs text-muted-foreground">
                    {toolLabel(t, tool, 'description')}
                  </span>
                </button>
              </li>
            )
          })}
        </ul>
      </aside>

      <section className="min-w-0 space-y-3">
        {active === null ? (
          <div className="flex items-center justify-center rounded-md border bg-card py-12">
            <p className="text-xs text-muted-foreground">
              {t('localTools.selectPrompt')}
            </p>
          </div>
        ) : active.id === 'local-processes' ? (
          <LocalProcessesTool />
        ) : active.id === 'sql-query' ? (
          <SqlQueryTool />
        ) : active.id === 'intranet-tunnel' ? (
          <IntranetTunnelTool onJumpToLinkedRecord={onJumpToLinkedRecord} />
        ) : (
          <div className="flex items-center justify-center rounded-md border bg-card py-12">
            <p className="text-xs text-muted-foreground">
              {t('probe.subMenu.comingSoon')}
            </p>
          </div>
        )}
      </section>
    </div>
  )
}

/** 把监听端口数组格式化成人类可读的字符串，例如 "tcp 0.0.0.0:37891, tcp :::80"。 */
function formatPorts(ports: LocalProcessPort[]): string {
  if (ports.length === 0) return ''
  return ports
    .map((p) => `${p.protocol} ${p.address}:${p.port}`)
    .join(', ')
}

/** `note_code` → i18n 键后缀。后端取值见 `src/tools.rs::stop_note_code`。 */
const STOP_NOTE_KEYS: Record<string, string> = {
  terminate_process: 'terminateProcess',
  sigkill: 'sigkill',
  sigterm: 'sigterm',
}

/**
 * 把杀进程结果的 note 本地化。
 *
 * 后端的 `note` 是固定中文，跟不了语言切换，所以优先用 `note_code` 查
 * `localProcesses.note.*`；`still_running` 为真时再套一层 `stillRunning`
 * 模板（后端在那种情况下也会给 `note` 拼中文后缀，这里不用它）。
 *
 * 旧后端不返回 `note_code` / `still_running`，此时回退到 `note` 原文 ——
 * 语言可能不对，但绝不会显示空白或 i18n key。
 */
function localizeStopNote(
  t: Translate,
  result: StopProcessResult,
): string {
  const suffix = result.note_code ? STOP_NOTE_KEYS[result.note_code] : undefined
  if (suffix === undefined) {
    return result.note || t('localProcesses.note.unknown')
  }
  const base = t(`localProcesses.note.${suffix}`)
  return result.still_running
    ? t('localProcesses.note.stillRunning', { note: base })
    : base
}

/** 本地进程工具：列出全部进程 + 过滤（PID/进程名/端口/路径）+ 杀进程。 */
function LocalProcessesTool() {
  const { t } = useI18n()
  const [processes, setProcesses] = useState<LocalProcess[]>([])
  const [loading, setLoading] = useState(false)
  const [loadFailed, setLoadFailed] = useState(false)
  const [filter, setFilter] = useState('')
  // 防抖：输入框每次按键都更新 `filter`（受控流畅），但真正参与过滤的是
  // `debouncedFilter` —— 用户停下来 ~250ms 后才推进，避免每按一键就重算
  // 全量 processes.map / 多次 toLowerCase / 多字段 includes 在大列表上卡顿。
  const [debouncedFilter, setDebouncedFilter] = useState('')
  const [onlyListening, setOnlyListening] = useState(false)
  const [pendingStop, setPendingStop] = useState<LocalProcess | null>(null)
  const [forceKill, setForceKill] = useState(false)
  const [stopping, setStopping] = useState(false)
  const [stopMessage, setStopMessage] = useState<{
    kind: 'success' | 'error'
    text: string
  } | null>(null)

  const refresh = useCallback(async () => {
    setLoading(true)
    setLoadFailed(false)
    try {
      const items = await listLocalProcesses()
      setProcesses(items)
    } catch (err) {
      setLoadFailed(true)
      setStopMessage({
        kind: 'error',
        text:
          err instanceof Error
            ? err.message
            : t('localProcesses.loadFailed'),
      })
    } finally {
      setLoading(false)
    }
  }, [t])

  useEffect(() => {
    void refresh()
  }, [refresh])

  // 防抖同步：filter -> debouncedFilter。
  // effect 依赖 [filter]：每次按键都重置 timer，cleanup 清掉上一次的，
  // 真正停下来 ~250ms 才把值推进到 debouncedFilter。
  useEffect(() => {
    const timer = window.setTimeout(() => setDebouncedFilter(filter), 250)
    return () => window.clearTimeout(timer)
  }, [filter])

  const filtered = useMemo(() => {
    const q = debouncedFilter.trim().toLowerCase()
    return processes.filter((proc) => {
      if (onlyListening && proc.ports.length === 0) {
        return false
      }
      if (!q) return true
      if (proc.pid.toString().includes(q)) return true
      if (proc.process_name && proc.process_name.toLowerCase().includes(q)) {
        return true
      }
      if (proc.exe_path && proc.exe_path.toLowerCase().includes(q)) {
        return true
      }
      if (proc.cmd.some((arg) => arg.toLowerCase().includes(q))) {
        return true
      }
      // 端口字段同步支持搜索：address / port / protocol。
      for (const port of proc.ports) {
        if (port.port.toLowerCase().includes(q)) return true
        if (port.address.toLowerCase().includes(q)) return true
        if (port.protocol.toLowerCase().includes(q)) return true
      }
      return false
    })
  }, [processes, debouncedFilter, onlyListening])

  async function handleConfirmStop() {
    if (!pendingStop) return
    setStopping(true)
    try {
      const result: StopProcessResult = await stopLocalProcess(
        pendingStop.pid,
        forceKill,
      )
      setPendingStop(null)
      setForceKill(false)
      const note = localizeStopNote(t, result)
      if (result.stopped) {
        setStopMessage({
          kind: 'success',
          text: t('localProcesses.stopSuccess', {
            pid: pendingStop.pid,
            note,
          }),
        })
      } else {
        setStopMessage({
          kind: 'error',
          text: t('localProcesses.stopResultNotStopped', {
            pid: pendingStop.pid,
            note,
          }),
        })
      }
      await refresh()
    } catch (err) {
      const message =
        err instanceof Error
          ? err.message
          : t('localProcesses.stopUnknownError')
      setStopMessage({ kind: 'error', text: message })
    } finally {
      setStopping(false)
    }
  }

  return (
    <div className="space-y-3">
      <header className="flex flex-wrap items-center justify-between gap-2">
        <div className="space-y-1">
          <h3 className="text-sm font-semibold">{t('localProcesses.title')}</h3>
          <p className="text-xs text-muted-foreground">{t('localProcesses.description')}</p>
        </div>
        <Button
          type="button"
          variant="outline"
          className="h-8 gap-1.5 px-3 text-xs"
          onClick={() => void refresh()}
          disabled={loading}
          aria-label={t('localProcesses.refresh')}
          title={t('localProcesses.refresh')}
        >
          {loading ? (
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
          ) : (
            <RefreshCw className="h-3.5 w-3.5" />
          )}
          {t('localProcesses.refresh')}
        </Button>
      </header>

      <div className="flex flex-wrap items-center gap-3">
        <div className="relative flex-1 min-w-[16rem]">
          <Search className="pointer-events-none absolute left-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            value={filter}
            onChange={(event) => setFilter(event.target.value)}
            placeholder={t('localProcesses.searchPlaceholder')}
            className="h-9 pl-9 pr-3"
          />
        </div>
        <label className="flex h-9 cursor-pointer items-center gap-2 rounded-md border bg-card px-3 text-xs">
          <Checkbox
            checked={onlyListening}
            onChange={(event) => setOnlyListening(event.target.checked)}
          />
          <span>{t('localProcesses.onlyListening')}</span>
        </label>
      </div>

      {stopMessage && (
        <div
          role="status"
          className={
            'flex items-start justify-between gap-2 rounded-md border p-3 text-xs ' +
            (stopMessage.kind === 'success'
              ? 'border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300'
              : 'border-destructive/40 bg-destructive/10 text-destructive')
          }
        >
          <span className="flex-1 break-words">{stopMessage.text}</span>
          <button
            type="button"
            className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-current opacity-70 transition-opacity hover:opacity-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            onClick={() => setStopMessage(null)}
            aria-label={t('common.close')}
            title={t('common.close')}
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      )}

      <div className="overflow-hidden rounded-md border">
        <table className="w-full text-xs">
          <thead className="bg-muted/50 text-xs uppercase tracking-wide text-muted-foreground">
            <tr>
              <th className="px-3 py-2 text-left font-medium">{t('localProcesses.col.pid')}</th>
              <th className="px-3 py-2 text-left font-medium">{t('localProcesses.col.process')}</th>
              <th className="px-3 py-2 text-left font-medium">{t('localProcesses.col.ports')}</th>
              <th className="px-3 py-2 text-right font-medium">{t('localProcesses.col.actions')}</th>
            </tr>
          </thead>
          <tbody>
            {filtered.length === 0 && (
              <tr>
                <td colSpan={4} className="px-3 py-6 text-center text-xs text-muted-foreground">
                  {loadFailed
                    ? t('localProcesses.loadFailed')
                    : loading
                      ? t('localProcesses.loading')
                      : t('localProcesses.empty')}
                </td>
              </tr>
            )}
            {filtered.map((proc) => {
              const appLabel =
                proc.process_name ?? t('localProcesses.unknownProcess')
              const portSummary =
                proc.ports.length > 0
                  ? formatPorts(proc.ports)
                  : t('localProcesses.noPorts')
              return (
                <tr key={proc.pid} className="border-t">
                  <td className="px-3 py-2 font-mono text-xs">{proc.pid}</td>
                  <td className="px-3 py-2">
                    <div className="flex flex-col">
                      <span className="font-medium">{appLabel}</span>
                      {proc.exe_path && (
                        <span
                          className="max-w-[24rem] truncate text-xs text-muted-foreground"
                          title={proc.exe_path}
                        >
                          {proc.exe_path}
                        </span>
                      )}
                    </div>
                  </td>
                  <td className="px-3 py-2 font-mono text-xs">
                    {portSummary}
                  </td>
                  <td className="px-3 w-[100px] py-2 text-right">
                    <Button
                      type="button"
                      variant="outline"
                      className="h-8 gap-1 px-2.5 text-xs"
                      onClick={() => {
                        setForceKill(false)
                        setPendingStop(proc)
                      }}
                      aria-label={t('localProcesses.stopAction', { pid: proc.pid })}
                      title={t('localProcesses.stopAction', { pid: proc.pid })}
                    >
                      <Square className="h-3.5 w-3.5" />
                      {t('localProcesses.stop')}
                    </Button>
                  </td>
                </tr>
              )
            })}
          </tbody>
        </table>
      </div>

      <p className="text-xs text-muted-foreground">
        {t('localProcesses.footerHint')}
      </p>

      <Dialog
        open={pendingStop !== null}
        onClose={() => {
          if (stopping) return
          setPendingStop(null)
          setForceKill(false)
        }}
        title={t('localProcesses.confirmTitle')}
        footer={
          <>
            <Button
              type="button"
              variant="outline"
              className="h-8 px-3 text-xs"
              onClick={() => {
                setPendingStop(null)
                setForceKill(false)
              }}
              disabled={stopping}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="button"
              variant="destructive"
              className="h-8 px-3 text-xs"
              onClick={() => void handleConfirmStop()}
              disabled={stopping}
            >
              {stopping ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : null}
              {t('localProcesses.confirmStop')}
            </Button>
          </>
        }
      >
        {pendingStop && (
          <div className="space-y-3 text-xs">
            <p>
              {pendingStop.ports.length > 0
                ? t('localProcesses.confirmBodyWithPorts', {
                    pid: pendingStop.pid,
                    name:
                      pendingStop.process_name ??
                      t('localProcesses.unknownProcess'),
                    ports: formatPorts(pendingStop.ports),
                  })
                : t('localProcesses.confirmBody', {
                    pid: pendingStop.pid,
                    name:
                      pendingStop.process_name ??
                      t('localProcesses.unknownProcess'),
                  })}
            </p>
            <label className="flex cursor-pointer items-center gap-2 rounded-md border bg-card px-3 py-2">
              <Checkbox
                checked={forceKill}
                onChange={(event) => setForceKill(event.target.checked)}
              />
              <div className="space-y-0.5">
                <span className="text-xs font-medium">
                  {t('localProcesses.forceLabel')}
                </span>
                <p className="text-xs text-muted-foreground">
                  {t('localProcesses.forceHint')}
                </p>
              </div>
            </label>
          </div>
        )}
      </Dialog>
    </div>
  )
}
