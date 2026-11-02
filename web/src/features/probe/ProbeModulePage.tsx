import { useEffect, useState, type ComponentProps } from 'react'
import PlugZap from 'lucide-react/dist/esm/icons/plug-zap'
import { Button } from '../../components/ui/button'
import { ModuleSearchInput } from '../../components/ModuleSearchInput'
import { useI18n } from '../../i18n'
import { cn } from '../../lib/utils'
import type { ProbeSubPage } from '../../lib/navigation'
import { LocalToolsPanel } from '../local-tools/LocalToolsPanel'
import { ProbePanel, type ProbeSortOrder } from './ProbePanel'

type ToolSubPage = ProbeSubPage | 'network' | 'storage' | 'system' | 'local-tools'

const probeActiveSubPageStorageKey = 'aione-cli-probe-active-sub-page'
// Only sub-pages that are actually selectable today are persisted, so that
// a stale value pointing at a disabled placeholder ('network' / 'storage' /
// 'system') doesn't lock the user out of the page after a future enable/disable
// change.
const enabledProbeSubPages: ReadonlySet<ToolSubPage> = new Set(['console-logs', 'local-tools'])

function savedProbeActiveSubPage(): ToolSubPage {
  if (typeof window === 'undefined') return 'console-logs'
  const saved = window.localStorage.getItem(probeActiveSubPageStorageKey)
  if (saved && enabledProbeSubPages.has(saved as ToolSubPage)) {
    return saved as ToolSubPage
  }
  return 'console-logs'
}

export function ProbeModulePage({
  searchQuery,
  onSearchChange,
  onOpenIntegrate,
  onJumpToLinkedRecord,
  ...probePanelProps
}: {
  searchQuery: string
  onSearchChange: (value: string) => void
  onOpenIntegrate: () => void
  /** 透传给「本地工具 → 内网穿透」，点击自动创建记录标题旁的跳转图标时触发。 */
  onJumpToLinkedRecord?: (source: 'action' | 'pm2', targetId: string) => void
} & Omit<ComponentProps<typeof ProbePanel>, 'sortOrder' | 'onToggleSortOrder'>) {
  const { t } = useI18n()
  const [activeSubPage, setActiveSubPage] = useState<ToolSubPage>(savedProbeActiveSubPage)
  const [sortOrder, setSortOrder] = useState<ProbeSortOrder>('newest')

  useEffect(() => {
    if (typeof window === 'undefined') return
    window.localStorage.setItem(probeActiveSubPageStorageKey, activeSubPage)
  }, [activeSubPage])

  const searchInput = (
    <ModuleSearchInput
      id="probe-search"
      value={searchQuery}
      onChange={onSearchChange}
      onClear={() => onSearchChange('')}
      placeholder={t('probe.searchPlaceholder')}
    />
  )

  const subPages: { id: ToolSubPage; label: string; disabled: boolean }[] = [
    { id: 'console-logs', label: t('probe.subMenu.debugLogs'), disabled: false },
    { id: 'local-tools', label: t('probe.subMenu.localTools'), disabled: false },
    { id: 'network', label: t('probe.subMenu.network'), disabled: true },
    { id: 'storage', label: t('probe.subMenu.storage'), disabled: true },
    { id: 'system', label: t('probe.subMenu.systemInfo'), disabled: true },
  ]

  function toggleSortOrder() {
    setSortOrder((current) => (current === 'newest' ? 'oldest' : 'newest'))
  }

  return (
    <section className="space-y-4">
      {/* 标题与描述 - 提到二级菜单按钮上方，接入按钮在右方 */}
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="space-y-1">
          <h2 className="text-lg font-semibold">{t('probe.title')}</h2>
          <p className="text-xs text-muted-foreground">{t('probe.description')}</p>
        </div>
        <Button className="h-8 px-2.5 text-xs"
          type="button"
          onClick={onOpenIntegrate}
          aria-label={t('app.toolsIntegrateHint')}
          title={t('app.toolsIntegrateHint')}
        >
          <PlugZap className="h-3.5 w-3.5" />
          {t('app.toolsIntegrate')}
        </Button>
      </div>

      {/* 二级菜单按钮 - 替换原来的搜索框位置 */}
      <div className="flex flex-wrap items-center gap-2">
        {subPages.map((page) => (
          <button
            key={page.id}
            type="button"
            disabled={page.disabled}
            className={cn(
              'rounded-md border px-4 py-2 text-xs font-medium transition-colors',
              activeSubPage === page.id && !page.disabled
                ? 'border-primary bg-primary text-primary-foreground'
                : page.disabled
                  ? 'border-muted bg-muted/30 text-muted-foreground cursor-not-allowed opacity-50'
                  : 'border-border bg-card text-foreground hover:bg-accent hover:text-accent-foreground',
            )}
            onClick={() => !page.disabled && setActiveSubPage(page.id)}
            title={page.disabled ? t('probe.subMenu.comingSoon') : page.label}
          >
            {page.label}
          </button>
        ))}
      </div>

      {/* 子页面内容 */}
      {activeSubPage === 'console-logs' && (
        <ProbePanel
          {...probePanelProps}
          searchInput={searchInput}
          sortOrder={sortOrder}
          onToggleSortOrder={toggleSortOrder}
        />
      )}

      {activeSubPage === 'local-tools' && (
        <LocalToolsPanel onJumpToLinkedRecord={onJumpToLinkedRecord} />
      )}

      {activeSubPage === 'network' && (
        <div className="flex items-center justify-center py-12">
          <p className="text-xs text-muted-foreground">{t('probe.subMenu.comingSoon')}</p>
        </div>
      )}

      {activeSubPage === 'storage' && (
        <div className="flex items-center justify-center py-12">
          <p className="text-xs text-muted-foreground">{t('probe.subMenu.comingSoon')}</p>
        </div>
      )}

      {activeSubPage === 'system' && (
        <div className="flex items-center justify-center py-12">
          <p className="text-xs text-muted-foreground">{t('probe.subMenu.comingSoon')}</p>
        </div>
      )}
    </section>
  )
}
