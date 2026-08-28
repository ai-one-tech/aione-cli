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
    const req: UpsertConfig = {
      role: active.role,
      format: active.format,
      content: draft,
      expected_version: active.version,
    }
    await updateMut.mutateAsync({ role: active.role, req })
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
