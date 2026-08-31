// web/src/features/agent-provider/BackupsPanel.tsx
import { useMemo, useState } from 'react'
import { useAgents } from './hooks/useAgents'
import { useBackups, useRestoreBackup } from './hooks/useBackups'
import type { Backup } from './types'
import { Badge } from '../../components/ui/badge'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { useI18n } from '../../i18n'
import { pushToast } from '../../lib/toast'

const ALL_AGENTS = '__all__'

export function BackupsPanel() {
  const { t } = useI18n()
  const { data: agents = [] } = useAgents()
  // 默认 "全部"：列出所有 agent 的备份。每行用 backup.agent_id 渲染 tag.
  const [agentId, setAgentId] = useState<string>(ALL_AGENTS)
  const effectiveAgentId = agentId === ALL_AGENTS ? null : agentId
  const { data: backups = [] } = useBackups(effectiveAgentId)
  const restoreMut = useRestoreBackup()

  // 当前打开的预览弹窗对应的 backup。null 表示关闭。
  const [previewing, setPreviewing] = useState<Backup | null>(null)

  // agentId → display_name 的小索引；previewing 行要在弹窗里展示 agent 名。
  const agentNameById = useMemo(() => {
    const m = new Map<string, string>()
    for (const a of agents) m.set(a.id, a.display_name)
    return m
  }, [agents])

  const closePreview = () => setPreviewing(null)

  const handleRestore = (b: Backup) => {
    restoreMut.mutate(
      { id: b.id, agentId: b.agent_id },
      {
        onSuccess: () => {
          pushToast('success', t('agentProvider.backups.restoreSuccess'))
          closePreview()
        },
        onError: (err) => {
          pushToast(
            'error',
            t('agentProvider.backups.restoreFailed', {
              error: err instanceof Error ? err.message : String(err),
            }),
          )
        },
      },
    )
  }

  return (
    <section className="space-y-3">
      <h2 className="text-lg font-semibold">{t('agentProvider.backups.title')}</h2>
      <div className="flex items-center gap-2">
        <label className="text-sm text-muted-foreground" htmlFor="backups-agent-select">
          Agent
        </label>
        <select
          id="backups-agent-select"
          value={agentId}
          onChange={(e) => setAgentId(e.target.value || ALL_AGENTS)}
          className="rounded-md border bg-background px-2 py-1 text-sm"
        >
          <option value={ALL_AGENTS}>{t('agentProvider.backups.allAgents')}</option>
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
          {backups.map((b) => {
            const agentName = agentNameById.get(b.agent_id) ?? b.agent_id
            return (
              <li
                key={b.id}
                className="flex items-center justify-between rounded-md border p-2"
              >
                <div className="flex min-w-0 flex-col gap-1 text-sm">
                  <div className="flex flex-wrap items-center gap-2">
                    {/* Tag 样式展示该备份属于哪个 agent。"全部" 视图下尤其重要. */}
                    <Badge tone="default">{agentName}</Badge>
                    <span className="font-mono text-xs text-muted-foreground">
                      {b.role} · {b.format} · {b.created_at}
                    </span>
                  </div>
                  <div className="text-xs text-muted-foreground">
                    {b.reason === 'switch'
                      ? t('agentProvider.backups.reasonSwitch')
                      : t('agentProvider.backups.reasonScheduled')}
                  </div>
                </div>
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => setPreviewing(b)}
                  disabled={restoreMut.isPending}
                >
                  {t('agentProvider.backups.viewFile')}
                </Button>
              </li>
            )
          })}
        </ul>
      )}

      <BackupPreviewDialog
        backup={previewing}
        agentName={
          previewing ? agentNameById.get(previewing.agent_id) ?? previewing.agent_id : ''
        }
        restoring={restoreMut.isPending}
        onClose={closePreview}
        onRestore={handleRestore}
      />
    </section>
  )
}

function BackupPreviewDialog({
  backup,
  agentName,
  restoring,
  onClose,
  onRestore,
}: {
  backup: Backup | null
  agentName: string
  restoring: boolean
  onClose: () => void
  onRestore: (b: Backup) => void
}) {
  const { t } = useI18n()
  // 弹窗打开时锁住：Dialog 组件仅靠 open prop 控制渲染，null 时整段不挂载。
  const open = backup !== null

  return (
    <Dialog
      open={open}
      title={t('agentProvider.backups.viewFileTitle')}
      onClose={onClose}
      // 弹窗主体最高 ~90vh 时仍可上下滚动，底部 footer 由 Dialog 自身固定。
      className="max-w-3xl"
      footer={
        <>
          <Button
            type="button"
            variant="outline"
            onClick={onClose}
            disabled={restoring}
          >
            {t('agentProvider.common.cancel')}
          </Button>
          <Button
            type="button"
            onClick={() => backup && onRestore(backup)}
            disabled={restoring}
          >
            {t('agentProvider.backups.restore')}
          </Button>
        </>
      }
    >
      {backup && (
        <div className="space-y-3">
          <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <Badge tone="default">{agentName}</Badge>
            <span className="font-mono">
              {backup.role} · {backup.format} · {backup.created_at}
            </span>
            <span>
              {backup.reason === 'switch'
                ? t('agentProvider.backups.reasonSwitch')
                : t('agentProvider.backups.reasonScheduled')}
            </span>
          </div>
          {backup.content ? (
            <pre className="overflow-auto whitespace-pre-wrap rounded-md border border-border bg-slate-950 p-3 font-mono text-xs text-slate-300">
              {backup.content}
            </pre>
          ) : (
            <p className="text-sm text-muted-foreground">
              {t('agentProvider.backups.previewEmpty')}
            </p>
          )}
        </div>
      )}
    </Dialog>
  )
}