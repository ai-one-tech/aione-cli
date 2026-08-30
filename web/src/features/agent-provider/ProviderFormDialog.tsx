// web/src/features/agent-provider/ProviderFormDialog.tsx
import { useEffect, useState } from 'react'
import { X, ExternalLink, Info, Plus } from 'lucide-react'
import type { NewProvider, Protocol, Provider, ProviderModel, TestReport } from './types'
import { Button } from '../../components/ui/button'
import { Input } from '../../components/ui/input'
import { Badge } from '../../components/ui/badge'
import {
  useProviderModels,
  useFetchProviderModels,
  useToggleProviderModel,
  useTestProvider,
} from './hooks/useProviders'
import { useI18n } from '../../i18n'

interface Props {
  open: boolean
  initial?: Provider
  onClose: () => void
  onSubmit: (req: NewProvider) => Promise<void>
}

const ALL_PROTOCOLS: Protocol[] = ['openai', 'anthropic', 'gemini']

/**
 * 从 Provider 拿到"支持的协议"列表。
 * 回退逻辑：优先 `supported_protocols`（多协议）；缺省时回退到单值 `protocol`；
 * 都没有时返回 ['openai']，与后端 ensure_column 默认一致。
 * 处理 react-query 缓存里残留的旧 schema 对象，避免 UI 崩。
 */
function resolveInitialProtocols(initial?: Provider): Protocol[] {
  if (!initial) return ['openai']
  const sp = (initial as unknown as { supported_protocols?: Protocol[] }).supported_protocols
  if (Array.isArray(sp) && sp.length > 0) return sp
  const single = (initial as unknown as { protocol?: Protocol }).protocol
  if (single) return [single]
  return ['openai']
}

/**
 * 从 URL 推断提供商名称：取 hostname "中间那部分"。
 *  - api.baidu.com  → baidu
 *  - baidu.com      → baidu
 *  - api.openai.com → openai
 *  - localhost:8080 → localhost
 * 解析失败返回空串，调用方继续用兜底（空 name → 提交时也回退到这里）。
 */
