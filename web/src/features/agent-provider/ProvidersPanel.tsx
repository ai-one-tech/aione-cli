// web/src/features/agent-provider/ProvidersPanel.tsx
import { useState } from 'react'
import {
  useProviders,
  useCreateProvider,
  useUpdateProvider,
  useDeleteProvider,
  useFetchProviderModels,
  useProviderModels,
  useTestProvider,
} from './hooks/useProviders'
import { ProviderFormDialog } from './ProviderFormDialog'
import { ProviderTestDialog } from './ProviderTestDialog'
import type { NewProvider, Provider } from './types'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'

export function ProvidersPanel() {
  const { t } = useI18n()
  const { data: providers = [] } = useProviders()
  const createMut = useCreateProvider()
  const updateMut = useUpdateProvider()
  const deleteMut = useDeleteProvider()
  const fetchMut = useFetchProviderModels()
  const testMut = useTestProvider()

  const [formOpen, setFormOpen] = useState(false)
  const [editing, setEditing] = useState<Provider | null>(null)
  const [testingFor, setTestingFor] = useState<Provider | null>(null)
  const [activeProviderId, setActiveProviderId] = useState<string | null>(null)
  const { data: models = [] } = useProviderModels(activeProviderId)

  async function handleSubmit(req: NewProvider) {
    if (editing) {
      await updateMut.mutateAsync({ id: editing.id, req })
    } else {
      await createMut.mutateAsync(req)
    }
    setFormOpen(false)
    setEditing(null)
  }

  async function handleTest(modelId: string) {
    if (!testingFor) return undefined
    return testMut.mutateAsync({ id: testingFor.id, modelId })
  }

  return (
    <section className="space-y-3">
      <div className="flex items-center justify-between">
        <h2 className="text-lg font-semibold">{t('agentProvider.providers.title')}</h2>
        <Button
          onClick={() => {
            setEditing(null)
            setFormOpen(true)
          }}
        >
          {t('agentProvider.providers.add')}
        </Button>
      </div>
      {providers.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t('agentProvider.common.empty')}</p>
      ) : (
        <ul className="space-y-2">
          {providers.map((p) => (
            <li key={p.id} className="rounded-md border p-3">
              <div className="flex items-start justify-between">
                <div>
                  <div className="font-medium">{p.name}</div>
                  <div className="text-xs text-muted-foreground">{p.protocol} · {p.base_url}</div>
                </div>
                <div className="flex gap-2">
                  <Button
                    variant="ghost"
                    onClick={async () => {
                      await fetchMut.mutateAsync(p.id)
                      setActiveProviderId(p.id)
                    }}
                  >
                    {t('agentProvider.providers.fetchModels')}
                  </Button>
                  <Button
                    variant="ghost"
                    onClick={() => {
                      setActiveProviderId(p.id)
                      setTestingFor(p)
                    }}
                  >
                    {t('agentProvider.providers.test')}
                  </Button>
                  <Button
                    variant="ghost"
                    onClick={() => {
                      setEditing(p)
                      setFormOpen(true)
                    }}
                  >
                    {t('agentProvider.providers.edit')}
                  </Button>
                  <Button variant="ghost" onClick={() => deleteMut.mutate(p.id)}>
                    {t('agentProvider.providers.delete')}
                  </Button>
                </div>
              </div>
              {activeProviderId === p.id && models.length > 0 && (
                <div className="mt-2 text-xs">
                  已加载 {models.length} 个模型（启用 {models.filter((m) => m.enabled).length}）
                </div>
              )}
            </li>
          ))}
        </ul>
      )}
      <ProviderFormDialog
        open={formOpen}
        initial={editing ?? undefined}
        onClose={() => {
          setFormOpen(false)
          setEditing(null)
        }}
        onSubmit={handleSubmit}
      />
      <ProviderTestDialog
        open={!!testingFor}
        models={models}
        onRun={handleTest}
        onClose={() => setTestingFor(null)}
      />
    </section>
  )
}
