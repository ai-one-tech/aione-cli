import { useCallback, useEffect, useMemo, useState } from 'react'
import ArrowUpRight from 'lucide-react/dist/esm/icons/arrow-up-right'
import Copy from 'lucide-react/dist/esm/icons/copy'
import ExternalLink from 'lucide-react/dist/esm/icons/external-link'
import Loader2 from 'lucide-react/dist/esm/icons/loader-2'
import Pencil from 'lucide-react/dist/esm/icons/pencil'
import Play from 'lucide-react/dist/esm/icons/play'
import Plus from 'lucide-react/dist/esm/icons/plus'
import RefreshCw from 'lucide-react/dist/esm/icons/refresh-cw'
import Square from 'lucide-react/dist/esm/icons/square'
import Trash2 from 'lucide-react/dist/esm/icons/trash-2'
import { Badge } from '../../components/ui/badge'
import { Button } from '../../components/ui/button'
import { Card } from '../../components/ui/card'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { Kbd } from '../../components/ui/kbd'
import { TabsList, TabsTrigger } from '../../components/ui/tabs'
import { useI18n, type Translate } from '../../i18n'
import {
  type IntranetTunnelRecord,
  type IntranetTunnelStatus,
  deleteIntranetTunnel,
  listIntranetTunnels,
  startIntranetTunnel,
  stopIntranetTunnel,
} from '../../lib/api'
import { pushToast } from '../../lib/toast'
import { IntranetTunnelFormDialog } from './IntranetTunnelFormDialog'

/** 有「启动中」的行时按此间隔轮询刷新，直到全部转出该状态。 */
const STARTING_POLL_INTERVAL_MS = 5000

/** 记住上一次「类型」「状态」筛选，下次打开面板时自动恢复。 */
const FILTER_STORAGE_KEY = 'aione-cli.local-tools.intranet-tunnel.filters'

type StoredIntranetTunnelFilters = {
  provider: string
  status: string
}

function loadStoredFilters(): StoredIntranetTunnelFilters {
  if (typeof window === 'undefined') return { provider: 'all', status: 'all' }
  try {
    const raw = window.localStorage.getItem(FILTER_STORAGE_KEY)
    if (!raw) return { provider: 'all', status: 'all' }
    const parsed = JSON.parse(raw) as Partial<StoredIntranetTunnelFilters>
    return {
      provider: typeof parsed.provider === 'string' ? parsed.provider : 'all',
      status: typeof parsed.status === 'string' ? parsed.status : 'all',
    }
  } catch {
    return { provider: 'all', status: 'all' }
  }
}

function saveStoredFilters(filters: StoredIntranetTunnelFilters): void {
  if (typeof window === 'undefined') return
  try {
    window.localStorage.setItem(FILTER_STORAGE_KEY, JSON.stringify(filters))
  } catch {
    // 忽略存储失败（隐私模式、配额超限等），不影响筛选本身。
  }
}

/**
 * 「内网穿透」主面板：统一列出手动创建和 Action/PM2 转发创建的 localtunnel
 * 绑定历史，支持按类型（provider）Tab + 名称/端口/域名/状态四个字段筛选，
 * 并提供启动/停止/删除操作。全部筛选走前端内存过滤，不加后端查询参数
 * （历史表数据量级和「本地进程」列表相当）。
 */
