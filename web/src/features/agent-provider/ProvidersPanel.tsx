// web/src/features/agent-provider/ProvidersPanel.tsx
import { useEffect, useState } from 'react'
import {
  useProviders,
  useCreateProvider,
  useUpdateProvider,
  useDeleteProvider,
} from './hooks/useProviders'
import { ProviderFormDialog } from './ProviderFormDialog'
import { DeleteProviderDialog } from './DeleteProviderDialog'
import type { NewProvider, Protocol, Provider } from './types'
import { Button } from '../../components/ui/button'
import { Badge } from '../../components/ui/badge'
import { useI18n } from '../../i18n'

/**
 * 协议 → Badge 色调的映射。
 * 颜色取自各家官方品牌主题色（OpenAI 绿 / Anthropic 橙 / Gemini 蓝），
 * 通过 Badge 的 protocol-* tone + design token 渲染，浅深色模式自动适配。
 * 'custom' 走中性灰，强调"非标准协议"。
 */
export const protocolTone: Record<Protocol, 'protocol-openai' | 'protocol-anthropic' | 'protocol-gemini' | 'protocol-custom'> = {
  openai: 'protocol-openai',
  anthropic: 'protocol-anthropic',
  gemini: 'protocol-gemini',
  custom: 'protocol-custom',
}

/**
 * 从 Provider 抽出"支持的协议"列表。
 * 兜底逻辑：优先 `supported_protocols`（多协议）；缺省时回退到单值 `protocol`；
 * 都没有时返回 ['openai']（与后端 ensure_column 默认一致），保证 UI 永不崩。
 * 也处理 react-query 缓存里残留的旧 schema 对象。
 */
export function supportedProtocols(p: Provider): Protocol[] {
  const sp = (p as unknown as { supported_protocols?: Protocol[] }).supported_protocols
  if (Array.isArray(sp) && sp.length > 0) return sp
  const single = (p as unknown as { protocol?: Protocol }).protocol
  if (single) return [single]
  return ['openai']
}

