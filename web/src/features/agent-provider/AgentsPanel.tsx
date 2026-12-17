// web/src/features/agent-provider/AgentsPanel.tsx
import { useEffect, useState } from 'react'
import Loader2 from 'lucide-react/dist/esm/icons/loader-2'
import {
  useAgents,
  useInstallAgent,
  useInstallations,
  useRefreshAgents,
  useTestAgent,
  useUpgradeAgent,
} from './hooks/useAgents'
import { AgentSettingsDialog } from './AgentSettingsDialog'
import { InstallationDialog } from './InstallationDialog'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'
import { pushToast } from '../../lib/toast'
import type { Agent, AgentTestReport, Installation } from './types'

export function AgentsPanel() {
  const { t } = useI18n()
  const { data: agents = [], isLoading: agentsLoading } = useAgents()
  const refreshMut = useRefreshAgents()
  const installMut = useInstallAgent()
  const upgradeMut = useUpgradeAgent()
  // 行点击进入"配置弹窗"—— 把原本行内展开的配置文件 / 模型映射编辑器都已
  // 平移到 AgentSettingsDialog 中,这里不再维护 activeId 选中态.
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

  const handleCloseInstall = (finalStatus?: string | null) => {
    setOpenInstall(null)
    if (finalStatus === 'success') {
      refreshMut.mutate()
    }
  }

  const handleRetry = () => {
    if (!openInstall) return
    const agentId = openInstall.agent.id
    if (openInstall.installation.kind === 'upgrade') {
      upgradeMut.mutate(agentId, {
        onError: (err) => {
          pushToast('error', err instanceof Error ? err.message : String(err))
        },
      })
    } else {
      installMut.mutate(agentId, {
        onError: (err) => {
          pushToast('error', err instanceof Error ? err.message : String(err))
        },
      })
    }
  }

  return (
    <section className="space-y-3">
      <div className="flex items-center justify-between">
        <h2 className="text-lg font-semibold">{t('agentProvider.agents.title')}</h2>
        <Button className="h-8 px-2.5 text-xs" onClick={() => refreshMut.mutate()} disabled={refreshMut.isPending}>
          {refreshMut.isPending && (
            <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
          )}
          {refreshMut.isPending
            ? t('agentProvider.agents.refreshing')
            : t('agentProvider.agents.refresh')}
        </Button>
      </div>
      {agentsLoading && agents.length === 0 ? (
        <p className="text-xs text-muted-foreground">{t('agentProvider.common.loading')}</p>
      ) : agents.length === 0 ? (
        <p className="text-xs text-muted-foreground">{t('agentProvider.common.empty')}</p>
      ) : null}
      <ul className="space-y-2">
        {agents.map((a) => (
          <AgentRow
            key={a.id}
            agent={a}
            installPending={installMut.isPending}
            upgradePending={upgradeMut.isPending}
            onInstallClick={() => installMut.mutate(a.id)}
            onUpgradeClick={() => upgradeMut.mutate(a.id)}
            onOpenRunningInstall={(installation) => setOpenInstall({ agent: a, installation })}
            // 行任意空白处点击 → 打开该 agent 的配置弹窗(内含配置文件 /
            // 模型映射编辑器). 按钮点击 stopPropagation,避免重复触发.
            onSettingsClick={() => setSettingsFor(a.id)}
          />
        ))}
      </ul>

      <InstallationDialog
        open={openInstall !== null}
        agent={openInstall?.agent ?? null}
        installation={openInstall?.installation ?? null}
        onClose={handleCloseInstall}
        onRetry={handleRetry}
        retryPending={installMut.isPending || upgradeMut.isPending}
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
  installPending,
  upgradePending,
  onInstallClick,
  onUpgradeClick,
  onOpenRunningInstall,
  onSettingsClick,
}: {
  agent: Agent
  installPending: boolean
  upgradePending: boolean
  onInstallClick: () => void
  onUpgradeClick: () => void
  onOpenRunningInstall: (installation: Installation) => void
  onSettingsClick: () => void
}) {
  const { t } = useI18n()
  const { data: installations = [] } = useInstallations(a.id)
  const testMut = useTestAgent()
  const [testReport, setTestReport] = useState<AgentTestReport | null>(null)
  const [testError, setTestError] = useState<string | null>(null)
  const activeInstallation = installations.find((i) => i.status === 'running') ?? null

  async function handleTest() {
    setTestReport(null)
    setTestError(null)
    try {
      const report = await testMut.mutateAsync(a.id)
      setTestReport(report)
    } catch (error) {
      setTestError(error instanceof Error ? error.message : String(error))
    }
  }

  // 按钮显示规则（按 Q9'/Q10'/Q11' 锁定）：
  // - 未安装：显示"安装"按钮（latest_version 是否有值都显示，因为"装最新"是合理 UX）
  // - 已安装且 upgrade_available：显示"升级"按钮
  // - 已安装且 !upgrade_available：不显示升级按钮（已最新 / 信息不全 / 解析失败）
  // 按钮左侧始终显示"最新版本 X.Y.Z"或占位符"···"，让用户感知扫描状态。
  const showInstallButton = !a.installed_version
  const showUpgradeButton = !!a.installed_version && a.upgrade_available
  const latestVersionLabel = a.latest_version
    ? t('agentProvider.agents.latestVersion', { version: a.latest_version })
    : t('agentProvider.agents.latestVersionLoading')

  return (
    <li
      className="rounded-md border p-3"
    >
      <div className="flex items-start justify-between">
        <div>
          <div className="font-medium">{a.display_name}</div>
          <div className="text-xs text-muted-foreground">
            {a.binary_name}
            {a.installed_version
              ? ` · ${t('agentProvider.agents.installed')}: ${a.installed_version}`
              : ` · ${t('agentProvider.agents.notInstalled')}`}
          </div>
        </div>
        <div className="flex items-center gap-2">
          {/* 左侧：最新版本号（Q7 / Q10' 占位符）。有值则正常显示，否则"···"。 */}
          <span className="text-xs text-muted-foreground">{latestVersionLabel}</span>
          {/* 安装按钮：未装时显示 */}
          {showInstallButton && !activeInstallation && (
            <Button className="h-8 px-2.5 text-xs"
              onClick={(e) => {
                e.stopPropagation()
                onInstallClick()
              }}
              disabled={installPending}
            >
              {t('agentProvider.agents.install')}
            </Button>
          )}
          {showInstallButton && activeInstallation && (
            <Button className="h-8 px-2.5 text-xs"
              variant="outline"
              onClick={(e) => {
                e.stopPropagation()
                onOpenRunningInstall(activeInstallation)
              }}
            >
              {t('agentProvider.agents.installing')}
            </Button>
          )}
          {/* 升级按钮：已装且有可用升级时显示（Q11'） */}
          {showUpgradeButton && (
            <Button className="h-8 px-2.5 text-xs"
              onClick={(e) => {
                e.stopPropagation()
                onUpgradeClick()
              }}
              disabled={upgradePending}
            >
              {t('agentProvider.agents.upgrade')}
            </Button>
          )}
          <Button className="h-8 px-2.5 text-xs"
            variant="outline"
            onClick={(e) => {
              e.stopPropagation()
              void handleTest()
            }}
            disabled={testMut.isPending}
          >
            {testMut.isPending && (
              <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
            )}
            {testMut.isPending
              ? t('agentProvider.agents.testing')
              : t('agentProvider.agents.test')}
          </Button>
          <Button className="h-8 px-2.5 text-xs"
            variant="outline"
            onClick={(e) => {
              e.stopPropagation()
              onSettingsClick()
            }}
          >
            {t('agentProvider.settings.button')}
          </Button>
        </div>
      </div>
      {(testReport || testError) && (
        <div className="mt-2 rounded-md border p-2 text-xs">
          {testError ? (
            <div className="text-rose-500">
              {t('agentProvider.agents.testFailed', { error: testError })}
            </div>
          ) : testReport?.status === 'success' ? (
            <div className="text-emerald-600 dark:text-emerald-400">
              {t('agentProvider.agents.testOk', { ms: testReport.duration_ms })}
            </div>
          ) : (
            <div className="text-rose-500">
              {t('agentProvider.agents.testFailed', {
                error: testReport?.error ?? testReport?.status ?? 'unknown',
              })}
            </div>
          )}
          {testReport && (
            <div className="mt-1 text-muted-foreground">
              {t('agentProvider.agents.testDetail', {
                status: testReport.status,
                exitCode: testReport.exit_code === null ? '-' : String(testReport.exit_code),
              })}
            </div>
          )}
          {testReport?.stdout_tail.trim() && (
            <div className="mt-1 whitespace-pre-wrap break-all text-muted-foreground">
              {t('agentProvider.agents.testOutput', { output: testReport.stdout_tail.trim() })}
            </div>
          )}
        </div>
      )}
    </li>
  )
}
