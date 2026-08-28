// web/src/features/agent-provider/BackupsPanel.tsx
import { useState } from 'react'
import { useAgents } from './hooks/useAgents'
import { useBackups, useRestoreBackup } from './hooks/useBackups'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'

export function BackupsPanel() {
  const { t } = useI18n()
  const { data: agents = [] } = useAgents()
  const [agentId, setAgentId] = useState<string | null>(agents[0]?.id ?? null)
  const { data: backups = [] } = useBackups(agentId)
  const restoreMut = useRestoreBackup(agentId ?? '')

  return (
    <section className="space-y-3">
      <h2 className="text-lg font-semibold">{t('agentProvider.backups.title')}</h2>
      <div className="flex items-center gap-2">
        <label className="text-sm text-muted-foreground" htmlFor="backups-agent-select">
          Agent
        </label>
        <select
          id="backups-agent-select"
          value={agentId ?? ''}
          onChange={(e) => setAgentId(e.target.value || null)}
          className="rounded-md border bg-background px-2 py-1 text-sm"
        >
          {agents.length === 0 && <option value="">—</option>}
          {agents.map((a) => (
            <option key={a.id} value={a.id}>
              {a.display_name}
            </option>
          ))}
        </select>
      </div>
      {backups.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t('agentProvider.common.empty')}</p>
      ) : (
        <ul className="space-y-2">
          {backups.map((b) => (
            <li key={b.id} className="flex items-center justify-between rounded-md border p-2">
              <div className="text-sm">
                <div>
                  {b.role} · {b.format} · {b.created_at}
                </div>
                <div className="text-xs text-muted-foreground">
                  {b.reason === 'switch'
                    ? t('agentProvider.backups.reasonSwitch')
                    : t('agentProvider.backups.reasonScheduled')}
                </div>
              </div>
              <Button
                variant="outline"
                onClick={() => restoreMut.mutate(b.id)}
                disabled={restoreMut.isPending}
              >
                {t('agentProvider.backups.restore')}
              </Button>
            </li>
          ))}
        </ul>
      )}
    </section>
  )
}
