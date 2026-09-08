import type { ComponentProps } from 'react'
import Plus from 'lucide-react/dist/esm/icons/plus'
import Unlink from 'lucide-react/dist/esm/icons/unlink'
import { Button } from '../../components/ui/button'
import { Card } from '../../components/ui/card'
import { ModuleSearchInput } from '../../components/ModuleSearchInput'
import { TabsList, TabsTrigger } from '../../components/ui/tabs'
import { useI18n } from '../../i18n'
import type { TermGridLink } from '../../types'
import type { ActionDefinition, ActionRun } from '../../types'
import { ActionsPanel } from '../actions/ActionsPanel'
import { AutoStartTrigger } from '../auto-start/AutoStartTrigger'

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
  ...actionsPanelProps
}: {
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
} & Omit<ComponentProps<typeof ActionsPanel>, 'title' | 'description' | 'headerAction'>) {
  const { t } = useI18n()
  const activeLink = links.find((link) => link.id === activeLinkId) ?? null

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
      </div>

      <ActionsPanel
        {...actionsPanelProps}
        searchPosition="before-tabs"
        hidePanelHeader
        headerSlot={
          <TabsList>
            {links.map((link) => (
              <TabsTrigger
                key={link.id}
                active={link.id === activeLinkId}
                onClick={() => onSelectLink(link.id)}
                title={link.path}
              >
                {link.name}
              </TabsTrigger>
            ))}
            <Button
              variant="outline"
              className="h-9 w-11 px-0"
              onClick={onOpenLink}
              aria-label={t('app.linkTermGrid')}
              title={t('app.linkTermGrid')}
            >
              <Plus className="h-4 w-4" />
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
            <div className="flex flex-wrap items-center justify-between gap-3 rounded-md border bg-card px-4 py-3">
              <div className="min-w-0 flex-1">
                <p className="truncate text-sm font-semibold">{activeLink.name}</p>
                <p className="truncate text-xs text-muted-foreground" title={activeLink.path}>
                  {activeLink.path}
                </p>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <AutoStartTrigger
                  scope={{ kind: 'term-grid', linkId: activeLink.id }}
                  actions={actionsPanelProps.actions as ActionDefinition[]}
                  termGridActions={actionsPanelProps.actions as ActionDefinition[]}
                  activeLink={activeLink}
                  termGridLinks={links}
                  runs={runs ?? []}
                  onSaved={onAutoStartSaved}
                />
                <Button variant="destructive" onClick={() => onUnlinkLink(activeLink)}>
                  <Unlink className="h-4 w-4" />
                  {t('app.unlink')}
                </Button>
              </div>
            </div>
          ) : null
        }
      />
    </section>
  )
}
