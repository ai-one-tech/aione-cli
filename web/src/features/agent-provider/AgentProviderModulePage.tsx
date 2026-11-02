// web/src/features/agent-provider/AgentProviderModulePage.tsx
import { useState } from 'react'
import { ProvidersPanel } from './ProvidersPanel'
import { AgentsPanel } from './AgentsPanel'
import { BackupsPanel } from './BackupsPanel'
import { cn } from '../../lib/utils'
import { useI18n } from '../../i18n'

type SubTab = 'agents' | 'providers' | 'backups'

export function AgentProviderModulePage() {
  const { t } = useI18n()
  const [tab, setTab] = useState<SubTab>('agents')
  const tabs: { id: SubTab; label: string }[] = [
    { id: 'agents', label: t('agentProvider.agents.title') },
    { id: 'providers', label: t('agentProvider.providers.title') },
    { id: 'backups', label: t('agentProvider.backups.title') },
  ]
  return (
    <section className="space-y-4">
      <div>
        <h2 className="text-lg font-semibold">{t('agentProvider.title')}</h2>
      </div>
      <div className="flex gap-1 border-b">
        {tabs.map((item) => {
          const active = tab === item.id
          return (
            <button
              key={item.id}
              type="button"
              onClick={() => setTab(item.id)}
              aria-current={active ? 'page' : undefined}
              className={cn(
                'relative rounded-t-md px-3 py-1.5 text-xs transition-colors',
                active
                  ? 'text-foreground font-medium'
                  : 'text-muted-foreground hover:text-foreground',
              )}
            >
              {item.label}
              {/* 选中态指示条 —— 只在 active 时渲染一根 primary 色横线,
                  覆盖在外层 border-b 上,这就是唯一的"选中线",不会双线。
                  非选中态直接不渲染,外层 border-b 自带的灰线作为 tab 容器底线。 */}
              {active && (
                <span
                  aria-hidden
                  className="absolute inset-x-2 bottom-0 h-0.5 rounded-full bg-primary translate-y-px"
                />
              )}
            </button>
          )
        })}
      </div>
      {tab === 'providers' && <ProvidersPanel />}
      {tab === 'agents' && <AgentsPanel />}
      {tab === 'backups' && <BackupsPanel />}
    </section>
  )
}
