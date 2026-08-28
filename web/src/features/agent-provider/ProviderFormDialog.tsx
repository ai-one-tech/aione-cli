// web/src/features/agent-provider/ProviderFormDialog.tsx
import { useState } from 'react'
import type { NewProvider, Protocol, Provider } from './types'
import { Button } from '../../components/ui/button'
import { Input } from '../../components/ui/input'
import { useI18n } from '../../i18n'

interface Props {
  open: boolean
  initial?: Provider
  onClose: () => void
  onSubmit: (req: NewProvider) => Promise<void>
}

export function ProviderFormDialog({ open, initial, onClose, onSubmit }: Props) {
  const { t } = useI18n()
  const [name, setName] = useState(initial?.name ?? '')
  const [protocol, setProtocol] = useState<Protocol>(initial?.protocol ?? 'openai')
  const [baseUrl, setBaseUrl] = useState(initial?.base_url ?? '')
  const [apiKey, setApiKey] = useState(initial?.api_key ?? '')
  const [website, setWebsite] = useState(initial?.website ?? '')
  const [notes, setNotes] = useState(initial?.notes ?? '')
  const [submitting, setSubmitting] = useState(false)

  if (!open) return null

  async function handleSubmit() {
    setSubmitting(true)
    try {
      await onSubmit({
        name,
        protocol,
        base_url: baseUrl,
        api_key: apiKey || undefined,
        website: website || undefined,
        notes: notes || undefined,
      })
    } finally {
      setSubmitting(false)
    }
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50">
      <div className="w-full max-w-lg space-y-3 rounded-md border bg-background p-5">
        <h3 className="text-base font-semibold">
          {initial ? t('agentProvider.providers.edit') : t('agentProvider.providers.add')}
        </h3>
        <label className="block text-sm">{t('agentProvider.providers.fields.name')}</label>
        <Input value={name} onChange={(e) => setName(e.target.value)} placeholder="例如：Claude 官方" />

        <label className="block text-sm">{t('agentProvider.providers.fields.protocol')}</label>
        <select
          value={protocol}
          onChange={(e) => setProtocol(e.target.value as Protocol)}
          className="w-full rounded-md border bg-background px-2 py-1 text-sm"
        >
          <option value="openai">OpenAI</option>
          <option value="anthropic">Anthropic</option>
          <option value="gemini">Gemini</option>
          <option value="custom">Custom</option>
        </select>

        <label className="block text-sm">{t('agentProvider.providers.fields.baseUrl')}</label>
        <Input
          value={baseUrl}
          onChange={(e) => setBaseUrl(e.target.value)}
          placeholder="https://your-api-endpoint.com/v1"
        />

        <label className="block text-sm">{t('agentProvider.providers.fields.apiKey')}</label>
        <Input type="password" value={apiKey} onChange={(e) => setApiKey(e.target.value)} />

        <label className="block text-sm">{t('agentProvider.providers.fields.website')}</label>
        <Input value={website} onChange={(e) => setWebsite(e.target.value)} placeholder="https://example.com" />

        <label className="block text-sm">{t('agentProvider.providers.fields.notes')}</label>
        <Input value={notes} onChange={(e) => setNotes(e.target.value)} />

        <div className="flex justify-end gap-2 pt-2">
          <Button variant="ghost" onClick={onClose} disabled={submitting}>
            {t('agentProvider.common.cancel')}
          </Button>
          <Button onClick={handleSubmit} disabled={submitting || !name || !baseUrl}>
            {t('agentProvider.common.save')}
          </Button>
        </div>
      </div>
    </div>
  )
}
