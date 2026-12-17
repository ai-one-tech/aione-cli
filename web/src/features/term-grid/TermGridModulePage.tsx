import { useEffect, useRef, useState, type ComponentProps } from 'react'
import Plus from 'lucide-react/dist/esm/icons/plus'
import RefreshCw from 'lucide-react/dist/esm/icons/refresh-cw'
import Unlink from 'lucide-react/dist/esm/icons/unlink'
import Code2 from 'lucide-react/dist/esm/icons/code-2'
import Puzzle from 'lucide-react/dist/esm/icons/puzzle'
import Blocks from 'lucide-react/dist/esm/icons/blocks'
import ChevronDown from 'lucide-react/dist/esm/icons/chevron-down'
import { Button } from '../../components/ui/button'
import { Card } from '../../components/ui/card'
import { ModuleSearchInput } from '../../components/ModuleSearchInput'
import { TabsList, TabsTrigger } from '../../components/ui/tabs'
import { useI18n } from '../../i18n'
import { pushToast } from '../../lib/toast'
import { cn } from '../../lib/utils'
import type { TermGridLink } from '../../types'
import type { ActionDefinition, ActionRun } from '../../types'
import { ActionsPanel } from '../actions/ActionsPanel'
import { AutoStartTrigger } from '../auto-start/AutoStartTrigger'
import { refreshGitRepos } from '../git/api'
import { useGitRealtime } from '../git/gitStore'
import { useTermGridEditing } from './useTermGridEditing'

const GIT_REFRESH_INTERVAL_MS = 30_000

const PLUGIN_LINKS = [
  {
    key: 'vscode',
    labelKey: 'termGrid.pluginVscode',
    href: 'https://marketplace.visualstudio.com/items?itemName=AiOne.termgrid-aione',
    icon: Code2,
  },
  {
    key: 'open-vsx',
    labelKey: 'termGrid.pluginOpenVsx',
    href: 'https://open-vsx.org/extension/AiOneTech/termgrid-aione',
    icon: Puzzle,
  },
  {
    key: 'jetbrains',
    labelKey: 'termGrid.pluginJetbrains',
    href: 'https://plugins.jetbrains.com/plugin/31980-termgrid-aione',
    icon: Blocks,
  },
] as const

function TermGridPluginMenu() {
  const { t } = useI18n()
  const [open, setOpen] = useState(false)

  useEffect(() => {
    if (!open) return undefined
    const onDocClick = (event: MouseEvent) => {
      const target = event.target
      if (!(target instanceof Element)) return
      if (target.closest('[data-term-grid-plugin-menu]')) return
      setOpen(false)
    }
    document.addEventListener('mousedown', onDocClick)
    return () => document.removeEventListener('mousedown', onDocClick)
  }, [open])

  return (
    <div className="relative">
      <Button
        type="button"
        variant="outline"
        className="h-8 px-2.5 text-xs"
        onClick={() => setOpen((value) => !value)}
        aria-label={t('termGrid.pluginEntry')}
        title={t('termGrid.pluginEntry')}
        data-term-grid-plugin-menu
      >
        {t('termGrid.pluginEntry')}
        <ChevronDown className="h-3 w-3" />
      </Button>
      {open && (
        <div
          role="menu"
          data-term-grid-plugin-menu
          className="absolute right-0 z-30 mt-1 w-56 rounded-md border bg-popover p-1 text-popover-foreground shadow-md"
        >
          {PLUGIN_LINKS.map(({ key, labelKey, href, icon: Icon }) => (
            <a
              key={key}
              href={href}
              target="_blank"
              rel="noreferrer"
              title={href}
              className="flex items-center gap-2 rounded-sm px-2 py-1.5 text-sm text-popover-foreground hover:bg-accent hover:text-accent-foreground"
              onClick={() => setOpen(false)}
            >
              <Icon className="h-4 w-4 shrink-0" />
              <span className="truncate">{t(labelKey)}</span>
            </a>
          ))}
        </div>
      )}
    </div>
  )
}

