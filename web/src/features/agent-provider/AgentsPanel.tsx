// web/src/features/agent-provider/AgentsPanel.tsx
import { useState } from 'react'
import {
  useAgents,
  useAgentConfigs,
  useInstallAgent,
  useRefreshAgents,
  useUpgradeAgent,
} from './hooks/useAgents'
import { AgentConfigEditor } from './AgentConfigEditor'
import { AgentMappingsEditor } from './AgentMappingsEditor'
import { AgentBindingCard } from './AgentBindingCard'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'

export function AgentsPanel() {
  const { t } = useI18n()
  const { data: agents = [] } = useAgents()
  const refreshMut = useRefreshAgents()
  const installMut = useInstallAgent()
  const upgradeMut = useUpgradeAgent()
  const [activeId, setActiveId] = useState<string | null>(null)
  const { data: configs = [] } = useAgentConfigs(activeId)

  return (
    <section className="space-y-3">
      <div className="flex items-center justify-between">
        <h2 className="text-lg font-semibold">{t('agentProvider.agents.title')}</h2>
        <Button onClick={() => refreshMut.mutate()} disabled={refreshMut.isPending}>
          {t('agentProvider.agents.refresh')}
        </Button>
      </div>
      {agents.length === 0 && (
        <p className="text-sm text-muted-foreground">{t('agentProvider.common.empty')}</p>
      )}
      <ul className="space-y-2">
        {agents.map((a) => (
          <li
            key={a.id}
            className={`cursor-pointer rounded-md border p-3 ${activeId === a.id ? 'border-primary' : ''}`}
            onClick={() => setActiveId(a.id)}
          >
            <div className="flex items-start justify-between">
              <div>
                <div className="font-medium">{a.display_name}</div>
                <div className="text-xs text-muted-foreground">
                  {a.binary_name} · {a.kind}
                  {a.installed_version
                    ? ` · ${t('agentProvider.agents.installed')}: ${a.installed_version}`
                    : ` · ${t('agentProvider.agents.notInstalled')}`}
                </div>
              </div>
              {a.kind === 'builtin' && (
                <div className="flex gap-2">
                  {!a.installed_version && (
                    <Button
                      onClick={(e) => {
                        e.stopPropagation()
                        installMut.mutate(a.id)
                      }}
                      disabled={installMut.isPending}
                    >
                      {t('agentProvider.agents.install')}
                    </Button>
                  )}
                  {a.installed_version && (
                    <Button
                      variant="ghost"
                      onClick={(e) => {
                        e.stopPropagation()
                        upgradeMut.mutate(a.id)
                      }}
                      disabled={upgradeMut.isPending}
                    >
                      {t('agentProvider.agents.upgrade')}
                    </Button>
                  )}
                </div>
              )}
            </div>
          </li>
        ))}
      </ul>
      {activeId && (
        <div className="space-y-4 rounded-md border p-3">
          <h3 className="text-base font-semibold">{t('agentProvider.agents.configs')}</h3>
          <AgentConfigEditor agentId={activeId} configs={configs} />
          <h3 className="text-base font-semibold">{t('agentProvider.agents.mappings')}</h3>
          <AgentMappingsEditor agentId={activeId} />
          <AgentBindingCard agentId={activeId} />
        </div>
      )}
    </section>
  )
}
