import type { ComponentProps } from 'react'
import { ModuleSearchInput } from '../../components/ModuleSearchInput'
import { useI18n } from '../../i18n'
import { Pm2Panel } from './Pm2Panel'

export function Pm2ModulePage({
  searchQuery,
  onSearchChange,
  ...pm2PanelProps
}: {
  searchQuery: string
  onSearchChange: (value: string) => void
} & ComponentProps<typeof Pm2Panel>) {
  const { t } = useI18n()

  return (
    <section className="space-y-4">
      <Pm2Panel
        {...pm2PanelProps}
        searchInput={
          <ModuleSearchInput
            id="pm2-search"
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