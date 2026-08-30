// web/src/features/agent-provider/AgentConfigEditor.tsx
import { useEffect, useState } from 'react'
import type { AgentConfig, UpsertConfig } from './types'
import { Button } from '../../components/ui/button'
import { useUpdateAgentConfig } from './hooks/useAgents'
import { useI18n } from '../../i18n'

interface Props {
  agentId: string
  configs: AgentConfig[]
}

export function AgentConfigEditor({ agentId, configs }: Props) {
  const { t } = useI18n()
  const [activeRole, setActiveRole] = useState<string>('')
  const [draft, setDraft] = useState<string>('')
  // 保存状态：'ok' | 'disk' | 'conflict' | 'error' | null。
  // 区分「已写入 DB + 磁盘」、「磁盘写失败回滚」、「版本冲突」、「其它错误」
  // —— 让用户清楚知道后端 upsert_config 的双写结果；不再 fire-and-forget。
  const [saveStatus, setSaveStatus] = useState<
    { kind: 'ok' } | { kind: 'disk' | 'conflict' | 'error'; message: string } | null
  >(null)
  const updateMut = useUpdateAgentConfig(agentId)

  const active = configs.find((c) => c.role === activeRole) ?? configs[0]

  // 切换 agent / 首次加载 / 后端刷新时同步草稿。
  useEffect(() => {
    const next = configs.find((c) => c.role === activeRole) ?? configs[0]
    if (!next) {
      setActiveRole('')
      setDraft('')
      return
    }
    if (next.role !== activeRole) setActiveRole(next.role)
    setDraft(next.content)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [configs, activeRole])

  if (!active) {
    return <p className="text-sm text-muted-foreground">{t('agentProvider.common.empty')}</p>
  }

  async function handleSave() {
    if (!active) return
    setSaveStatus(null)
    const req: UpsertConfig = {
      role: active.role,
      format: active.format,
      content: draft,
      expected_version: active.version,
    }
    try {
      await updateMut.mutateAsync({ role: active.role, req })
      // 后端 upsert_config 已写入 DB，且对 builtin agent 同步落盘。
      // 单 success 文案"已写入数据库和配置文件"。
      setSaveStatus({ kind: 'ok' })
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err)
      if (msg.includes('disk write failed')) {
        setSaveStatus({ kind: 'disk', message: msg })
      } else if (msg.includes('version conflict')) {
        setSaveStatus({ kind: 'conflict', message: msg })
      } else {
        setSaveStatus({ kind: 'error', message: msg })
      }
    }
  }

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap gap-2 border-b">
        {configs.map((c) => (
          <button
            key={c.role}
            type="button"
            onClick={() => {
              setActiveRole(c.role)
              setDraft(c.content)
            }}
            className={`rounded-t-md px-3 py-1 text-sm ${active.role === c.role ? 'bg-muted' : ''}`}
          >
            {c.role} <span className="text-xs text-muted-foreground">({c.format})</span>
          </button>
        ))}
      </div>
      <textarea
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        rows={20}
        spellCheck={false}
        className="w-full rounded-md border bg-background p-2 font-mono text-xs"
      />
      {saveStatus && saveStatus.kind === 'ok' && (
        <p className="text-xs text-emerald-600">
          {t('agentProvider.settings.configEdit.savedWithDisk')}
        </p>
      )}
      {saveStatus && saveStatus.kind === 'disk' && (
        <p className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-xs text-destructive">
          {t('agentProvider.settings.configEdit.diskWriteFailed')}（{saveStatus.message}）
        </p>
      )}
      {saveStatus && saveStatus.kind === 'conflict' && (
        <p className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-xs text-destructive">
          {t('agentProvider.settings.configEdit.versionConflict')}
        </p>
      )}
      {saveStatus && saveStatus.kind === 'error' && (
        <p className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-xs text-destructive">
          {t('agentProvider.settings.configEdit.genericError', { error: saveStatus.message })}
        </p>
      )}
      <div className="flex justify-end gap-2">
        <Button variant="ghost" onClick={() => setDraft(active.content)}>
          {t('agentProvider.common.reset')}
        </Button>
        <Button onClick={handleSave} disabled={updateMut.isPending}>
          {t('agentProvider.common.save')}
        </Button>
      </div>
    </div>
  )
}