export function IntranetTunnelTool({
  onJumpToLinkedRecord,
}: {
  /** 点击「跳转到关联记录」图标时触发；只有 source !== 'manual' 的记录才会展示该图标。 */
  onJumpToLinkedRecord?: (source: 'action' | 'pm2', targetId: string) => void
}) {
  const { t } = useI18n()
  const [rows, setRows] = useState<IntranetTunnelRecord[]>([])
  const [loading, setLoading] = useState(false)
  const [loadFailed, setLoadFailed] = useState(false)
  // `'create'` = 新建弹窗；`IntranetTunnelRecord` = 编辑该记录的弹窗；`null` = 关闭。
  const [editing, setEditing] = useState<IntranetTunnelRecord | 'create' | null>(null)
  const [pendingDelete, setPendingDelete] = useState<IntranetTunnelRecord | null>(null)
  const [deleting, setDeleting] = useState(false)
  const [busyId, setBusyId] = useState<string | null>(null)

  const [activeProvider, setActiveProvider] = useState<string>(() => loadStoredFilters().provider)
  const [nameFilter, setNameFilter] = useState('')
  const [portFilter, setPortFilter] = useState('')
  const [domainFilter, setDomainFilter] = useState('')
  const [statusFilter, setStatusFilter] = useState<'all' | IntranetTunnelStatus>(
    () => loadStoredFilters().status as 'all' | IntranetTunnelStatus,
  )
  // 防抖：三个文本筛选框每次按键都更新受控 state（流畅输入），真正参与
  // 过滤的是 debouncedText，用户停下来 ~250ms 后才推进，避免大列表上
  // 每按一键都重算一次 filteredRows（与「本地进程」工具同一模式）。
  const [debouncedText, setDebouncedText] = useState({ name: '', port: '', domain: '' })

  const refresh = useCallback(async () => {
    setLoading(true)
    setLoadFailed(false)
    try {
      const items = await listIntranetTunnels()
      setRows(items)
    } catch (err) {
      setLoadFailed(true)
      pushToast(
        'error',
        err instanceof Error ? err.message : t('localTools.intranetTunnel.loadFailed'),
      )
    } finally {
      setLoading(false)
    }
  }, [t])

  useEffect(() => {
    void refresh()
  }, [refresh])

  useEffect(() => {
    saveStoredFilters({ provider: activeProvider, status: statusFilter })
  }, [activeProvider, statusFilter])

  useEffect(() => {
    const timer = window.setTimeout(
      () => setDebouncedText({ name: nameFilter, port: portFilter, domain: domainFilter }),
      250,
    )
    return () => window.clearTimeout(timer)
  }, [nameFilter, portFilter, domainFilter])

  // 有行处于「启动中」时短轮询刷新，直到全部转出该状态（替代 realtime）。
  const hasStarting = useMemo(() => rows.some((row) => row.status === 'starting'), [rows])
  useEffect(() => {
    if (!hasStarting) return
    const id = window.setInterval(() => {
      void refresh()
    }, STARTING_POLL_INTERVAL_MS)
    return () => window.clearInterval(id)
  }, [hasStarting, refresh])

  const providers = useMemo(() => {
    const set = new Set<string>()
    for (const row of rows) set.add(row.provider)
    return Array.from(set)
  }, [rows])

  const filteredRows = useMemo(() => {
    const name = debouncedText.name.trim().toLowerCase()
    const port = debouncedText.port.trim()
    const domain = debouncedText.domain.trim().toLowerCase()
    return rows.filter((row) => {
      if (activeProvider !== 'all' && row.provider !== activeProvider) return false
      if (statusFilter !== 'all' && row.status !== statusFilter) return false
      if (name && !displayName(row).toLowerCase().includes(name)) return false
      if (port && !String(row.port).includes(port)) return false
      if (domain) {
        const sub = (row.subdomain ?? '').toLowerCase()
        const url = (row.last_url ?? '').toLowerCase()
        if (!sub.includes(domain) && !url.includes(domain)) return false
      }
      return true
    })
  }, [rows, activeProvider, statusFilter, debouncedText])

  async function handleStart(row: IntranetTunnelRecord) {
    setBusyId(row.id)
    try {
      await startIntranetTunnel(row.id)
      pushToast(
        'success',
        t('localTools.intranetTunnel.startSuccess', { name: displayName(row) }),
      )
      await refresh()
    } catch (err) {
      pushToast(
        'error',
        err instanceof Error ? err.message : t('localTools.intranetTunnel.startFailedGeneric'),
      )
    } finally {
      setBusyId(null)
    }
  }

  async function handleStop(row: IntranetTunnelRecord) {
    setBusyId(row.id)
    try {
      await stopIntranetTunnel(row.id)
      pushToast(
        'success',
        t('localTools.intranetTunnel.stopSuccess', { name: displayName(row) }),
      )
      await refresh()
    } catch (err) {
      pushToast(
        'error',
        err instanceof Error ? err.message : t('localTools.intranetTunnel.stopFailedGeneric'),
      )
    } finally {
      setBusyId(null)
    }
  }

  async function handleConfirmDelete() {
    if (!pendingDelete) return
    setDeleting(true)
    try {
      await deleteIntranetTunnel(pendingDelete.id)
      pushToast(
        'success',
        t('localTools.intranetTunnel.deleteSuccess', { name: displayName(pendingDelete) }),
      )
      setPendingDelete(null)
      await refresh()
    } catch (err) {
      pushToast(
        'error',
        err instanceof Error ? err.message : t('localTools.intranetTunnel.deleteFailedGeneric'),
      )
    } finally {
      setDeleting(false)
    }
  }

  async function copyUrl(url: string) {
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(url)
        pushToast('success', t('localTools.intranetTunnel.urlCopied'))
      }
    } catch {
      // 剪贴板不可用时静默：用户仍可手动选中链接复制。
    }
  }

  return (
    <div className="space-y-3">
      <header className="flex flex-wrap items-center justify-between gap-2">
        <div className="space-y-1">
          <h3 className="text-sm font-semibold">{t('localTools.intranetTunnel.title')}</h3>
          <p className="text-xs text-muted-foreground">
            {t('localTools.intranetTunnel.description')}
          </p>
        </div>
        <div className="flex items-center gap-2">
          <Button
            type="button"
            variant="outline"
            className="h-8 gap-1.5 px-3 text-xs"
            onClick={() => void refresh()}
            disabled={loading}
            aria-label={t('localTools.intranetTunnel.refresh')}
            title={t('localTools.intranetTunnel.refresh')}
          >
            {loading ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <RefreshCw className="h-3.5 w-3.5" />
            )}
            {t('localTools.intranetTunnel.refresh')}
          </Button>
          <Button
            type="button"
            className="h-8 gap-1.5 px-3 text-xs"
            onClick={() => setEditing('create')}
          >
            <Plus className="h-3.5 w-3.5" />
            {t('localTools.intranetTunnel.create')}
          </Button>
        </div>
      </header>

      <TabsList>
        <TabsTrigger className="h-8 px-2.5 text-xs"
          type="button"
          active={activeProvider === 'all'}
          onClick={() => setActiveProvider('all')}
        >
          {t('localTools.intranetTunnel.filterTabAll')}
        </TabsTrigger>
        {providers.map((provider) => (
          <TabsTrigger className="h-8 px-2.5 text-xs"
            key={provider}
            type="button"
            active={activeProvider === provider}
            onClick={() => setActiveProvider(provider)}
          >
            {providerLabel(t, provider)}
          </TabsTrigger>
        ))}
      </TabsList>

      <div className="flex flex-wrap items-center gap-3">
        <Input
          value={nameFilter}
          onChange={(event) => setNameFilter(event.target.value)}
          placeholder={t('localTools.intranetTunnel.filterNamePlaceholder')}
          className="h-9 w-48"
        />
        <Input
          value={portFilter}
          onChange={(event) => setPortFilter(event.target.value)}
          placeholder={t('localTools.intranetTunnel.filterPortPlaceholder')}
          className="h-9 w-32"
        />
        <Input
          value={domainFilter}
          onChange={(event) => setDomainFilter(event.target.value)}
          placeholder={t('localTools.intranetTunnel.filterDomainPlaceholder')}
          className="h-9 w-64"
        />
        <select
          value={statusFilter}
          onChange={(event) =>
            setStatusFilter(event.target.value as 'all' | IntranetTunnelStatus)
          }
          className="flex h-9 rounded-md border border-input bg-background px-3 py-2 text-xs text-foreground ring-offset-background focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2"
        >
          <option value="all">{t('localTools.intranetTunnel.filterStatusAll')}</option>
          <option value="starting">{t('localTools.intranetTunnel.status.starting')}</option>
          <option value="running">{t('localTools.intranetTunnel.status.running')}</option>
          <option value="stopped">{t('localTools.intranetTunnel.status.stopped')}</option>
          <option value="error">{t('localTools.intranetTunnel.status.error')}</option>
        </select>
      </div>

      {filteredRows.length === 0 ? (
        <div className="flex items-center justify-center rounded-md border bg-card py-12">
          <p className="text-xs text-muted-foreground">
            {loadFailed
              ? t('localTools.intranetTunnel.loadFailed')
              : loading
                ? t('localTools.intranetTunnel.loading')
                : t('localTools.intranetTunnel.empty')}
          </p>
        </div>
      ) : (
        <div className="grid content-start gap-4 lg:grid-cols-2">
          {filteredRows.map((row, index) => (
            <IntranetTunnelCard
              key={row.id}
              row={row}
              index={index}
              busy={busyId === row.id}
              onStart={() => void handleStart(row)}
              onStop={() => void handleStop(row)}
              onDelete={() => setPendingDelete(row)}
              onCopyUrl={() => void copyUrl(row.last_url as string)}
              onEdit={row.source === 'manual' ? () => setEditing(row) : undefined}
              onJump={
                row.source !== 'manual' && row.target_id && onJumpToLinkedRecord
                  ? () => onJumpToLinkedRecord(row.source as 'action' | 'pm2', row.target_id as string)
                  : undefined
              }
            />
          ))}
        </div>
      )}

      {editing !== null && (
        <IntranetTunnelFormDialog
          record={editing === 'create' ? undefined : editing}
          onClose={() => setEditing(null)}
          onCreated={() => void refresh()}
        />
      )}

      <Dialog
        open={pendingDelete !== null}
        onClose={() => {
          if (deleting) return
          setPendingDelete(null)
        }}
        title={t('localTools.intranetTunnel.deleteConfirmTitle')}
        footer={
          <>
            <Button
              type="button"
              variant="outline"
              className="h-8 px-3 text-xs"
              onClick={() => setPendingDelete(null)}
              disabled={deleting}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="button"
              variant="destructive"
              className="h-8 px-3 text-xs"
              onClick={() => void handleConfirmDelete()}
              disabled={deleting}
            >
              {deleting ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : null}
              {t('localTools.intranetTunnel.deleteConfirmButton')}
            </Button>
          </>
        }
      >
        {pendingDelete && (
          <p className="text-xs">
            {t('localTools.intranetTunnel.deleteConfirmBody', { name: displayName(pendingDelete) })}
          </p>
        )}
      </Dialog>
    </div>
  )
}

