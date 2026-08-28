// web/src/features/agent-provider/AgentProviderModulePage.tsx
import { useState } from 'react'
import { ProvidersPanel } from './ProvidersPanel'
import { AgentsPanel } from './AgentsPanel'
import { BackupsPanel } from './BackupsPanel'
import { cn } from '../../lib/utils'
import { useI18n } from '../../i18n'

type SubTab = 'providers' | 'agents' | 'backups'

export function AgentProviderModulePage() {
  const { t } = useI18n()
  const [tab, setTab] = useState<SubTab>('providers')
  const tabs: { id: SubTab; label: string }[] = [
    { id: 'providers', label: t('agentProvider.providers.title') },
    { id: 'agents', label: t('agentProvider.agents.title') },
    { id: 'backups', label: t('agentProvider.backups.title') },
  ]
  return (
    <section className="space-y-4">
      <div>
        <h2 className="text-lg font-semibold">{t('agentProvider.title')}</h2>
      </div>
      <div className="flex gap-2 border-b">
        {tabs.map((item) => (
          <button
            key={item.id}
            type="button"
            onClick={() => setTab(item.id)}
            className={cn(
              'rounded-t-md px-3 py-1 text-sm transition-colors',
              tab === item.id
                ? 'bg-background text-foreground shadow-sm'
                : 'text-muted-foreground',
            )}
          >
            {item.label}
          </button>
        ))}
      </div>
      {tab === 'providers' && <ProvidersPanel />}
      {tab === 'agents' && <AgentsPanel />}
      {tab === 'backups' && <BackupsPanel />}
    </section>
  )
}
