// web/src/features/agent-provider/AgentMappingsEditor.tsx
import { useEffect, useState } from 'react'
import type { NewMapping } from './types'
import { Button } from '../../components/ui/button'
import { Input } from '../../components/ui/input'
import { useAgentMappings, useReplaceMappings } from './hooks/useAgents'
import { useI18n } from '../../i18n'

interface Props {
  agentId: string
}

export function AgentMappingsEditor({ agentId }: Props) {
  const { t } = useI18n()
  const { data: mappings = [] } = useAgentMappings(agentId)
  const replaceMut = useReplaceMappings(agentId)
  const [rows, setRows] = useState<NewMapping[]>([])

  useEffect(() => {
    setRows(
      mappings.map((m) => ({
        source_model: m.source_model,
        target_model: m.target_model,
        extra_params: m.extra_params ?? undefined,
      })),
    )
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mappings])

  async function handleSave() {
    await replaceMut.mutateAsync(rows.filter((r) => r.source_model && r.target_model))
  }

  return (
    <div className="space-y-2">
      {rows.map((r, i) => (
        <div key={i} className="flex gap-2">
          <Input
            placeholder={t('agentProvider.mappings.sourceModel')}
            value={r.source_model}
            onChange={(e) => {
              const copy = [...rows]
              copy[i] = { ...r, source_model: e.target.value }
              setRows(copy)
            }}
          />
          <Input
            placeholder={t('agentProvider.mappings.targetModel')}
            value={r.target_model}
            onChange={(e) => {
              const copy = [...rows]
              copy[i] = { ...r, target_model: e.target.value }
              setRows(copy)
            }}
          />
          <Button variant="ghost" onClick={() => setRows(rows.filter((_, idx) => idx !== i))}>
            {t('agentProvider.common.delete')}
          </Button>
        </div>
      ))}
      {rows.length === 0 && (
        <p className="text-sm text-muted-foreground">{t('agentProvider.common.empty')}</p>
      )}
      <div className="flex items-center justify-between">
        <Button
          variant="ghost"
          onClick={() => setRows([...rows, { source_model: '', target_model: '' }])}
        >
          {t('agentProvider.mappings.add')}
        </Button>
        <Button onClick={handleSave} disabled={replaceMut.isPending}>
          {t('agentProvider.common.save')}
        </Button>
      </div>
    </div>
  )
}
