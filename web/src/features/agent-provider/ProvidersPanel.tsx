// web/src/features/agent-provider/ProvidersPanel.tsx
import { useState } from 'react'
import {
  useProviders,
  useCreateProvider,
  useUpdateProvider,
  useDeleteProvider,
  useProviderModels,
} from './hooks/useProviders'
import { ProviderFormDialog } from './ProviderFormDialog'
import type { NewProvider, Protocol, Provider } from './types'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'

/**
 * 从 Provider 渲染出"支持的协议"逗号分隔字符串。
 * 兜底逻辑：优先 `supported_protocols`（多协议）；缺省时回退到单值 `protocol`；
 * 都没有时返回 'openai'（与后端 ensure_column 默认一致），保证 UI 永不崩。
 * 也处理 react-query 缓存里残留的旧 schema 对象。
 */
export function supportedProtocolsLabel(p: Provider): string {
  const sp = (p as unknown as { supported_protocols?: Protocol[] }).supported_protocols
  if (Array.isArray(sp) && sp.length > 0) return sp.join(', ')
  const single = (p as unknown as { protocol?: Protocol }).protocol
  if (single) return single
  return 'openai'
}

export function ProvidersPanel() {
  const { t } = useI18n()
  const { data: providers = [] } = useProviders()
  const createMut = useCreateProvider()
  const updateMut = useUpdateProvider()
  const deleteMut = useDeleteProvider()

  const [formOpen, setFormOpen] = useState(false)
  const [editing, setEditing] = useState<Provider | null>(null)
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

  return (
    <section className="space-y-3">
      <div className="flex items-center justify-between">
        <h2 className="text-lg font-semibold">{t('agentProvider.providers.title')}</h2>
        <Button
          onClick={() => {
            setEditing(null)
            setActiveProviderId(null)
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
                  <div className="text-base font-semibold">{p.name}</div>
                  <div className="text-xs text-muted-foreground">
                    {supportedProtocolsLabel(p)} · {p.base_url}
                  </div>
                </div>
                <div className="flex gap-2">
                  <Button
                    variant="ghost"
                    onClick={() => {
                      setEditing(p)
                      setActiveProviderId(p.id)
                      setFormOpen(true)
                    }}
                  >
                    {t('agentProvider.providers.edit')}
                  </Button>
                  <Button
                    variant="destructive"
                    onClick={() => deleteMut.mutate(p.id)}
                  >
                    {t('agentProvider.providers.delete')}
                  </Button>
                </div>
              </div>
              {activeProviderId === p.id && models.length > 0 && (
                <div className="mt-2 text-xs text-muted-foreground">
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
          setActiveProviderId(null)
        }}
        onSubmit={handleSubmit}
      />
    </section>
  )
}