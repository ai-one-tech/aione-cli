// web/src/features/agent-provider/AgentMappingsEditor.tsx
import { useState } from 'react'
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
  // 派生行 (来自 serverMappings) + 用户编辑过的本地草稿 rowsState 合并。
  // 不再用 useEffect+mappings deps —— 旧实现每次 react-query fetch 后
  // mappings 是新数组引用, 反复 setRows 触发 re-render, 与其它 effect
  // 形成循环 ("Maximum update depth exceeded")。改为: 用户编辑前
  // rows = 派生; 用户编辑后 rows = rowsState; 保存或重置时清草稿。
  const [rowsState, setRowsState] = useState<'unset' | NewMapping[]>('unset')
  const isUserEditing = rowsState !== 'unset'
  const serverRows: NewMapping[] = mappings.map((m) => ({
    source_model: m.source_model,
    target_model: m.target_model,
    extra_params: m.extra_params ?? undefined,
  }))
  const rows = isUserEditing ? (rowsState as NewMapping[]) : serverRows

  async function handleSave() {
    const payload = (isUserEditing ? (rowsState as NewMapping[]) : serverRows).filter(
      (r) => r.source_model && r.target_model,
    )
    await replaceMut.mutateAsync(payload)
    // 保存后清草稿 → 下次渲染回到服务端行。
    setRowsState('unset')
  }

  function updateRow(i: number, patch: Partial<NewMapping>) {
    const base = isUserEditing ? (rowsState as NewMapping[]) : serverRows
    const copy = base.map((r, idx) => (idx === i ? { ...r, ...patch } : r))
    setRowsState(copy)
  }

  function deleteRow(i: number) {
    const base = isUserEditing ? (rowsState as NewMapping[]) : serverRows
    setRowsState(base.filter((_, idx) => idx !== i))
  }

  function addRow() {
    const base = isUserEditing ? (rowsState as NewMapping[]) : serverRows
    setRowsState([...base, { source_model: '', target_model: '' }])
  }

  return (
    <div className="space-y-2">
      {rows.map((r, i) => (
        <div key={i} className="flex gap-2">
          <Input
            placeholder={t('agentProvider.mappings.sourceModel')}
            value={r.source_model}
            onChange={(e) => updateRow(i, { source_model: e.target.value })}
          />
          <Input
            placeholder={t('agentProvider.mappings.targetModel')}
            value={r.target_model}
            onChange={(e) => updateRow(i, { target_model: e.target.value })}
          />
          <Button variant="ghost" onClick={() => deleteRow(i)}>
            {t('agentProvider.common.delete')}
          </Button>
        </div>
      ))}
      {rows.length === 0 && (
        <p className="text-sm text-muted-foreground">{t('agentProvider.common.empty')}</p>
      )}
      <div className="flex items-center justify-between">
        <Button variant="ghost" onClick={addRow}>
          {t('agentProvider.mappings.add')}
        </Button>
        <Button onClick={handleSave} disabled={replaceMut.isPending}>
          {t('agentProvider.common.save')}
        </Button>
      </div>
    </div>
  )
}