/** 展示名：手动来源用用户填写的 name；action/pm2 来源留空时回退 target_id / binding_key。 */
function displayName(row: IntranetTunnelRecord): string {
  return row.name.trim() || row.target_id || row.binding_key
}

/**
 * `provider` 是后端的自由文本列（为未来新增实现方式预留），查不到对应 i18n
 * key 时直接展示原始值，保证新增 provider 时前端不用先改代码就能显示。
 */
function providerLabel(t: Translate, provider: string): string {
  const key = `localTools.intranetTunnel.provider.${provider}`
  const translated = t(key)
  return translated !== key ? translated : provider
}

/**
 * `source === 'action'` 的记录里，target_id 以 `term-grid:` 开头的其实是
 * TermGrid 关联的 action（与 `App.tsx::jumpToLinkedRecord` 的判定逻辑保持
 * 一致），需要单独展示为「TermGrid」而不是笼统的「快捷指令」。
 */
function isTermGridAction(row: IntranetTunnelRecord): boolean {
  return row.source === 'action' && (row.target_id ?? '').startsWith('term-grid:')
}

/**
 * 「快捷指令」「TermGrid」两个来源直接复用页面最顶部导航的多语言名称
 * （`app.actions` / `app.termGrid`），保证措辞和导航栏一致；「手动」「PM2」
 * 不对应顶部导航项，继续用本工具自己的 i18n key。
 */