export function ProvidersPanel() {
  const { t } = useI18n()
  // 只拉用户自建的 provider —— 官方 seed 行(Claude Code Official 等)由后端
  // `?kind=custom` 过滤掉, 不在管理列表里展示; 绑定弹窗仍拉全量可选官方.
  const { data: providers = [] } = useProviders('custom')
  const createMut = useCreateProvider()
  const updateMut = useUpdateProvider()
  const deleteMut = useDeleteProvider()

  const [formOpen, setFormOpen] = useState(false)
  const [editing, setEditing] = useState<Provider | null>(null)
  // 复制模式：从已有 provider 预填字段，但保存走 createMut, 不修改源 provider.
  // 与 editing 互斥（同一时刻只能有一个）。
  const [duplicating, setDuplicating] = useState<Provider | null>(null)
  // 删除确认弹窗：存"待删的那条 provider"以驱动 DeleteProviderDialog 显隐.
  // 用 Provider 实例而非 id：弹窗正文要展示 name, 同时 deleteMut.mutate 接收 id.
  // 与 editing/duplicating 一致，"非 null 即打开"是受控派生.
  const [pendingDelete, setPendingDelete] = useState<Provider | null>(null)
  // 删除失败时把 useDeleteProvider 的 error 翻译成中文提示语, 给到弹窗顶部
  // 错误条. 成功路径由弹窗 onConfirm 内部 reset / setPendingDelete(null) 走.
  const [deleteError, setDeleteError] = useState<string | null>(null)
  // 弹窗打开时如果上次的错误还在, 清掉, 防止"上次失败 → 重新打开还显示老错".
  useEffect(() => {
    if (pendingDelete) setDeleteError(null)
  }, [pendingDelete])

  async function handleSubmit(
    req: NewProvider,
    updateId?: string,
  ): Promise<Provider | undefined> {
    if (editing) {
      // 编辑模式：保存即关闭 dialog, 与历史行为一致
      await updateMut.mutateAsync({ id: editing.id, req })
      setFormOpen(false)
      setEditing(null)
      return undefined
    }
    if (updateId) {
      // 新增 / 复制模式下, dialog 已保存过一次, 后续保存走更新,
      // 否则每次点保存都会再 POST 一次创建接口 —— 新增重复行.
      const updated = await updateMut.mutateAsync({ id: updateId, req })
      return updated
    }
    // 首次创建: dialog 保持打开, 把落库后的 Provider 返回给 dialog,
    // 由 dialog 内部派生 effectiveProviderId, 启用模型列表/测试区段.
    // dialog 不要修改 editing / duplicating —— 否则会触发 useEffect 清空用户字段.
    const created = await createMut.mutateAsync(req)
    return created
  }

  return (
    <section className="space-y-3">
      <div className="flex items-center justify-between">
        <h2 className="text-lg font-semibold">{t('agentProvider.providers.title')}</h2>
        <Button className="h-8 px-2.5 text-xs"
          onClick={() => {
            setEditing(null)
            setFormOpen(true)
          }}
        >
          {t('agentProvider.providers.add')}
        </Button>
      </div>
      {providers.length === 0 ? (
        <p className="text-xs text-muted-foreground">{t('agentProvider.common.empty')}</p>
      ) : (
        <ul className="space-y-2">
          {providers.map((p) => (
            <li key={p.id} className="rounded-md border p-3">
              <div className="flex items-center justify-between">
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2">
                    <div className="text-sm font-semibold">{p.name}</div>
                    {(p.kind ?? 'custom') === 'official' && (
                      <Badge tone="default">
                        {t('agentProvider.providers.kind.official')}
                      </Badge>
                    )}
                  </div>
                  <div className="mt-1.5 flex flex-wrap items-center gap-1.5">
                    {supportedProtocols(p).map((proto) => (
                      <Badge key={proto} tone={protocolTone[proto]}>
                        {proto}
                      </Badge>
                    ))}
                    <span className="truncate text-xs text-muted-foreground">
                      {p.base_url}
                    </span>
                  </div>
                </div>
                {/* 官方预设由 OFFICIAL_PROVIDER_REGISTRY seed, 任何用户侧改动都会
                    在下一次 migrate 时被覆盖. 这里直接把 复制 / 编辑 / 删除 三个
                    操作按钮整体隐藏, 让列表项呈现为「只读展示」, 后端对应路由
                    也用 kind==='official' 兜底拒绝写操作. */}
                {(p.kind ?? 'custom') !== 'official' && (
                  <div className="flex gap-2">
                    <Button className="h-8 px-2.5 text-xs"
                      variant="secondary"
                      onClick={() => {
                        setEditing(null)
                        setDuplicating(p)
                        setFormOpen(true)
                      }}
                    >
                      {t('agentProvider.providers.duplicate')}
                    </Button>
                    <Button className="h-8 px-2.5 text-xs"
                      variant="secondary"
                      onClick={() => {
                        setEditing(p)
                        setFormOpen(true)
                      }}
                    >
                      {t('agentProvider.providers.edit')}
                    </Button>
                    <Button className="h-8 px-2.5 text-xs"
                      variant="destructive"
                      onClick={() => {
                        // 由 DeleteProviderDialog 二次确认后真正发起 deleteMut.mutate.
                        // 这里只 setPendingDelete, 弹窗关闭前不要碰 deleteMut —— 否则
                        // 用户以为还有退路, 实际已发出删除请求.
                        setPendingDelete(p)
                      }}
                    >
                      {t('agentProvider.providers.delete')}
                    </Button>
                  </div>
                )}
              </div>
            </li>
          ))}
        </ul>
      )}
      <ProviderFormDialog
        open={formOpen}
        mode={editing ? 'edit' : duplicating ? 'duplicate' : 'create'}
        initial={editing ?? duplicating ?? undefined}
        onClose={() => {
          setFormOpen(false)
          setEditing(null)
          setDuplicating(null)
        }}
        onSubmit={handleSubmit}
      />
      <DeleteProviderDialog
        provider={pendingDelete}
        error={deleteError}
        isDeleting={deleteMut.isPending}
        onClose={() => setPendingDelete(null)}
        onConfirm={(p) => {
          // 二次确认：真正调 deleteMut. 成功 → 关闭弹窗并清错;
          // 失败 → 把 error 透传给弹窗顶部错误条 (i18n 兜底英文).
          deleteMut.mutate(p.id, {
            onSuccess: () => {
              setPendingDelete(null)
              setDeleteError(null)
            },
            onError: (err) => {
              const msg =
                (err as { response?: { data?: { error?: string } }; message?: string })?.response?.data
                  ?.error ?? (err as { message?: string })?.message ?? '删除失败'
              setDeleteError(msg)
            },
          })
        }}
      />
    </section>
  )
}