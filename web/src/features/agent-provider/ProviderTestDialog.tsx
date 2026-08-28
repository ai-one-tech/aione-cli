// web/src/features/agent-provider/ProviderTestDialog.tsx
import { useState } from 'react'
import type { ProviderModel, TestReport } from './types'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'

interface Props {
  open: boolean
  models: ProviderModel[]
  onRun: (modelId: string) => Promise<TestReport | undefined>
  onClose: () => void
}

export function ProviderTestDialog({ open, models, onRun, onClose }: Props) {
  const { t } = useI18n()
  const [modelId, setModelId] = useState(models.find((m) => m.enabled)?.model_id ?? '')
  const [report, setReport] = useState<TestReport | null>(null)

  if (!open) return null

  async function handleRun() {
    const r = await onRun(modelId)
    if (r) setReport(r)
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50">
      <div className="w-full max-w-md space-y-3 rounded-md border bg-background p-5">
        <h3 className="text-base font-semibold">{t('agentProvider.providers.test')}</h3>
        <label className="block text-sm">Model</label>
        <select
          value={modelId}
          onChange={(e) => setModelId(e.target.value)}
          className="w-full rounded-md border bg-background px-2 py-1 text-sm"
        >
          {models.filter((m) => m.enabled).map((m) => (
            <option key={m.id} value={m.model_id}>
              {m.label ?? m.model_id}
            </option>
          ))}
        </select>
        <Button onClick={handleRun} disabled={!modelId}>
          {t('agentProvider.providers.test')}
        </Button>
        {report && (
          <div className="rounded-md border p-3 text-sm">
            <div>list_ok: {String(report.list_ok)}</div>
            <div>chat_ok: {String(report.chat_ok)}</div>
            <div>latency_ms: {report.latency_ms}</div>
            {report.error && <div className="text-red-500">{report.error}</div>}
          </div>
        )}
        <div className="flex justify-end pt-2">
          <Button variant="ghost" onClick={onClose}>
            {t('agentProvider.common.cancel')}
          </Button>
        </div>
      </div>
    </div>
  )
}
