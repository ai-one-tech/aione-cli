import type { ComponentProps } from 'react'
import { ModuleSearchInput } from '../../components/ModuleSearchInput'
import { useI18n } from '../../i18n'
import { ActionsPanel } from './ActionsPanel'

export function ActionsModulePage({
  searchQuery,
  onSearchChange,
  ...actionsPanelProps
}: {
  searchQuery: string
  onSearchChange: (value: string) => void
} & ComponentProps<typeof ActionsPanel>) {
  const { t } = useI18n()

  return (
    <section className="space-y-4">
      <ActionsPanel
        {...actionsPanelProps}
        searchInput={
          <ModuleSearchInput
            id="actions-search"
            value={searchQuery}
            onChange={onSearchChange}
            onClear={() => onSearchChange('')}
            placeholder={t('app.searchPlaceholder')}
          />
        }
      />
    </section>
  )
}