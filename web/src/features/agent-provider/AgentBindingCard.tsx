// web/src/features/agent-provider/AgentBindingCard.tsx
import { useEffect, useState } from 'react'
import { useProviders, useProviderModels } from './hooks/useProviders'
import { useBinding, useSetBinding } from './hooks/useBindings'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'

interface Props {
  agentId: string
}

export function AgentBindingCard({ agentId }: Props) {
  const { t } = useI18n()
  const { data: providers = [] } = useProviders()
  const { data: binding } = useBinding(agentId)
  const setMut = useSetBinding(agentId)
  const [providerId, setProviderId] = useState('')
  const [modelId, setModelId] = useState('')
  const { data: models = [] } = useProviderModels(providerId || null)

  useEffect(() => {
    setProviderId(binding?.provider_id ?? '')
    setModelId(binding?.default_model_id ?? '')
  }, [binding, agentId])

  async function handleApply() {
    await setMut.mutateAsync({ provider_id: providerId, default_model_id: modelId })
  }

  return (
    <div className="space-y-3">
      <h3 className="text-base font-semibold">{t('agentProvider.binding.title')}</h3>
      <select
        value={providerId}
        onChange={(e) => {
          setProviderId(e.target.value)
          setModelId('')
        }}
        className="w-full rounded-md border bg-background px-2 py-1 text-sm"
      >
        <option value="">{t('agentProvider.binding.selectProvider')}</option>
        {providers.map((p) => (
          <option key={p.id} value={p.id}>
            {p.name}
          </option>
        ))}
      </select>
      <select
        value={modelId}
        onChange={(e) => setModelId(e.target.value)}
        className="w-full rounded-md border bg-background px-2 py-1 text-sm"
      >
        <option value="">{t('agentProvider.binding.selectModel')}</option>
        {models
          .filter((m) => m.enabled || m.model_id === modelId)
          .map((m) => (
            <option key={m.id} value={m.model_id}>
              {m.label ?? m.model_id}
            </option>
          ))}
        {modelId && !models.some((m) => m.model_id === modelId) && (
          <option value={modelId}>{modelId}</option>
        )}
      </select>
      <Button onClick={handleApply} disabled={!providerId || !modelId || setMut.isPending}>
        {t('agentProvider.binding.switch')}
      </Button>
      {setMut.data && (
        <div className="text-xs text-muted-foreground">
          {t('agentProvider.binding.applied')}
          <ul>
            {setMut.data.rendered_files.map((f) => (
              <li key={f.role}>
                {f.role} → {f.path} ({f.content_hash.slice(0, 12)}...)
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  )
}