export function TermGridModulePage({
  links,
  activeLinkId,
  onSelectLink,
  onOpenLink,
  onUnlinkLink,
  searchQuery,
  onSearchChange,
  runs,
  onAutoStartSaved,
  onRefresh,
  ...actionsPanelProps
}: {
  /** 重新读取 .term-grid 配置文件，检查是否有变化。 */
  onRefresh?: () => void
  links: TermGridLink[]
  activeLinkId: string | null
  onSelectLink: (id: string) => void
  onOpenLink: () => void
  onUnlinkLink: (link: TermGridLink) => void
  searchQuery: string
  onSearchChange: (value: string) => void
  /** Full run list, used by the auto-start dialog to skip already-running cells. */
  runs?: ActionRun[]
  /** 自启动配置保存后的回调，用于刷新卡片列表的自启动状态。 */
  onAutoStartSaved?: (next: {
    entries: { target_kind: 'action' | 'term_grid'; target_id: string; enabled: boolean }[]
    runNowIds: string[]
  }) => void
} & Omit<
  ComponentProps<typeof ActionsPanel>,
  'title' | 'description' | 'headerAction' | 'readOnly' | 'onEditAction' | 'onDeleteAction' | 'deleteLabel'
>) {
  const { t } = useI18n()
  const activeLink = links.find((link) => link.id === activeLinkId) ?? null
  const editing = useTermGridEditing(activeLink, actionsPanelProps.latestRun, {
    selectedGroups: actionsPanelProps.selectedGroups,
    hasStatusFilter: actionsPanelProps.selectedStatuses.length > 0,
    hasSearch: searchQuery.trim() !== '',
  })

  // Git 仓库池：保持与后端同步；进入页面 / 切换 link 时对每个唯一仓库触发一次
  // 异步刷新（后端按 repo 去重 + 节流，结果经 realtime 推送）。
  useGitRealtime(links.length > 0)
  const [reloading, setReloading] = useState(false)
  const reloadTimer = useRef<number | null>(null)
  useEffect(
    () => () => {
      if (reloadTimer.current !== null) window.clearTimeout(reloadTimer.current)
    },
    [],
  )
  // 重载：重读 .term-grid 配置，并强制刷新所有仓库的 git 状态（忽略 fetch 节流）。
  // 给出 loading 与完成提示；最短停留 600ms，避免瞬间完成时看不出发生了刷新。
  function handleReload() {
    if (reloading) return
    setReloading(true)
    onRefresh?.()
    void refreshGitRepos({ force: true }).catch(() => undefined)
    reloadTimer.current = window.setTimeout(() => {
      setReloading(false)
      pushToast('success', t('termGrid.reloaded'), 1800)
    }, 600)
  }
  useEffect(() => {
    if (links.length === 0) return
    void refreshGitRepos().catch(() => undefined)
  }, [activeLinkId, links.length])
  // 定时批量刷新所有仓库的 git 状态；页面不可见时跳过。
  useEffect(() => {
    if (links.length === 0) return
    const timer = window.setInterval(() => {
      if (document.visibilityState !== 'visible') return
      void refreshGitRepos().catch(() => undefined)
    }, GIT_REFRESH_INTERVAL_MS)
    return () => window.clearInterval(timer)
  }, [links.length])

  if (links.length === 0) {
    return (
      <section className="space-y-4">
        <Card>
          <div className="space-y-3">
            <p className="text-sm text-muted-foreground">{t('termGrid.emptyState')}</p>
            <Button onClick={onOpenLink}>
              <Plus className="h-4 w-4" />
              {t('app.linkTermGrid')}
            </Button>
          </div>
        </Card>
      </section>
    )
  }

  return (
    <section className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="text-lg font-semibold">{t('termGrid.pageTitle')}</h2>
          <p className="text-xs text-muted-foreground">{t('termGrid.pageDescription')}</p>
        </div>
        <TermGridPluginMenu />
      </div>

      <ActionsPanel
        {...actionsPanelProps}
        onEditAction={editing.onEditAction}
        onDeleteAction={editing.onClearAction}
        deleteLabel={t('termGrid.cell.clear')}
        trailingCards={editing.emptySlotCards}
        accentColorOf={editing.accentColorOf}
        searchPosition="before-tabs"
        hidePanelHeader
        headerSlot={
          <TabsList className="sticky top-[var(--app-header-h,0px)] z-10 -mx-1 bg-background px-1 py-2">
            {links.map((link) => (
              <TabsTrigger
                key={link.id}
                className="h-8 px-2.5 text-xs"
                active={link.id === activeLinkId}
                onClick={() => onSelectLink(link.id)}
                title={link.path}
              >
                {link.name}
              </TabsTrigger>
            ))}
            <Button
              variant="outline"
              className="h-8 w-9 px-0"
              onClick={onOpenLink}
              aria-label={t('app.linkTermGrid')}
              title={t('app.linkTermGrid')}
            >
              <Plus className="h-3.5 w-3.5" />
            </Button>
          </TabsList>
        }
        searchInput={
          <ModuleSearchInput
            id="term-grid-search"
            value={searchQuery}
            onChange={onSearchChange}
            onClear={() => onSearchChange('')}
            placeholder={t('app.searchPlaceholder')}
          />
        }
        beforeGroups={
          activeLink ? (
            <div className="space-y-2">
              <div className="flex flex-wrap items-center justify-between gap-3 rounded-md border bg-card px-3 py-2">
                <div className="min-w-0 flex-1">
                  <p className="truncate text-xs font-semibold">{activeLink.name}</p>
                  <p className="truncate text-xs text-muted-foreground" title={activeLink.path}>
                    {activeLink.path}
                  </p>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  {onRefresh && (
                    <Button
                      variant="outline"
                      className="h-8 px-2.5 text-xs"
                      onClick={handleReload}
                      disabled={reloading}
                      aria-label={t('termGrid.refreshConfig')}
                      title={t('termGrid.refreshConfig')}
                    >
                      <RefreshCw className={cn('h-3.5 w-3.5', reloading && 'animate-spin')} />
                      {reloading ? t('termGrid.reloading') : t('termGrid.reload')}
                    </Button>
                  )}
                  <AutoStartTrigger
                    scope={{ kind: 'term-grid', linkId: activeLink.id }}
                    actions={actionsPanelProps.actions as ActionDefinition[]}
                    termGridActions={actionsPanelProps.actions as ActionDefinition[]}
                    activeLink={activeLink}
                    termGridLinks={links}
                    runs={runs ?? []}
                    onSaved={onAutoStartSaved}
                  />
                  <Button variant="destructive" className="h-8 px-2.5 text-xs" onClick={() => onUnlinkLink(activeLink)}>
                    <Unlink className="h-3.5 w-3.5" />
                    {t('app.unlink')}
                  </Button>
                </div>
              </div>
              {editing.groupsPanel}
            </div>
          ) : null
        }
      />
      {editing.dialogs}
    </section>
  )
}