function sourceLabel(t: Translate, row: IntranetTunnelRecord): string {
  if (row.source === 'action') {
    return isTermGridAction(row) ? t('app.termGrid') : t('app.actions')
  }
  if (row.source === 'manual') return t('localTools.intranetTunnel.source.manual')
  return t('localTools.intranetTunnel.source.pm2')
}

/** 状态 → Badge tone；四态覆盖 `IntranetTunnelStatus` 联合类型。 */
function tunnelStatusTone(status: IntranetTunnelStatus): 'running' | 'warning' | 'danger' | 'default' {
  if (status === 'running') return 'running'
  if (status === 'starting') return 'warning'
  if (status === 'error') return 'danger'
  return 'default'
}

/** 单条内网穿透记录的卡片：头部（来源/标题/自动启动/状态/删除）+ 元信息 + 启停按钮。 */
function IntranetTunnelCard({
  row,
  index,
  busy,
  onStart,
  onStop,
  onDelete,
  onCopyUrl,
  onEdit,
  onJump,
}: {
  row: IntranetTunnelRecord
  index: number
  busy: boolean
  onStart: () => void
  onStop: () => void
  onDelete: () => void
  onCopyUrl: () => void
  /** 只有 `source === 'manual'` 的记录才传（见调用处），控制「编辑」按钮是否渲染。 */
  onEdit?: () => void
  /** 只有 `source !== 'manual'` 且 `target_id` 非空时才传，控制标题旁「跳转」图标是否渲染。 */
  onJump?: () => void
}) {
  const { t } = useI18n()
  const canStart = row.status === 'stopped' || row.status === 'error'

  return (
    <Card className="flex min-w-0 flex-col gap-3">
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex flex-nowrap items-center gap-2">
            <Kbd className="shrink-0 border-border bg-muted/50 px-2 font-mono text-xs font-normal text-muted-foreground shadow-none">
              {index + 1}
            </Kbd>
            {row.auto_start && (
              <Badge
                className="shrink-0"
                tone="warning"
                title={t('autoStart.badgeTooltip')}
                aria-label={t('autoStart.badgeTooltip')}
              >
                {t('autoStart.badge')}
              </Badge>
            )}
            <Badge className="shrink-0" tone="default">
              {sourceLabel(t, row)}
            </Badge>
            <h3
              className="min-w-0 flex-1 truncate text-sm font-semibold"
              title={displayName(row)}
            >
              {displayName(row)}
            </h3>
            {onJump && (
              <button
                type="button"
                onClick={onJump}
                className="shrink-0 text-muted-foreground hover:text-foreground"
                aria-label={t('localTools.intranetTunnel.jumpToCard')}
                title={t('localTools.intranetTunnel.jumpToCard')}
              >
                <ArrowUpRight className="h-3.5 w-3.5" aria-hidden />
              </button>
            )}
          </div>
          <p className="mt-1 truncate text-xs text-muted-foreground">
            {providerLabel(t, row.provider)}
          </p>
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <Badge tone={tunnelStatusTone(row.status)} title={row.error ?? undefined}>
            {row.status === 'starting' && (
              <Loader2 className="mr-1 h-3 w-3 animate-spin" aria-hidden />
            )}
            {t(`localTools.intranetTunnel.status.${row.status}`)}
          </Badge>
          {onEdit && (
            <Button
              type="button"
              variant="ghost"
              className="h-6 w-6 px-0"
              onClick={onEdit}
              disabled={busy || !canStart}
              aria-label={t('localTools.intranetTunnel.edit')}
              title={
                canStart
                  ? t('localTools.intranetTunnel.edit')
                  : t('localTools.intranetTunnel.form.editDisabledHint')
              }
            >
              <Pencil className="h-3.5 w-3.5" />
            </Button>
          )}
          <Button
            type="button"
            variant="ghost"
            className="h-6 w-6 px-0 text-destructive hover:bg-destructive/10 hover:text-destructive"
            onClick={onDelete}
            disabled={busy}
            aria-label={t('localTools.intranetTunnel.delete')}
            title={t('localTools.intranetTunnel.delete')}
          >
            <Trash2 className="h-3.5 w-3.5" />
          </Button>
        </div>
      </div>

      <div className="grid gap-2 text-xs text-muted-foreground sm:grid-cols-2">
        <p className="truncate font-mono">
          {t('localTools.intranetTunnel.col.forward')}: {row.forward_host}:{row.port}
        </p>
        <p className="truncate font-mono">
          {t('localTools.intranetTunnel.col.subdomain')}:{' '}
          {row.subdomain || t('localTools.intranetTunnel.noSubdomain')}
        </p>
        <div className="flex min-w-0 items-center gap-1.5 sm:col-span-2">
          <span className="shrink-0">{t('localTools.intranetTunnel.col.publicUrl')}:</span>
          {row.last_url ? (
            <>
              <a
                href={row.last_url}
                target="_blank"
                rel="noreferrer"
                className="min-w-0 truncate font-mono text-primary hover:underline"
              >
                {row.last_url}
              </a>
              <ExternalLink
                className="h-3 w-3 shrink-0 text-muted-foreground"
                aria-hidden
              />
              <button
                type="button"
                onClick={onCopyUrl}
                className="shrink-0 text-muted-foreground hover:text-foreground"
                title={t('localTools.intranetTunnel.copyUrl')}
              >
                <Copy className="h-3.5 w-3.5" aria-hidden />
              </button>
            </>
          ) : (
            <span>{t('localTools.intranetTunnel.noUrl')}</span>
          )}
        </div>
      </div>

      <div className="flex items-center gap-2">
        {canStart ? (
          <Button className="h-8 px-2.5 text-xs" type="button" onClick={onStart} disabled={busy}>
            {busy ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Play className="h-3.5 w-3.5" />
            )}
            {t('localTools.intranetTunnel.start')}
          </Button>
        ) : (
          <Button className="h-8 px-2.5 text-xs" type="button" variant="outline" onClick={onStop} disabled={busy}>
            {busy ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Square className="h-3.5 w-3.5" />
            )}
            {t('localTools.intranetTunnel.stop')}
          </Button>
        )}
      </div>
    </Card>
  )
}