export function inferNameFromBaseUrl(raw: string): string {
  const trimmed = raw.trim()
  if (!trimmed) return ''
  // 用 URL 解析失败时，回退手剥 scheme
  let host = ''
  try {
    const withScheme = /^https?:\/\//i.test(trimmed) ? trimmed : `https://${trimmed}`
    host = new URL(withScheme).hostname
  } catch {
    const m = trimmed.match(/^(?:https?:\/\/)?([^/:?#]+)/i)
    host = m ? m[1] : ''
  }
  if (!host) return ''
  const parts = host.split('.').filter(Boolean)
  if (parts.length <= 1) return host
  // 末段是 TLD（com / cn / org ...），倒数第二段就是"中间"。
  return parts[parts.length - 2]
}

export function ProviderFormDialog({ open, initial, onClose, onSubmit }: Props) {
  const { t } = useI18n()
  const [name, setName] = useState(initial?.name ?? '')
  const [protocols, setProtocols] = useState<Protocol[]>(resolveInitialProtocols(initial))
  const [baseUrl, setBaseUrl] = useState(initial?.base_url ?? '')
  const [apiKey, setApiKey] = useState(initial?.api_key ?? '')
  const [website, setWebsite] = useState(initial?.website ?? '')
  const [notes, setNotes] = useState(initial?.notes ?? '')
  const [submitting, setSubmitting] = useState(false)
  const [showApiKey, setShowApiKey] = useState(false)
  const [checkModelId, setCheckModelId] = useState('')
  const [checkReport, setCheckReport] = useState<TestReport | null>(null)
  const [checking, setChecking] = useState(false)
  // 模型列表 header：搜索框 query.
  const [modelSearch, setModelSearch] = useState('')
  // 「全部启用 / 全部停用」master 按钮的 pending 状态, 与已有 toggle 互不干扰.
  const [bulkToggling, setBulkToggling] = useState(false)

  // open / initial?.id 变化时把 form 字段从 initial 重新派生一次，
  // 否则因为组件一直常驻（useState 仅在 mount 时跑一次），
  // "新增" 会带上上次编辑残留，"编辑" 不会回显新选中的 provider。
  // 与 InstallationDialog.tsx L50-55 的模式保持一致。
  useEffect(() => {
    if (!open) return
    setName(initial?.name ?? '')
    setProtocols(resolveInitialProtocols(initial))
    setBaseUrl(initial?.base_url ?? '')
    // api_key 后端明文回填风险：编辑时不自动填回，强制用户重新输入
    setApiKey('')
    setWebsite(initial?.website ?? '')
    setNotes(initial?.notes ?? '')
    setSubmitting(false)
    setShowApiKey(false)
    setCheckModelId('')
    setCheckReport(null)
    setChecking(false)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, initial?.id])

  // 仅编辑模式才订阅模型列表与 fetch/test/toggle
  const providerId = initial?.id ?? null
  const { data: models = [] } = useProviderModels(providerId)
  const fetchMut = useFetchProviderModels()
  const toggleMut = useToggleProviderModel()
  const testMut = useTestProvider()

  function toggleProtocol(p: Protocol, checked: boolean) {
    setProtocols((prev) => {
      if (checked) {
        return prev.includes(p) ? prev : [...prev, p]
      }
      return prev.filter((x) => x !== p)
    })
  }

  /**
   * baseUrl onChange：用户没填过 name 时，随手帮他预填一份推断结果。
   * 用户一旦手改过 name 就不再覆盖（避免把"Claude 官方"冲掉）。
   */
  function handleBaseUrlChange(value: string) {
    setBaseUrl(value)
    if (!name) {
      const inferred = inferNameFromBaseUrl(value)
      if (inferred) setName(inferred)
    }
  }

  async function handleSubmit() {
    setSubmitting(true)
    try {
      // 兜底：name 仍为空时用 URL 推断的结果
      const finalName = name.trim() || inferNameFromBaseUrl(baseUrl)
      await onSubmit({
        name: finalName,
        supported_protocols: protocols,
        base_url: baseUrl,
        api_key: apiKey || undefined,
        website: website || undefined,
        notes: notes || undefined,
      })
    } finally {
      setSubmitting(false)
    }
  }

  async function handleCheck() {
    if (!providerId || !checkModelId) return
    setChecking(true)
    try {
      const r = await testMut.mutateAsync({ id: providerId, modelId: checkModelId })
      if (r) setCheckReport(r)
    } finally {
      setChecking(false)
    }
  }

  async function handleFetchModels() {
    if (!providerId) return
    await fetchMut.mutateAsync(providerId)
  }

  async function handleToggleModel(m: ProviderModel, enabled: boolean) {
    if (!providerId) return
    await toggleMut.mutateAsync({ id: providerId, modelId: m.model_id, enabled })
  }

  const enabledModels = models.filter((m) => m.enabled)
  const disabledModels = models.filter((m) => !m.enabled)
  // 搜索过滤：query (trim + lowercase) 对 label / model_id / owned_by 做包含匹配。
  // query 为空时不过滤。tab 暂未接能力分类, 所以始终返回当前 enabled / disabled 分组.
  const trimmedQuery = modelSearch.trim().toLowerCase()
  const matchesQuery = (m: ProviderModel) => {
    if (!trimmedQuery) return true
    const haystack = [m.label, m.model_id, m.owned_by].filter(Boolean).join(' ').toLowerCase()
    return haystack.includes(trimmedQuery)
  }
  const filteredEnabled = enabledModels.filter(matchesQuery)
  const filteredDisabled = disabledModels.filter(matchesQuery)
  const filteredAllCount = filteredEnabled.length + filteredDisabled.length
  const isEditing = !!initial

  /**
   * 「全部启用 / 全部停用」master 开关。
   *
   * target = `disabledModels.length === 0`：当前都已启用 → 显示"全部停用"，
   * 点击把 enabled 全设为 false；否则还有未启用的 → 显示"全部启用"，点击
   * 把 disabled 全设为 true。
   *
   * 用 `Promise.all` 并发触发每条 toggle：每条 mutation 自己独立调用
   * `set_provider_model_enabled`，react-query 会按 model_id 并发跑网络
   * 请求。失败不阻断其它行，但 partial 失败时缓存由 onSuccess 统一 invalidate，
   * 终态会反映最终 DB 状态。
   */
  const allEnabled = disabledModels.length === 0
  async function handleBulkToggle() {
    if (!providerId || models.length === 0) return
    setBulkToggling(true)
    try {
      const targets = allEnabled ? enabledModels : disabledModels
      const next = !allEnabled
      await Promise.all(
        targets.map((m) =>
          toggleMut.mutateAsync({ id: providerId, modelId: m.model_id, enabled: next }),
        ),
      )
    } finally {
      setBulkToggling(false)
    }
  }

  // 关闭时不渲染, 但 hooks 必须在条件之前全部跑完 (Rules of Hooks):
  // open=false 早返回会让后续 useState 在 open 切换时多跑, 触发
  // "Rendered more hooks than during the previous render" 警告.
  if (!open) return null

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50">
      <div className="flex h-[90vh] w-full max-w-2xl flex-col rounded-md border bg-background shadow-lg">
        {/* Header */}
        <div className="flex items-start justify-between border-b px-5 py-4">
          <div className="flex items-center gap-3">
            <div className="flex h-10 w-10 items-center justify-center rounded-md bg-gradient-to-br from-rose-500 to-orange-400 text-sm font-bold text-white">
              {(name || initial?.name || '?').slice(0, 2).toUpperCase()}
            </div>
            <div>
              <div className="flex items-center gap-2">
                <h3 className="text-base font-semibold">
                  {isEditing ? name || initial?.name : t('agentProvider.providers.editTitle')}
                </h3>
                <Info className="h-3.5 w-3.5 text-muted-foreground" />
              </div>
              {isEditing ? (
                <Badge tone="success" className="mt-1">
                  {t('agentProvider.providers.configuredCount', { count: models.length })}
                </Badge>
              ) : (
                <Badge tone="default" className="mt-1">
                  {t('agentProvider.providers.notConfigured')}
                </Badge>
              )}
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-md p-1 text-muted-foreground hover:bg-muted"
            aria-label={t('agentProvider.common.cancel')}
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Body */}
        <div className="flex-1 space-y-4 overflow-y-auto px-5 py-4">
          {/* API Key */}
          <div>
            <div className="mb-1 flex items-center justify-between">
              <label className="block text-sm font-medium">
                {t('agentProvider.providers.fields.apiKey')}
              </label>
              <button
                type="button"
                onClick={() => setShowApiKey((v) => !v)}
                className="text-xs text-muted-foreground hover:underline"
              >
                {showApiKey ? '隐藏' : '显示'}
              </button>
            </div>
            <Input
              type={showApiKey ? 'text' : 'password'}
              value={apiKey}
              onChange={(e) => setApiKey(e.target.value)}
              placeholder={t('agentProvider.providers.apiKeyPlaceholder')}
            />
          </div>

          {/* API 代理地址 */}
          <div>
            <label className="mb-1 block text-sm font-medium">
              {t('agentProvider.providers.fields.baseUrl')}
            </label>
            <Input
              value={baseUrl}
              onChange={(e) => handleBaseUrlChange(e.target.value)}
              placeholder="https://your-api-endpoint.com/v1"
            />
            <p className="mt-1 text-xs text-muted-foreground">
              {t('agentProvider.providers.baseUrlHint')}
            </p>
          </div>

          {/* 连通性检查（仅编辑模式） */}
          {isEditing && (
            <div>
              <label className="mb-1 block text-sm font-medium">
                {t('agentProvider.providers.checkTitle')}
              </label>
              <p className="mb-2 text-xs text-muted-foreground">
                {t('agentProvider.providers.checkHint')}
              </p>
              <div className="flex items-center gap-2">
                <select
                  value={checkModelId}
                  onChange={(e) => setCheckModelId(e.target.value)}
                  className="flex-1 rounded-md border bg-background px-2 py-1 text-sm"
                  disabled={enabledModels.length === 0}
                >
                  <option value="">
                    {enabledModels.length === 0
                      ? '（暂无已启用模型）'
                      : '请选择模型…'}
                  </option>
                  {enabledModels.map((m) => (
                    <option key={m.id} value={m.model_id}>
                      {m.label ?? m.model_id}
                    </option>
                  ))}
                </select>
                <Button
                  variant="outline"
                  size="sm"
                  onClick={handleCheck}
                  disabled={!checkModelId || checking}
                >
                  {checking
                    ? t('agentProvider.common.loading')
                    : t('agentProvider.providers.checkButton')}
                </Button>
              </div>
              {checkReport && (
                <div className="mt-2 rounded-md border p-2 text-xs">
                  {checkReport.error ? (
                    <div className="text-rose-500">
                      {t('agentProvider.providers.checkFail', { error: checkReport.error })}
                    </div>
                  ) : (
                    <div className="text-emerald-600 dark:text-emerald-400">
                      {t('agentProvider.providers.checkOk', { ms: checkReport.latency_ms })}
                    </div>
                  )}
                  <div className="mt-1 text-muted-foreground">
                    list_ok: {String(checkReport.list_ok)} · chat_ok:{' '}
                    {String(checkReport.chat_ok)}
                  </div>
                </div>
              )}
            </div>
          )}

          {/* 二级字段：名称 / 协议 / 官网 / 备注（与其他字段一样平铺，不再使用折叠区） */}
          <div>
            <label className="mb-1 block text-sm font-medium">
              {t('agentProvider.providers.fields.name')}
            </label>
            <Input
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="留空将自动从请求地址域名推断"
            />
          </div>
          <div>
            <label className="mb-1 block text-sm font-medium">
              {t('agentProvider.providers.fields.supportedProtocols')}
            </label>
            <div className="grid grid-cols-3 gap-2 rounded-md border p-2">
              {ALL_PROTOCOLS.map((p) => (
                <label key={p} className="flex items-center gap-2 text-xs">
                  <input
                    type="checkbox"
                    checked={protocols.includes(p)}
                    onChange={(e) => toggleProtocol(p, e.target.checked)}
                  />
                  <span className="capitalize">{p}</span>
                </label>
              ))}
            </div>
          </div>
          <div>
            <label className="mb-1 block text-sm font-medium">
              {t('agentProvider.providers.fields.website')}
            </label>
            <div className="flex items-center gap-2">
              <Input
                value={website ?? ''}
                onChange={(e) => setWebsite(e.target.value)}
                placeholder="https://example.com"
              />
              {website && (
                <a
                  href={website}
                  target="_blank"
                  rel="noreferrer"
                  className="text-muted-foreground hover:text-primary"
                >
                  <ExternalLink className="h-4 w-4" />
                </a>
              )}
            </div>
          </div>
          {/* 模型列表（仅编辑模式） */}
          {isEditing && (
            <div>
              {/* Header 第一行: 标题 + 搜索框 + 拉取按钮 (+).
                  拉取按钮从「获取模型列表」文字按钮压缩成 + 号, 与截图一致. */}
              <div className="mb-2 flex items-center gap-2">
                <div className="text-sm font-medium">
                  {t('agentProvider.providers.modelsTitle')}{' '}
                  <span className="text-xs text-muted-foreground">({models.length})</span>
                </div>
                <div className="relative ml-auto w-2/5">
                  <Input
                    value={modelSearch}
                    onChange={(e) => setModelSearch(e.target.value)}
                    placeholder={t('agentProvider.providers.searchPlaceholder')}
                    className="h-8 pr-8 text-xs"
                  />
                  {modelSearch && (
                    <button
                      type="button"
                      onClick={() => setModelSearch('')}
                      className="absolute right-2 top-1/2 -translate-y-1/2 text-muted-foreground hover:text-foreground"
                      aria-label="清空搜索"
                    >
                      <X className="h-3.5 w-3.5" />
                    </button>
                  )}
                </div>
                <button
                  type="button"
                  onClick={handleFetchModels}
                  disabled={fetchMut.isPending}
                  title={t('agentProvider.providers.fetchModels')}
                  className="flex h-8 w-8 items-center justify-center rounded-md border text-muted-foreground transition-colors hover:border-emerald-500 hover:text-emerald-600 disabled:cursor-not-allowed disabled:opacity-50"
                >
                  {fetchMut.isPending ? (
                    <span className="text-[10px]">···</span>
                  ) : (
                    <Plus className="h-4 w-4" />
                  )}
                </button>
              </div>

              {/* Header 第二行: 左侧小标签, 右侧 master 按钮 (仅一个, 不再有 tab 与装饰按钮). */}
              {models.length > 0 && (
                <div className="mb-2 flex items-center justify-between border-b pb-1">
                  <div className="px-3 text-xs font-medium text-muted-foreground">
                    {t('agentProvider.providers.tabs.all')}{' '}
                    <span className="text-xs text-muted-foreground">({models.length})</span>
                  </div>
                  <div className="flex items-center gap-1">
                    <button
                      type="button"
                      onClick={handleBulkToggle}
                      disabled={bulkToggling}
                      className="rounded-md border px-2 py-0.5 text-xs text-muted-foreground transition-colors hover:border-emerald-500 hover:text-emerald-600 disabled:cursor-not-allowed disabled:opacity-50"
                    >
                      {bulkToggling
                        ? t('agentProvider.common.loading')
                        : allEnabled
                          ? t('agentProvider.providers.disableAll')
                          : t('agentProvider.providers.enableAll')}
                    </button>
                  </div>
                </div>
              )}

              {models.length === 0 ? (
                <p className="rounded-md border p-3 text-xs text-muted-foreground">
                  {t('agentProvider.providers.modelsEmpty')}
                </p>
              ) : filteredAllCount === 0 ? (
                <p className="rounded-md border p-3 text-xs text-muted-foreground">
                  {t('agentProvider.providers.noMatches')}
                </p>
              ) : (
                <div className="space-y-3">
                  {/* 已启用 */}
                  {filteredEnabled.length > 0 && (
                    <div>
                      <div className="mb-1 text-xs font-medium text-muted-foreground">
                        {t('agentProvider.providers.enabledCount', {
                          count: filteredEnabled.length,
                        })}
                      </div>
                      <ul className="space-y-1">
                        {filteredEnabled.map((m) => (
                          <li
                            key={m.id}
                            className="flex items-center justify-between rounded-md border px-3 py-2"
                          >
                            <div className="flex items-center gap-2">
                              <div className="flex h-7 w-7 items-center justify-center rounded-full bg-gradient-to-br from-rose-500 to-orange-400 text-[10px] font-bold text-white">
                                {(m.label ?? m.model_id).slice(0, 2).toUpperCase()}
                              </div>
                              <div>
                                <div className="text-sm font-medium">
                                  {m.label ?? m.model_id}
                                </div>
                                <div className="text-xs text-muted-foreground">
                                  {m.owned_by ?? m.model_id}
                                </div>
                              </div>
                            </div>
                            <button
                              type="button"
                              role="switch"
                              aria-checked={m.enabled}
                              onClick={() => handleToggleModel(m, !m.enabled)}
                              disabled={toggleMut.isPending}
                              className="relative h-5 w-9 rounded-full bg-emerald-500 transition-colors disabled:opacity-50"
                            >
                              <span className="absolute right-0.5 top-0.5 h-4 w-4 rounded-full bg-white shadow" />
                            </button>
                          </li>
                        ))}
                      </ul>
                    </div>
                  )}

                  {/* 未启用 */}
                  {filteredDisabled.length > 0 && (
                    <div>
                      <div className="mb-1 text-xs font-medium text-muted-foreground">
                        {t('agentProvider.providers.disabledCount', {
                          count: filteredDisabled.length,
                        })}
                      </div>
                      <ul className="space-y-1">
                        {filteredDisabled.map((m) => (
                          <li
                            key={m.id}
                            className="flex items-center justify-between rounded-md border px-3 py-2 opacity-60"
                          >
                            <div className="flex items-center gap-2">
                              <div className="flex h-7 w-7 items-center justify-center rounded-full bg-muted text-[10px] font-bold text-muted-foreground">
                                {(m.label ?? m.model_id).slice(0, 2).toUpperCase()}
                              </div>
                              <div>
                                <div className="text-sm font-medium">
                                  {m.label ?? m.model_id}
                                </div>
                                <div className="text-xs text-muted-foreground">
                                  {m.owned_by ?? m.model_id}
                                </div>
                              </div>
                            </div>
                            <button
                              type="button"
                              role="switch"
                              aria-checked={m.enabled}
                              onClick={() => handleToggleModel(m, !m.enabled)}
                              disabled={toggleMut.isPending}
                              className="relative h-5 w-9 rounded-full bg-muted transition-colors disabled:opacity-50"
                            >
                              <span className="absolute left-0.5 top-0.5 h-4 w-4 rounded-full bg-white shadow" />
                            </button>
                          </li>
                        ))}
                      </ul>
                    </div>
                  )}
                </div>
              )}
            </div>
          )}
        </div>

        {/* Footer */}
        <div className="flex justify-end gap-2 border-t px-5 py-3">
          <Button variant="ghost" onClick={onClose} disabled={submitting}>
            {t('agentProvider.common.cancel')}
          </Button>
          <Button
            onClick={handleSubmit}
            disabled={submitting || !baseUrl || protocols.length === 0 || !(name.trim() || inferNameFromBaseUrl(baseUrl))}
          >
            {t('agentProvider.common.save')}
          </Button>
        </div>
      </div>
    </div>
  )
}