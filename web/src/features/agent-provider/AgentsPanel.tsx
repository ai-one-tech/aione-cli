// web/src/features/agent-provider/AgentsPanel.tsx
import { useEffect, useState } from 'react'
import {
  useAgents,
  useAgentConfigs,
  useInstallAgent,
  useInstallations,
  useRefreshAgents,
  useUpgradeAgent,
} from './hooks/useAgents'
import { AgentConfigEditor } from './AgentConfigEditor'
import { AgentMappingsEditor } from './AgentMappingsEditor'
import { AgentSettingsDialog } from './AgentSettingsDialog'
import { InstallationDialog } from './InstallationDialog'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'
import type { Agent, Installation } from './types'

export function AgentsPanel() {
  const { t } = useI18n()
  const { data: agents = [] } = useAgents()
  const refreshMut = useRefreshAgents()
  const installMut = useInstallAgent()
  const upgradeMut = useUpgradeAgent()
  const [activeId, setActiveId] = useState<string | null>(null)
  const { data: configs = [] } = useAgentConfigs(activeId)
  const [openInstall, setOpenInstall] = useState<{ agent: Agent; installation: Installation } | null>(null)
  const [settingsFor, setSettingsFor] = useState<string | null>(null)

  // 当 install/upgrade mutation 成功时，弹出对应 dialog。
  const lastInstallationId = installMut.data?.id ?? upgradeMut.data?.id
  useEffect(() => {
    if (!lastInstallationId) return
    setOpenInstall((prev) => {
      if (prev?.installation.id === lastInstallationId) return prev
      const inst = installMut.data?.id === lastInstallationId ? installMut.data : upgradeMut.data
      const agentId =
        installMut.data?.id === lastInstallationId ? installMut.variables : upgradeMut.variables
      const agent = agents.find((a) => a.id === agentId)
      if (!inst || !agent) return prev
      return { agent, installation: inst }
    })
  }, [
    lastInstallationId,
    installMut.data,
    upgradeMut.data,
    installMut.variables,
    upgradeMut.variables,
    agents,
  ])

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
          <AgentRow
            key={a.id}
            agent={a}
            active={activeId === a.id}
            installPending={installMut.isPending}
            upgradePending={upgradeMut.isPending}
            onSelect={() => setActiveId(a.id)}
            onInstallClick={() => installMut.mutate(a.id)}
            onUpgradeClick={() => upgradeMut.mutate(a.id)}
            onOpenRunningInstall={(installation) => setOpenInstall({ agent: a, installation })}
            onSettingsClick={() => setSettingsFor(a.id)}
          />
        ))}
      </ul>
      {activeId && (
        <div className="space-y-4 rounded-md border p-3">
          <h3 className="text-base font-semibold">{t('agentProvider.agents.configs')}</h3>
          <AgentConfigEditor agentId={activeId} configs={configs} />
          <h3 className="text-base font-semibold">{t('agentProvider.agents.mappings')}</h3>
          <AgentMappingsEditor agentId={activeId} />
        </div>
      )}

      <InstallationDialog
        open={openInstall !== null}
        agent={openInstall?.agent ?? null}
        installation={openInstall?.installation ?? null}
        onClose={() => setOpenInstall(null)}
      />
      <AgentSettingsDialog
        open={settingsFor !== null}
        agentId={settingsFor}
        agent={agents.find((a) => a.id === settingsFor) ?? null}
        onClose={() => setSettingsFor(null)}
      />
    </section>
  )
}

function AgentRow({
  agent: a,
  active,
  installPending,
  upgradePending,
  onSelect,
  onInstallClick,
  onUpgradeClick,
  onOpenRunningInstall,
  onSettingsClick,
}: {
  agent: Agent
  active: boolean
  installPending: boolean
  upgradePending: boolean
  onSelect: () => void
  onInstallClick: () => void
  onUpgradeClick: () => void
  onOpenRunningInstall: (installation: Installation) => void
  onSettingsClick: () => void
}) {
  const { t } = useI18n()
  const { data: installations = [] } = useInstallations(a.kind === 'builtin' ? a.id : null)
  const activeInstallation = installations.find((i) => i.status === 'running') ?? null

  return (
    <li
      className={`cursor-pointer rounded-md border p-3 ${active ? 'border-primary' : ''}`}
      onClick={onSelect}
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
            {!a.installed_version && !activeInstallation && (
              <Button
                onClick={(e) => {
                  e.stopPropagation()
                  onInstallClick()
                }}
                disabled={installPending}
              >
                {t('agentProvider.agents.install')}
              </Button>
            )}
            {!a.installed_version && activeInstallation && (
              <Button
                variant="secondary"
                onClick={(e) => {
                  e.stopPropagation()
                  onOpenRunningInstall(activeInstallation)
                }}
              >
                {t('agentProvider.agents.installing')}
              </Button>
            )}
            {a.installed_version && (
              <Button
                variant="ghost"
                onClick={(e) => {
                  e.stopPropagation()
                  onUpgradeClick()
                }}
                disabled={upgradePending}
              >
                {t('agentProvider.agents.upgrade')}
              </Button>
            )}
            <Button
              variant="outline"
              onClick={(e) => {
                e.stopPropagation()
                onSettingsClick()
              }}
            >
              {t('agentProvider.settings.button')}
            </Button>
          </div>
        )}
      </div>
    </li>
  )
}
