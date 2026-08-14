import type { ReactNode } from 'react'
import FilterX from 'lucide-react/dist/esm/icons/filter-x'
import { Button } from '../../components/ui/button'
import { Card } from '../../components/ui/card'
import { Checkbox } from '../../components/ui/checkbox'
import type { ProbeEvent } from '../../types'
import { ProbeEventCard } from './ProbeEventCard'
import { useI18n } from '../../i18n'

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
        <h3 className="text-sm font-medium">{title}</h3>
        <Button
          variant="ghost"
          className={clearActive ? 'h-7 w-7 px-0 text-muted-foreground hover:text-foreground' : 'invisible h-7 w-7 px-0'}
          onClick={onClear}
          disabled={!clearActive}
          aria-label={clearLabel}
          title={clearLabel}
        >
          <FilterX className="h-4 w-4" />
        </Button>
      </div>
      <div className="flex flex-wrap gap-2">
        {values.map((value) => (
          <label
            key={value}
            className="inline-flex h-9 cursor-pointer items-center gap-2 rounded-md border bg-card px-3 text-sm transition-colors hover:bg-accent hover:text-accent-foreground"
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
  loadFailed,
  onToggleApp,
  onClearApps,
  onToggleLevel,
  onClearLevels,
  onOpenDetail,
  searchInput,
}: {
  visibleEvents: ProbeEvent[]
  apps: string[]
  levels: string[]
  selectedApps: string[]
  selectedLevels: string[]
  loadFailed: boolean
  onToggleApp: (value: string) => void
  onClearApps: () => void
  onToggleLevel: (value: string) => void
  onClearLevels: () => void
  onOpenDetail: (event: ProbeEvent) => void
  searchInput?: ReactNode
}) {
  const { t } = useI18n()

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

      <section className="grid content-start gap-4 lg:grid-cols-2">
        {visibleEvents.map((event) => (
          <ProbeEventCard key={event.id} event={event} onOpenDetail={onOpenDetail} />
        ))}
        {!visibleEvents.length && (
          <Card className="lg:col-span-2">
            <p className="text-sm text-muted-foreground">{t('probe.noMatches')}</p>
          </Card>
        )}
      </section>
      {loadFailed && (
        <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">
          {t('probe.loadFailed')}
        </div>
      )}
    </section>
  )
}
