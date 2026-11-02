// web/src/features/agent-provider/ProviderFormDialog.tsx
import { useEffect, useRef, useState } from 'react'
import { X, ExternalLink, Info, Plus, RefreshCw } from 'lucide-react'
import type { NewProvider, Protocol, Provider, ProviderModel, TestReport } from './types'
import { Button } from '../../components/ui/button'
import { Input } from '../../components/ui/input'
import { Badge } from '../../components/ui/badge'
import {
  useProviderModels,
  useFetchProviderModels,
  useAddProviderModel,
  useToggleProviderModel,
  useTestProvider,
} from './hooks/useProviders'
import { useI18n } from '../../i18n'

interface Props {
  open: boolean
  /**
   * dialog 当前模式：
   *  - 'create'    空白新增
   *  - 'edit'      编辑现有 provider（initial 必填，保存走 update）
   *  - 'duplicate' 从现有 provider 预填生成新 provider（initial 必填，
   *                 name 默认加 "-副本" 后缀，保存走 create，不修改源）
   * 用显式模式而非从 initial 推断行为，是为了避免 "复制" 和 "编辑" 都
   * 传同一个 Provider 实例时混淆意图。
   */
  mode: 'create' | 'edit' | 'duplicate'
  initial?: Provider
  onClose: () => void
  /**
   * 编辑模式可返回 undefined；新增 / 复制模式应返回后端落库后的 Provider,
   * dialog 内部据此切到「已保存」视图, 启用模型列表/测试区段.
   *
   * updateId 用于区分「首次创建」与「二次保存走更新」：
   *   - 编辑模式: 传 `initial.id`（父组件会走 updateMut + 关闭 dialog）
   *   - 新增 / 复制模式: 首次保存不传（走 createMut）；保存过一次后，
   *     dialog 内部已记下 createdProvider, 后续保存把 `createdProvider.id`
   *     传进来走 updateMut, 避免重复创建新行.
   */
  onSubmit: (req: NewProvider, updateId?: string) => Promise<Provider | undefined>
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

export function ProviderFormDialog({ open, mode, initial, onClose, onSubmit }: Props) {
  const { t } = useI18n()
  // 官方 provider 现在也是可编辑的 DB 行 —— 不再 early return null.
  const isOfficial = (initial?.kind ?? 'custom') === 'official'
  const [name, setName] = useState(initial?.name ?? '')
  // 前端只支持单选协议: 但后端 `supported_protocols` 仍是数组,
  // 保存时再把单值包成单元素数组, 避免改后端 schema.
  const [protocol, setProtocol] = useState<Protocol>(resolveInitialProtocols(initial)[0])
  const [baseUrl, setBaseUrl] = useState(initial?.base_url ?? '')
  const [apiKey, setApiKey] = useState(initial?.api_key ?? '')
  const [website, setWebsite] = useState(initial?.website ?? '')
  const [notes, setNotes] = useState(initial?.notes ?? '')
  const [submitting, setSubmitting] = useState(false)
  const [showApiKey, setShowApiKey] = useState(false)
  const [checkModelId, setCheckModelId] = useState('')
  const [checkReport, setCheckReport] = useState<TestReport | null>(null)
  const [checking, setChecking] = useState(false)
  // 新增流程: 保存拿到落库结果后, dialog 内部用此 state 切到「已保存」视图.
  // 不走 Props.initial —— 否则 useEffect 依赖 [open, initial?.id] 变化会
  // 把用户刚填的字段全部清空 (name/baseUrl/apiKey...). 关闭 dialog 时
  // 由 open=false 分支统一重置.
  const [createdProvider, setCreatedProvider] = useState<Provider | null>(null)

  // 模型列表 header：搜索框 query.
  const [modelSearch, setModelSearch] = useState('')
  // 「全部启用 / 全部停用」master 按钮的 pending 状态, 与已有 toggle 互不干扰.
  const [bulkToggling, setBulkToggling] = useState(false)

  // 手动新增单条模型: inline 面板状态.
  // 与 fetch-models 走的批量刷新按钮解耦, 用户点 "+" 时独立展开.
  const [addOpen, setAddOpen] = useState(false)
  const [addModelId, setAddModelId] = useState('')
  const [addLabel, setAddLabel] = useState('')
  // 默认 openai — 与后端启发式"非 claude/gemini → openai"对齐, 也是国内 provider 最常见的协议.
  const [addProtocol, setAddProtocol] = useState<Protocol>('openai')
  // 默认 false: 用户场景是"先添加再决定启用", 与后端 add_model 接收的默认一致.
  const [addEnabled, setAddEnabled] = useState(false)
  // 展示后端错误 (409 冲突 / 400 协议防呆 / 其他).
  const [addError, setAddError] = useState<string | null>(null)
  // 批量拉取模型失败的错误 (Key 错 / 地址不通 / 上游 Bad Gateway) ——
  // 不再走右上角 toast, 展示在"模型列表"标题下方.
  const [fetchError, setFetchError] = useState<string | null>(null)

  // open / initial?.id / mode 变化时把 form 字段从 initial 重新派生一次，
  // 否则因为组件一直常驻（useState 仅在 mount 时跑一次），
  // "新增" 会带上上次编辑残留，"编辑" 不会回显新选中的 provider。
  // 与 InstallationDialog.tsx L50-55 的模式保持一致。
  //
  // mode 参与依赖：复制 / 新增 / 编辑 三种模式之间切换时,
  // 字段回填策略不同（特别是 name 是否加 "-副本" 后缀）。
  useEffect(() => {
    if (!open) return
    const baseName = initial?.name ?? ''
    // 复制模式：name 自动加 "-副本" 后缀, 让用户一眼分辨新旧两条.
    setName(mode === 'duplicate' ? `${baseName} -副本` : baseName)
    setProtocol(resolveInitialProtocols(initial)[0])
    setBaseUrl(initial?.base_url ?? '')
    // 编辑 / 复制模式回显已保存的 api_key（默认隐藏，用户点"显示"查看）.
    // 新增模式 initial 为 undefined → apiKey 留空, 与历史行为一致.
    setApiKey(initial?.api_key ?? '')
    setWebsite(initial?.website ?? '')
    setNotes(initial?.notes ?? '')
    setSubmitting(false)
    setShowApiKey(false)
    setCheckModelId('')
    setCheckReport(null)
    setChecking(false)
    // 关闭时同步清空 inline 新增面板的 state, 防止下一次打开带残留.
    setAddOpen(false)
    setAddModelId('')
    setAddLabel('')
    setAddProtocol('openai')
    setAddEnabled(false)
    setAddError(null)
    setFetchError(null)
    // 新增流程创建的 provider 由 dialog 内部维护; open 变化时清空,
    // 防止「保存后关闭 → 再次打开新增」残留上次的 id.
    setCreatedProvider(null)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, initial?.id, mode])

  // 模型区段始终渲染, 但所有依赖 providerId 的操作 (fetch / add / toggle /
  // test) 在新增 / 复制模式下 providerId=null 时不能发起请求 —— useProviderModels
  // 内部 `enabled: !!providerId` 已自然屏蔽, 这里只需把按钮 disabled.
  //
  // 关键: providerId 取自"派生 Provider". 新增 / 复制模式下保存成功后父组件
  // onSubmit 返回落库的 Provider, dialog 用 createdProvider 接管, 这样
  // 既不污染 Props.initial (避免 useEffect 清空用户字段), 也能让模型
  // 区段立刻拿到 id 启用.
  //
  // **复制模式必须只用 createdProvider.id, 不能用 initial.id** —— 否则
  // 模型区段会用源 provider 的 id 发起请求, 把源 provider 的模型列表
  // 渲染到新 dialog 上, 且 fetch / test 操作会写到源 provider 上.
  const providerId =
    mode === 'edit'
      ? initial?.id ?? null
      : createdProvider?.id ?? null
  const { data: models = [] } = useProviderModels(providerId)
  const fetchMut = useFetchProviderModels()
  const addMut = useAddProviderModel()
  const toggleMut = useToggleProviderModel()
  const testMut = useTestProvider()

  // 新增 / 复制模式 → 保存成功后 providerId 从 null 翻成有值, 触发一次自动
  // fetch-models, 让用户立刻看到上游模型列表 (无需手动点刷新图标).
  // 编辑模式打开时 prevProviderIdRef 初始化为 initial?.id, 跳过首次触发.
  // 复制模式必须从 null 开始, 否则首屏不会触发自动 fetch.
  const prevProviderIdRef = useRef<string | null>(
    mode === 'edit' ? initial?.id ?? null : null
  )
  useEffect(() => {
    const newId = providerId
    if (!prevProviderIdRef.current && newId) {
      fetchMut.mutate(newId)
    }
    prevProviderIdRef.current = newId
    // 仅在 providerId 变化时判断; fetchMut 是稳定引用, 不参与依赖.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [providerId])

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
      // 编辑模式：传 initial.id 让父组件走 updateMut + 关闭 dialog.
      // 新增 / 复制模式：首次保存 createdProvider 为 null, 不传 id (走 create);
      // 后续保存把已落库的 id 透传出去, 父组件走 update, 避免每次保存都新增一行.
      const updateId =
        mode === 'edit' ? initial?.id : createdProvider?.id
      const result = await onSubmit(
        {
          name: finalName,
          // 后端 `supported_protocols` 仍是数组 — 前端单选, 保存时包成单元素数组,
          // 避免触碰后端 schema.
          supported_protocols: [protocol],
          base_url: baseUrl,
          api_key: apiKey || undefined,
          website: website || undefined,
          notes: notes || undefined,
        },
        updateId,
      )
      // 新增模式: 父组件返回落库后的 Provider, dialog 切到「已保存」视图.
      // 编辑模式父组件返回 undefined, 此处忽略.
      if (result) setCreatedProvider(result)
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
    // 失败不再右上角 toast: 用 mutateAsync 捕获, 把错误落到 fetchError,
    // 展示在"模型列表"标题下方 (成功 / 重新拉取时先清空).
    setFetchError(null)
    try {
      await fetchMut.mutateAsync(providerId)
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e)
      setFetchError(t('agentProvider.providers.fetchModelsFailed', { error: msg }))
    }
  }

  /**
   * 手动新增单条模型。
   * 错误码映射：
   * - 409 → "该 model_id 已存在"
   * - 400 → 后端 message（若有），否则用本地化兜底文案
   * - 其他 → 通用失败文案
   *
   * 注意：fetch 抛错时 react-query 会把 axios 错误包成 `AxiosError`，
   * `err.response.status` 是真正的 HTTP 状态码；这里做兼容降级（直接读
   * `.status` / `.response?.status`），不强制依赖具体网络库。
   */
  async function handleAddModel() {
    if (!providerId) return
    const trimmedId = addModelId.trim()
    if (!trimmedId) {
      setAddError(t('agentProvider.providers.addErrorBadRequest', { error: 'model_id is required' }))
      return
    }
    setAddError(null)
    const trimmedLabel = addLabel.trim()
    try {
      await addMut.mutateAsync({
        id: providerId,
        req: {
          model_id: trimmedId,
          label: trimmedLabel || undefined,
          protocol: addProtocol,
          enabled: addEnabled,
        },
      })
      // 成功：清空面板, 关闭.
      setAddOpen(false)
      setAddModelId('')
      setAddLabel('')
      setAddProtocol('openai')
      setAddEnabled(false)
      setAddError(null)
    } catch (err: unknown) {
      // 提取状态码, 兼容 axios / fetch wrapper.
      const status =
        (err as { response?: { status?: number }; status?: number })?.response?.status ??
        (err as { status?: number })?.status
      const msg =
        (err as { response?: { data?: { error?: string } }; message?: string })?.response?.data
          ?.error ?? (err as { message?: string })?.message
      if (status === 409) {
        setAddError(t('agentProvider.providers.addErrorConflict'))
      } else if (status === 400) {
        setAddError(
          t('agentProvider.providers.addErrorBadRequest', { error: msg ?? 'bad request' }),
        )
      } else {
        setAddError(t('agentProvider.providers.addErrorGeneric'))
      }
    }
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
  // header 状态徽标 + title 文案分两种：
//   - true  → 显示当前 name + 已配置 {count} (用户已经在编辑或刚刚保存)
//   - false → 显示 "提供商设置" + 未配置 (新增/复制尚未保存)
//
// 复制模式即使 initial 有值, 也按"新增"显示 — 避免让用户误以为这是已有 provider.
// 创建模式保存成功后 createdProvider 接管, 翻成 true.
const isEditing = mode === 'edit' || (mode === 'create' && !!createdProvider)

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
            <div className="flex h-9 w-10 items-center justify-center rounded-md bg-gradient-to-br from-rose-500 to-orange-400 text-xs font-bold text-white">
              {(name || initial?.name || '?').slice(0, 2).toUpperCase()}
            </div>
            <div>
              <div className="flex items-center gap-2">
                <h3 className="text-sm font-semibold">
                  {isEditing ? name || initial?.name : t('agentProvider.providers.editTitle')}
                </h3>
                {isOfficial && (
                  <Badge tone="default">
                    {t('agentProvider.providers.kind.official')}
                  </Badge>
                )}
                <Info className="h-3.5 w-3.5 text-muted-foreground" />
              </div>
              {mode === 'duplicate' && initial?.name ? (
                <p className="mt-1 text-xs text-muted-foreground">
                  {t('agentProvider.providers.duplicateFromHint', { name: initial.name })}
                </p>
              ) : isEditing ? (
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
            <X className="h-3.5 w-3.5" />
          </button>
        </div>

        {/* Body */}
        <div className="flex-1 space-y-4 overflow-y-auto px-5 py-4">
          {/* API 代理地址 */}
          <div>
            <label className="mb-1 block text-xs font-medium">
              {t('agentProvider.providers.fields.baseUrl')}
            </label>
            <Input className="h-8 text-xs"
              value={baseUrl}
              onChange={(e) => handleBaseUrlChange(e.target.value)}
              placeholder="https://your-api-endpoint.com/v1"
            />
            <p className="mt-1 text-xs text-muted-foreground">
              {t('agentProvider.providers.baseUrlHint')}
            </p>
          </div>

          {/* API Key */}
          <div>
            <div className="mb-1 flex items-center justify-between">
              <label className="block text-xs font-medium">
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
            <Input className="h-8 text-xs"
              type={showApiKey ? 'text' : 'password'}
              value={apiKey}
              onChange={(e) => setApiKey(e.target.value)}
              placeholder={t('agentProvider.providers.apiKeyPlaceholder')}
            />
          </div>

          {/* 连通性检查 — 始终渲染; 无 providerId 时按钮禁用 + 提示条 */}
          <div>
            <label className="mb-1 block text-xs font-medium">
              {t('agentProvider.providers.checkTitle')}
            </label>
            <p className="mb-2 text-xs text-muted-foreground">
              {t('agentProvider.providers.checkHint')}
            </p>
            <div className="flex items-center gap-2">
              <select
                value={checkModelId}
                onChange={(e) => setCheckModelId(e.target.value)}
                className="flex h-9 flex-1 rounded-md border bg-background px-3 text-xs focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 disabled:cursor-not-allowed disabled:opacity-50"
                disabled={!providerId || enabledModels.length === 0}
              >
                <option value="">
                  {!providerId
                    ? t('agentProvider.providers.disabledUntilSaved')
                    : enabledModels.length === 0
                      ? '（暂无已启用模型）'
                      : '请选择模型…'}
                </option>
                {enabledModels.map((m) => (
                  <option key={m.id} value={m.model_id}>
                    {m.label ?? m.model_id}
                  </option>
                ))}
              </select>
              <button
                type="button"
                onClick={handleCheck}
                disabled={!providerId || !checkModelId || checking}
                className="h-9 rounded-md border px-4 text-xs transition-colors hover:border-emerald-500 hover:text-emerald-600 disabled:cursor-not-allowed disabled:opacity-50"
              >
                {checking
                  ? t('agentProvider.common.loading')
                  : t('agentProvider.providers.checkButton')}
              </button>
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

          {/* 二级字段：名称 / 协议 / 官网 / 备注（与其他字段一样平铺，不再使用折叠区） */}
          <div>
            <label className="mb-1 block text-xs font-medium">
              {t('agentProvider.providers.fields.name')}
            </label>
            <Input className="h-8 text-xs"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="留空将自动从请求地址域名推断"
            />
          </div>
          <div>
            <label className="mb-1 block text-xs font-medium">
              {t('agentProvider.providers.fields.supportedProtocols')}
            </label>
            <div className="grid grid-cols-3 gap-2 rounded-md border p-2">
              {ALL_PROTOCOLS.map((p) => (
                <label key={p} className="flex items-center gap-2 text-xs">
                  <input
                    type="radio"
                    name="provider-protocol"
                    value={p}
                    checked={protocol === p}
                    onChange={() => setProtocol(p)}
                  />
                  <span className="capitalize">{p}</span>
                </label>
              ))}
            </div>
          </div>
          <div>
            <label className="mb-1 block text-xs font-medium">
              {t('agentProvider.providers.fields.website')}
            </label>
            <div className="flex items-center gap-2">
              <Input className="h-8 text-xs"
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
                  <ExternalLink className="h-3.5 w-3.5" />
                </a>
              )}
            </div>
          </div>
          {/* 模型列表 — 始终渲染; 无 providerId 时按钮禁用 + 顶部提示条 */}
          <div>
            {!providerId && (
              <p className="mb-2 rounded-md border border-dashed bg-muted/30 p-2 text-xs text-muted-foreground">
                {t('agentProvider.providers.newProviderModelsHint')}
              </p>
            )}
              {/* Header 第一行: 标题 + 搜索框 + 两个图标按钮.
                  左侧 RefreshCw → 批量拉取 (handleFetchModels).
                  右侧 Plus → 展开 inline 新增单条面板 (setAddOpen). */}
              <div className="mb-2 flex items-center gap-2">
                <div className="text-xs font-medium">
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
                <div className="flex items-center gap-1">
                  {/* 刷新: 批量从 provider 接口拉取模型列表 */}
                  <button
                    type="button"
                    onClick={handleFetchModels}
                    disabled={!providerId || fetchMut.isPending}
                    title={
                      providerId
                        ? t('agentProvider.providers.refreshModels')
                        : t('agentProvider.providers.disabledUntilSaved')
                    }
                    className="flex h-8 w-8 items-center justify-center rounded-md border text-muted-foreground transition-colors hover:border-emerald-500 hover:text-emerald-600 disabled:cursor-not-allowed disabled:opacity-50"
                  >
                    {fetchMut.isPending ? (
                      <span className="text-[10px]">···</span>
                    ) : (
                      <RefreshCw className="h-3.5 w-3.5" />
                    )}
                  </button>
                  {/* 新增: 展开 inline 面板手动加一条模型 */}
                  <button
                    type="button"
                    onClick={() => {
                      setAddOpen((v) => !v)
                      setAddError(null)
                    }}
                    disabled={!providerId || addMut.isPending}
                    title={
                      providerId
                        ? t('agentProvider.providers.addModel')
                        : t('agentProvider.providers.disabledUntilSaved')
                    }
                    className="flex h-8 w-8 items-center justify-center rounded-md border text-muted-foreground transition-colors hover:border-emerald-500 hover:text-emerald-600 disabled:cursor-not-allowed disabled:opacity-50"
                  >
                    <Plus className="h-3.5 w-3.5" />
                  </button>
                </div>
              </div>

              {/* 批量拉取模型失败: 展示在"模型列表"标题下方 (替代右上角 toast). */}
              {fetchError && (
                <div className="mb-2 rounded-md border border-rose-300 bg-rose-50 px-3 py-2 text-xs text-rose-600 dark:border-rose-500/40 dark:bg-rose-500/10 dark:text-rose-400">
                  {fetchError}
                </div>
              )}

              {/* inline 新增单条模型面板 (非 Modal, 避免与外层 Dialog 嵌套). */}
              {addOpen && providerId && (
                <div className="mb-3 rounded-md border bg-muted/30 p-3 space-y-2">
                  <div className="flex items-center justify-between">
                    <div className="text-xs font-medium">
                      {t('agentProvider.providers.addModelTitle')}
                    </div>
                    <button
                      type="button"
                      onClick={() => {
                        setAddOpen(false)
                        setAddError(null)
                      }}
                      className="rounded-md p-1 text-muted-foreground hover:bg-muted"
                      aria-label={t('agentProvider.common.cancel')}
                    >
                      <X className="h-3.5 w-3.5" />
                    </button>
                  </div>
                  <div className="flex flex-col gap-1">
                    <label className="text-xs text-muted-foreground">
                      {t('agentProvider.providers.modelId')}
                    </label>
                    <Input
                      value={addModelId}
                      onChange={(e) => setAddModelId(e.target.value)}
                      placeholder={t('agentProvider.providers.modelIdPlaceholder')}
                      className="h-8 text-xs"
                      autoFocus
                    />
                  </div>
                  <div className="flex flex-col gap-1">
                    <label className="text-xs text-muted-foreground">
                      {t('agentProvider.providers.fields.name')}
                    </label>
                    <Input
                      value={addLabel}
                      onChange={(e) => setAddLabel(e.target.value)}
                      placeholder={t('agentProvider.providers.labelPlaceholder')}
                      className="h-8 text-xs"
                    />
                  </div>
                  <div className="flex items-end gap-3">
                    <div className="flex flex-1 flex-col gap-1">
                      <label className="text-xs text-muted-foreground">
                        {t('agentProvider.providers.fields.supportedProtocols')}
                      </label>
                      <select
                        value={addProtocol}
                        onChange={(e) => setAddProtocol(e.target.value as Protocol)}
                        className="h-8 rounded-md border bg-background px-2 text-xs"
                      >
                        {ALL_PROTOCOLS.map((p) => (
                          <option key={p} value={p}>
                            {p}
                          </option>
                        ))}
                      </select>
                    </div>
                    <label className="flex items-center gap-1.5 text-xs">
                      <input
                        type="checkbox"
                        checked={addEnabled}
                        onChange={(e) => setAddEnabled(e.target.checked)}
                      />
                      <span>{t('agentProvider.providers.enableAfterAdd')}</span>
                    </label>
                  </div>
                  {addError && (
                    <div className="text-xs text-rose-500 dark:text-rose-400">{addError}</div>
                  )}
                  <div className="flex justify-end gap-2 pt-1">
                    <button
                      type="button"
                      onClick={() => {
                        setAddOpen(false)
                        setAddError(null)
                      }}
                      disabled={addMut.isPending}
                      className="rounded-md border px-3 py-1 text-xs text-muted-foreground transition-colors hover:border-emerald-500 hover:text-emerald-600 disabled:cursor-not-allowed disabled:opacity-50"
                    >
                      {t('agentProvider.common.cancel')}
                    </button>
                    <button
                      type="button"
                      onClick={handleAddModel}
                      disabled={addMut.isPending || !addModelId.trim()}
                      className="rounded-md border border-emerald-500 px-3 py-1 text-xs text-emerald-600 transition-colors hover:bg-emerald-500 hover:text-white disabled:cursor-not-allowed disabled:opacity-50"
                    >
                      {addMut.isPending
                        ? t('agentProvider.common.loading')
                        : t('agentProvider.providers.confirmAdd')}
                    </button>
                  </div>
                </div>
              )}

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
                      className="rounded-md border px-2 py-1 text-xs text-muted-foreground transition-colors hover:border-emerald-500 hover:text-emerald-600 disabled:cursor-not-allowed disabled:opacity-50"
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
                  {providerId
                    ? t('agentProvider.providers.modelsEmpty')
                    : t('agentProvider.providers.newProviderModelsHint')}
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
                                <div className="text-xs font-medium">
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
                              <span className="absolute right-0.5 top-0.5 h-3.5 w-3.5 rounded-full bg-white shadow" />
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
                                <div className="text-xs font-medium">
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
                              <span className="absolute left-0.5 top-0.5 h-3.5 w-3.5 rounded-full bg-white shadow" />
                            </button>
                          </li>
                        ))}
                      </ul>
                    </div>
                  )}
                </div>
              )}
            </div>
        </div>

        {/* Footer */}
        <div className="flex justify-end gap-2 border-t px-5 py-3">
          <Button className="h-8 px-2.5 text-xs" variant="ghost" onClick={onClose} disabled={submitting}>
          {mode !== 'edit' && !createdProvider
              ? t('agentProvider.common.cancel')
              : t('agentProvider.common.close')}
          </Button>
          <Button className="h-8 px-2.5 text-xs"
            onClick={handleSubmit}
            disabled={submitting || !baseUrl || !protocol || !(name.trim() || inferNameFromBaseUrl(baseUrl))}
          >
            {/*
              底部保存按钮文案按"是否新建未保存"切换：
              - 新增 / 复制模式下 createdProvider 仍为 null 时, 强调"保存后才会拉模型", 用 saveAndLoadModels;
              - 已落库后（编辑模式天然命中）恢复短文案"保存"。
              这样用户第一次保存前后, 按钮自我解释行为, 不用再额外解释为何
              模型列表会随后自动展开。
            */}
            {mode !== 'edit' && !createdProvider
              ? t('agentProvider.common.saveAndLoadModels')
              : t('agentProvider.common.save')}
          </Button>
        </div>
      </div>
    </div>
  )
}