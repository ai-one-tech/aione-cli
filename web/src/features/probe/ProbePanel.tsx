import { type ReactNode, useEffect, useMemo, useRef } from 'react'
import ArrowDown from 'lucide-react/dist/esm/icons/arrow-down'
import ArrowUp from 'lucide-react/dist/esm/icons/arrow-up'
import FilterX from 'lucide-react/dist/esm/icons/filter-x'
import { Button } from '../../components/ui/button'
import { Card } from '../../components/ui/card'
import { Checkbox } from '../../components/ui/checkbox'
import type { ProbeEvent } from '../../types'
import { ProbeEventCard } from './ProbeEventCard'
import { useI18n } from '../../i18n'

export type ProbeSortOrder = 'newest' | 'oldest'

function FilterGroup({
  title,
  values,
  selected,
  onToggle,
  onClear,
  clearLabel,
}: {
  title: string
  values: string[]
  selected: string[]
  onToggle: (value: string) => void
  onClear: () => void
  clearLabel: string
}) {
  const clearActive = selected.length > 0
  return (
    <div className="space-y-2">
      <div className="flex h-7 items-center justify-between gap-3">
        <h3 className="text-xs font-medium">{title}</h3>
        <Button
          variant="ghost"
          className={clearActive ? 'h-7 w-7 px-0 text-muted-foreground hover:text-foreground' : 'invisible h-7 w-7 px-0'}
          onClick={onClear}
          disabled={!clearActive}
          aria-label={clearLabel}
          title={clearLabel}
        >
          <FilterX className="h-3.5 w-3.5" />
        </Button>
      </div>
      <div className="flex flex-wrap gap-2">
        {values.map((value) => (
          <label
            key={value}
            className="inline-flex h-8 cursor-pointer items-center gap-2 rounded-md border bg-card px-3 text-xs transition-colors hover:bg-accent hover:text-accent-foreground"
          >
            <Checkbox checked={selected.includes(value)} onChange={() => onToggle(value)} />
            <span className="max-w-[16rem] truncate">{value}</span>
          </label>
        ))}
      </div>
    </div>
  )
}

export function ProbePanel({
  visibleEvents,
  apps,
  levels,
  selectedApps,
  selectedLevels,
  sortOrder,
  loadFailed,
  hasMore,
  loadingMore,
  onLoadMore,
  onToggleApp,
  onClearApps,
  onToggleLevel,
  onClearLevels,
  onToggleSortOrder,
  onOpenDetail,
  searchInput,
}: {
  visibleEvents: ProbeEvent[]
  apps: string[]
  levels: string[]
  selectedApps: string[]
  selectedLevels: string[]
  sortOrder: ProbeSortOrder
  loadFailed: boolean
  hasMore: boolean
  loadingMore: boolean
  onLoadMore: () => void
  onToggleApp: (value: string) => void
  onClearApps: () => void
  onToggleLevel: (value: string) => void
  onClearLevels: () => void
  onToggleSortOrder: () => void
  onOpenDetail: (event: ProbeEvent) => void
  searchInput?: ReactNode
}) {
  const { t } = useI18n()

  // IntersectionObserver-based auto-load: when the sentinel near the bottom
  // becomes visible, ask the parent to fetch the next page. We avoid firing
  // while a load is already in flight (parent guards too) and stop observing
  // once the parent signals there's nothing more.
  const loadMoreSentinelRef = useRef<HTMLDivElement | null>(null)
  useEffect(() => {
    if (!hasMore) return
    const node = loadMoreSentinelRef.current
    if (!node) return
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.isIntersecting) {
            onLoadMore()
          }
        }
      },
      { rootMargin: '200px 0px' },
    )
    observer.observe(node)
    return () => observer.disconnect()
  }, [hasMore, onLoadMore, visibleEvents.length])

  const sortedEvents = useMemo(() => {
    const copy = [...visibleEvents]
    copy.sort((a, b) => {
      const diff = new Date(a.created_at).getTime() - new Date(b.created_at).getTime()
      return sortOrder === 'newest' ? -diff : diff
    })
    return copy
  }, [visibleEvents, sortOrder])

  const sortLabel = sortOrder === 'newest' ? t('probe.sort.newestFirst') : t('probe.sort.oldestFirst')
  const SortIcon = sortOrder === 'newest' ? ArrowDown : ArrowUp

  return (
    <section className="space-y-4 pb-5">
      {searchInput}

      <section className="grid gap-4 lg:grid-cols-2">
        <FilterGroup
          title={t('probe.apps')}
          values={apps}
          selected={selectedApps}
          onToggle={onToggleApp}
          onClear={onClearApps}
          clearLabel={t('probe.clearAppFilter')}
        />
        <FilterGroup
          title={t('probe.levels')}
          values={levels}
          selected={selectedLevels}
          onToggle={onToggleLevel}
          onClear={onClearLevels}
          clearLabel={t('probe.clearLevelFilter')}
        />
      </section>

      <div className="flex items-center justify-between gap-3">
        <p className="text-xs text-muted-foreground">
          {t('probe.eventCount', { count: sortedEvents.length })}
        </p>
        <Button
          variant="outline"
          className="h-8 px-3 text-xs"
          onClick={onToggleSortOrder}
          aria-label={sortLabel}
          title={sortLabel}
        >
          <SortIcon className="h-3.5 w-3.5" />
          {sortLabel}
        </Button>
      </div>

      <section className="flex flex-col gap-3">
        {sortedEvents.map((event) => (
          <ProbeEventCard key={event.id} event={event} onOpenDetail={onOpenDetail} />
        ))}
        {!sortedEvents.length && (
          <Card>
            <p className="text-xs text-muted-foreground">{t('probe.noMatches')}</p>
          </Card>
        )}
      </section>

      {/* Infinite-scroll sentinel. The IntersectionObserver above watches this
          node; placing it just under the list means we start prefetching the
          next page ~200px before the user reaches the very bottom. */}
      <div ref={loadMoreSentinelRef} aria-hidden="true" />

      <div className="flex flex-col items-center gap-2 pt-1">
        {loadingMore && (
          <p className="text-xs text-muted-foreground">{t('probe.loadingMore')}</p>
        )}
        {!loadingMore && hasMore && (
          <Button
            type="button"
            variant="ghost"
            className="h-8 px-3 text-xs"
            onClick={onLoadMore}
          >
            {t('probe.loadMore')}
          </Button>
        )}
        {!loadingMore && !hasMore && sortedEvents.length > 0 && (
          <p className="text-xs text-muted-foreground">{t('probe.noMore')}</p>
        )}
      </div>

      {loadFailed && (
        <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">
          {t('probe.loadFailed')}
        </div>
      )}
    </section>
  )
}
