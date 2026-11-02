// web/src/features/agent-provider/AgentSettingsDialog.tsx
import { useEffect, useMemo, useState, type ReactNode } from 'react'
import { useQuery } from '@tanstack/react-query'
import ChevronDown from 'lucide-react/dist/esm/icons/chevron-down'
import ChevronRight from 'lucide-react/dist/esm/icons/chevron-right'
import { Dialog } from '../../components/ui/dialog'
import { Button } from '../../components/ui/button'
import { Badge } from '../../components/ui/badge'
import { useI18n } from '../../i18n'
import { getPlatformInfo } from '../../lib/api'
import { pushToast } from '../../lib/toast'
import { useProviders, useProviderModels } from './hooks/useProviders'
import { useBinding, useMappings } from './hooks/useBindings'
import { useAgentConfigs } from './hooks/useAgents'
import { useCredentialsList } from './hooks/useCredentialsList'
import { usePreviewBinding } from './hooks/usePreview'
import { useMultiUserApply } from './hooks/useMultiUserApply'
import { UserMultiSelect } from './UserMultiSelect'
import { RenderedPreview } from './RenderedPreview'
import { supportedProtocols } from './ProvidersPanel'
import { AgentConfigEditor } from './AgentConfigEditor'
import {
  AgentMappingsEditor,
  ROLE_KEYS,
  emptyRoleMappings,
  type RoleMappings,
} from './AgentMappingsEditor'
import type { Agent, Protocol, Provider, RenderedFile, RoleMappingInput } from './types'

interface Props {
  open: boolean
  agentId: string | null
  /** 当前 agent 的元数据，用于在 title 中展示 display_name。 */
  agent: Agent | null
  onClose: () => void
}

export function AgentSettingsDialog({ open, agentId, agent, onClose }: Props) {
  const { t } = useI18n()
  const { data: providers = [] } = useProviders()
  const { data: binding } = useBinding(agentId)
  const { data: configs = [], refetch: refetchConfigs } = useAgentConfigs(agentId)
  const { data: mappingsData, refetch: refetchMappings } = useMappings(agentId)
  const { data: credResp } = useCredentialsList()
  const credentials = credResp?.credentials ?? []

  // 服务商下拉按"官方优先 + custom 后排"排序 —— 让"恢复官方"按钮永远在
  // 顶部第一眼可见, 与「LLM 提供商」面板里把官方隐藏的策略对齐:
  // 用户在这里看到的是"切换服务商"+"恢复官方"二合一下拉.
  //
  // 官方 provider 只保留对应到当前 agent 的那一行: 它的 `id` 形如
  // `official:<agent_id>` (见 `src/agent_provider/official.rs`), 因此用
  // `id === "official:" + agentId` 即可精准命中. 这样:
  // - "设置 Claude Code" 只看到 "★ Claude Code Official"
  // - "设置 Codex" 只看到 "★ Codex Official", 不会被其它 agent 的官方混淆.
  //
  // 自建 provider (custom) 按当前 agent 调用的协议过滤, 避免出现"选了
  // anthropic provider 给 codex 用"这类协议不匹配的脏状态. 协议映射:
  //   claude-code → anthropic
  //   gemini-cli  → gemini
  //   codex/hermes → openai
  // 用 `supportedProtocols` 兜底读取, 保证缓存里旧 schema 对象也不会让过滤崩.
  // 当 agentId 拿不到 / agent 不在映射表里时, custom 不过滤 (保持原行为,
  // 避免未知场景把可用 provider 全部隐藏).
  const ALLOWED_PROTOCOLS_BY_AGENT: Record<string, Protocol[]> = {
    'claude-code': ['anthropic'],
    'gemini-cli': ['gemini'],
    codex: ['openai'],
    hermes: ['openai'],
  }
  const sortedProviders = useMemo(() => {
    const allowed = agentId ? ALLOWED_PROTOCOLS_BY_AGENT[agentId] : undefined
    const officials: Provider[] = []
    const customs: Provider[] = []
    for (const p of providers) {
      if ((p.kind ?? 'custom') === 'official') {
        if (agentId && p.id === `official:${agentId}`) {
          officials.push(p)
        }
        continue
      }
      // 未知 agent / 拿不到 agentId 时, 不强行过滤 (兜底保留所有 custom)
      if (!allowed) {
        customs.push(p)
        continue
      }
      const protocols = supportedProtocols(p)
      if (protocols.some((proto) => allowed.includes(proto))) {
        customs.push(p)
      }
    }
    return [...officials, ...customs]
  }, [providers, agentId])

  // 平台信息（用于 not-root / windows banner）
  const platformQuery = useQuery({
    queryKey: ['platform-info'],
    queryFn: ({ signal }) => getPlatformInfo(signal),
    enabled: open,
  })
  const platform = platformQuery.data
  const unsupportedPlatform =
    platform?.platform === 'windows' || platform?.platform === 'other'
  const isUnixLike =
    platform?.platform === 'linux' ||
    platform?.platform === 'macos' ||
    platform?.platform === 'unix'
  const notRoot = isUnixLike && platform?.runtime_uid !== 0

  // 表单状态
  const [providerId, setProviderId] = useState('')
  const [modelId, setModelId] = useState('')
  // 默认模型是否启用 1M 上下文 (给默认模型追加 `[1m]`)。
  const [defaultModel1m, setDefaultModel1m] = useState(false)
  // 按角色映射 (sonnet/opus/fable/haiku/subagent → 实际模型 + 是否 1M)。
  const [roleMappings, setRoleMappings] = useState<RoleMappings>(emptyRoleMappings)
  // apply 时真正需要写入的角色集合；预览不再挑 role (全部一次渲染),
  // 但 apply 走的是同一份 role 列表, 所以这里仍要存它。
  const [roles, setRoles] = useState<string[]>([])
  const [selectedUsers, setSelectedUsers] = useState<string[]>([])
  const [previewFiles, setPreviewFiles] = useState<RenderedFile[]>([])
  // 手动刷新计数器 — 每次 RenderedPreview 标题行的刷新按钮被点击,
  // 我们只是 bump 这个数字, 让下方"依赖项变化触发预览"的 useEffect
  // 再跑一次。这样保证自动 + 手动两条路径走的是同一份 mutateAsync 调用,
  // 不会出现"按钮走的代码路径和 effect 走的代码路径不一致"。
  const [refreshSeq, setRefreshSeq] = useState(0)

  const previewMut = usePreviewBinding(agentId ?? '')
  const applyMut = useMultiUserApply(agentId ?? '')
  const modelsQuery = useProviderModels(providerId || null)
  const models = useMemo(() => modelsQuery.data ?? [], [modelsQuery.data])
  // 映射编辑器下拉只列「已启用 / 当前已选」的模型 —— 与「默认模型」下拉一致。
  const enabledModels = useMemo(() => models.filter((m) => m.enabled), [models])

  // 当前选中的 provider 是不是官方 —— 决定模型下拉是否禁用 + 应用按钮文案.
  // 放在 providerId 声明之后, 避免 TS 报"used before declaration".
  const selectedProvider = useMemo(
    () => sortedProviders.find((p) => p.id === providerId) ?? null,
    [sortedProviders, providerId],
  )
  const isOfficialSelected = (selectedProvider?.kind ?? 'custom') === 'official'
  // 模型映射仅对 anthropic 系服务商开放 (claude-code)。官方 provider 走
  // OAuth / 清空 env, 不注入模型 env —— 选官方时隐藏映射编辑器。
  const isAnthropic = useMemo(
    () => !!selectedProvider && supportedProtocols(selectedProvider).includes('anthropic'),
    [selectedProvider],
  )
  const showMappings = isAnthropic && !isOfficialSelected

  // 构造发给后端的 role_mappings:display_name 由所选模型 label 派生
  // (空则后端回退到 actual_model)。仅 anthropic 系发送, 其余传空数组。
  const buildRoleMappings = useMemo<() => RoleMappingInput[]>(() => {
    return () => {
      if (!showMappings) return []
      return ROLE_KEYS.map((role) => {
        const row = roleMappings[role]
        const label = models.find((m) => m.model_id === row.actual_model)?.label ?? ''
        return {
          role,
          actual_model: row.actual_model,
          display_name: label ?? '',
          supports_1m: row.supports_1m,
        }
      })
    }
  }, [showMappings, roleMappings, models])

  // 打开 dialog 时重置所有表单 —— 只依赖 [open, agentId, refetchConfigs].
  //
  // 这里故意不依赖 `binding`: useMultiUserApply.apply 成功后会让 react-query
  // 失效 `binding(agentId)`, 引用变 → 若 binding 进依赖, 该 effect 会在
  // apply 后再次跑, 把刚刚 preview 出来的 previewFiles 和用户刚勾好的
  // selectedUsers 一并吞掉, 用户必须重选用户 + 等预览重新渲染.
  // provider/model 的回写交给下方 effect ② 处理, 那个 effect 不动
  // selectedUsers/previewFiles —— 用户状态在多次 apply 之间完整保留.
  //
  // providerId/modelId 也在这里不设值, 由 effect ② 在 binding 异步到后再设.
  // 这样打开瞬间 binding 还是 undefined 时不会被错误地写成空字符串,
  // 等 react-query 真把 binding 拉回来时 effect ② 接管.
  useEffect(() => {
    if (!open) return
    // 打开时主动 refetch: 后端基线可能在 dialog 关闭期间被修改
    // (例如 AgentsPanel 里点了「从磁盘刷新基线」、或别的会话改了 DB),
    // 缓存里的 configs 可能已经过期甚至为空 —— 不主动刷的话,
    // 用户得绕一圈回到 AgentsPanel 触发查询失效, 体验割裂.
    // 失败也不致命, 后端自身有 staleTime; 静默吞错即可.
    if (agentId) {
      refetchConfigs().catch(() => {})
      // 映射同理:关闭期间可能被别的会话改动, 打开时主动刷新兜底。
      refetchMappings().catch(() => {})
    }
    setProviderId('')
    setModelId('')
    setDefaultModel1m(false)
    setRoleMappings(emptyRoleMappings())
    setRoles([])
    setSelectedUsers([])
    setPreviewFiles([])
    previewMut.reset()
    applyMut.reset()
  }, [open, agentId, refetchConfigs, refetchMappings])

  // binding 后端数据变化时, 仅把 provider/model 同步到表单.
  // 触发时机:
  //   - dialog 首次打开, useBinding 异步拉回 binding
  //   - apply 成功, useMultiUserApply 让 binding(agentId) 失效,
  //     新 binding 引用到位, 这里同步把 provider/model 拉回后端最新值
  //
  // 只动 providerId/modelId; selectedUsers / previewFiles / roles 都是
  // 用户当下的会话状态, 不在这里触碰 —— 多次 apply 之间用户的选择保留.
  // previewFiles 会由下面的 (providerId, modelId, configsHash) effect
  // 自然重新生成, 不需要这里手动清空.
  useEffect(() => {
    if (!open || !binding) return
    setProviderId(binding.provider_id)
    setModelId(binding.default_model_id)
    // 老响应可能缺 default_model_1m → 兜底 false。
    setDefaultModel1m(!!binding.default_model_1m)
  }, [open, binding])

  // 已保存的角色映射回填编辑器。后端行 source_model=角色键,
  // target_model=实际模型, extra_params.{display_name,supports_1m}。
  // 未出现在响应里的角色保持「继承默认」(空)。
  useEffect(() => {
    if (!open || !mappingsData) return
    const next = emptyRoleMappings()
    for (const m of mappingsData) {
      const role = m.source_model as (typeof ROLE_KEYS)[number]
      if (!ROLE_KEYS.includes(role)) continue
      const supports1m = !!(m.extra_params as { supports_1m?: boolean } | null)?.supports_1m
      next[role] = { actual_model: m.target_model, supports_1m: supports1m }
    }
    setRoleMappings(next)
  }, [open, mappingsData])

  // configs 加载后默认勾选所有 role。
  //
  // 必须用函数式更新读取 roles: 本 effect 与上面的"打开时重置" effect 在
  // 同一次 commit 中先后执行, 重新打开 dialog 时闭包里的 roles 还是上一次
  // 会话遗留的非空数组 —— 若直接读闭包值, `roles.length === 0` 不成立会
  // 跳过全选; 随后重置 effect 的 setRoles([]) 生效, 而 configs 引用未变
  // (react-query 结构共享) 使本 effect 不再触发, roles 永远卡在空数组,
  // canApply 恒为 false, 应用按钮被永久禁用。函数式更新拿到的 prev 是
  // React 更新队列里排在前面的 setRoles([]) 之后的值, 时序天然正确。
  useEffect(() => {
    if (!open || configs.length === 0) return
    setRoles((prev) => (prev.length === 0 ? configs.map((c) => c.role) : prev))
  }, [open, configs])

  // credentials 加载后默认勾选所有目标用户 (与 roles 默认全选对称)。
  //
  // 同样的函数式更新理由: 与本组件顶部的「打开时重置」effect 在同一次 commit
  // 中先后执行 —— 重新打开 dialog 时闭包里的 selectedUsers 还是上一次会话
  // 遗留的非空数组, 若直接读闭包值会跳过默认全选; 随后重置 effect 的
  // setSelectedUsers([]) 生效, 而 credentials 引用未变 (react-query 结构共享)
  // 使本 effect 不再触发, 目标用户永远卡在空数组。函数式更新拿到的 prev 是
  // React 更新队列里排在前面的 setSelectedUsers([]) 之后的值, 时序天然正确。
  useEffect(() => {
    if (!open || credentials.length === 0) return
    setSelectedUsers((prev) => (prev.length === 0 ? credentials.map((c) => c.username) : prev))
  }, [open, credentials])

  // 切换 provider 后, 待新 provider 的模型列表加载完成, 对「默认模型」+ 各
  // 角色映射做**保留式裁剪**:仍存在于新 provider 的模型保留, 不存在的清空
  // (需求②)。只在 modelsQuery.isSuccess 后运行 —— 加载中 models 为空, 若此时
  // 裁剪会误清所有选择。isSuccess 的 data 一定对应当前 providerId 的 key
  // (react-query 按 key 隔离缓存), 故裁剪基准始终是"新 provider 的真实模型"。
  useEffect(() => {
    if (!open || !providerId) return
    if (!modelsQuery.isSuccess) return
    const available = new Set(models.map((m) => m.model_id))
    setModelId((prev) => (prev && !available.has(prev) ? '' : prev))
    setRoleMappings((prev) => {
      let changed = false
      const next = { ...prev }
      for (const role of ROLE_KEYS) {
        const cur = next[role]
        if (cur.actual_model && !available.has(cur.actual_model)) {
          // 模型在新 provider 不存在 → 清空该角色 (回到"继承默认"),
          // 顺带把 1M 复位, 避免残留一个对空模型无意义的标记。
          next[role] = { actual_model: '', supports_1m: false }
          changed = true
        }
      }
      return changed ? next : prev
    })
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, providerId, modelsQuery.isSuccess, models])

  // 任意 (providerId, modelId, baseline configs) 变化触发预览。
  // configs.content_hash 进依赖是关键 —— 用户在 AgentConfigEditor 里
  // 「保存」一份新的基线后,DB 行 content_hash 会变 → 这里重新调 preview,
  // 保证预览和最终写入磁盘的内容来自同一条后端 render 路径 (applies 落地
  // 与 preview 走的是同一份 render_for_apply / render_configs 逻辑)。
  //
  // refreshSeq 进依赖: RenderedPreview 顶部"刷新"按钮只是 bump 这个
  // 数字,让本 effect 再跑一次。两条路径 (自动 + 手动) 走的是同一份
  // mutateAsync 调用,保证行为一致。
  //
  // roles 不再参与预览 — RenderedPreview 默认一次性渲染全部 configs。
  // 传 `roles: null` 给后端 = 渲染该 agent 的所有角色, 与 preview API
  // 文档 (PreviewRequest.roles: Option<Vec<String>>) 的语义一致。
  const configsHash = configs.map((c) => `${c.role}:${c.content_hash}`).join('|')
  // 映射 / 默认 1M 变化也要重新预览 —— 序列化成稳定字符串进依赖数组。
  const mappingsHash = showMappings
    ? `${defaultModel1m ? '1' : '0'}|` +
      ROLE_KEYS.map((r) => `${r}:${roleMappings[r].actual_model}:${roleMappings[r].supports_1m ? 1 : 0}`).join(',')
    : ''
  useEffect(() => {
    if (!open || !agentId) return
    if (!providerId) {
      setPreviewFiles([])
      return
    }
    // 官方 provider 不需要 model; custom 必须有 model 才能渲染占位符.
    if (!isOfficialSelected && !modelId) {
      setPreviewFiles([])
      return
    }
    let cancelled = false
    previewMut
      .mutateAsync({
        provider_id: providerId,
        default_model_id: modelId || 'official-default',
        roles: null,
        role_mappings: buildRoleMappings(),
        default_model_1m: defaultModel1m,
      })
      .then((files) => {
        if (!cancelled) setPreviewFiles(files)
      })
      .catch(() => {
        if (!cancelled) setPreviewFiles([])
      })
    return () => {
      cancelled = true
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, agentId, providerId, modelId, isOfficialSelected, configsHash, refreshSeq, mappingsHash])

  const title = useMemo(() => {
    if (!agent) return t('agentProvider.settings.button')
    return t('agentProvider.settings.title').replace('{agent}', agent.display_name)
  }, [agent, t])

  const canPreview =
    !!providerId &&
    // 官方 provider 没有 model —— 允许"无 model" 进入预览分支, 让 preview
    // 走官方内容. 等价于: 选了 custom 必须填 model; 选了 official 跳过 model.
    (isOfficialSelected || !!modelId) &&
    // 官方 provider 时, roles 可空 —— 后端会按"全部 builtin roles"处理
    // (multi_user_apply::apply_for_users 把空 roles 视为全选). 自建
    // provider 必须显式选 roles, 否则预览/应用没目标文件.
    (isOfficialSelected || roles.length > 0)
  const canApply =
    !!agentId &&
    !!providerId &&
    (isOfficialSelected || !!modelId) &&
    (isOfficialSelected || roles.length > 0) &&
    selectedUsers.length > 0 &&
    !applyMut.isPending &&
    !unsupportedPlatform

  const overwriteEstimate = selectedUsers.length * roles.length

  async function handleApply() {
    if (!agentId) return
    try {
      const result = await applyMut.mutateAsync({
        provider_id: providerId,
        // 官方 provider 后端 apply 路径会用官方渲染策略, 与 default_model
        // 无关 —— 但 schema 仍要求非空, 传占位串以满足类型.
        default_model_id: modelId || 'official-default',
        roles,
        usernames: selectedUsers,
        role_mappings: buildRoleMappings(),
        default_model_1m: defaultModel1m,
      })
      const successCount = result.per_target.filter((t) => t.status === 'ok').length
      const failureCount = result.per_target.filter((t) => t.status === 'err').length
      const firstError = result.per_target.find((t) => t.status === 'err')?.error ?? ''
      if (failureCount === 0) {
        pushToast(
          'success',
          t('agentProvider.settings.apply.toastSuccess', { n: successCount }),
        )
      } else if (successCount === 0) {
        pushToast(
          'error',
          t('agentProvider.settings.apply.toastFailureOnly', {
            n: failureCount,
            error: firstError,
          }),
        )
      } else {
        pushToast(
          'error',
          t('agentProvider.settings.apply.toastPartial', {
            success: successCount,
            failure: failureCount,
            error: firstError,
          }),
        )
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err)
      pushToast('error', t('agentProvider.settings.apply.toastFailed', { error: msg }))
    }
  }

  if (!open) return null

  return (
    <Dialog
      open={open}
      title={title}
      onClose={onClose}
      className="max-w-3xl"
      footer={
        // footer slot 让"取消 / 应用x个用户"始终固定在弹窗底部,
        // 内容滚动时按钮行不被一起滚走 —— 用户在长配置弹窗里始终能
        // 看到这两个操作按钮。Dialog 已用 flex / items-center /
        // justify-end / gap-2 包了一层,这里用 Fragment 直传按钮即可,
        // 与 SettingsDialog / BackupsPanel 风格一致。
        <>
          <Button className="h-8 px-2.5 text-xs" variant="ghost" onClick={onClose} disabled={applyMut.isPending}>
            {t('agentProvider.settings.cancel')}
          </Button>
          <Button className="h-8 px-2.5 text-xs" onClick={handleApply} disabled={!canApply}>
            {applyMut.isPending
              ? t('agentProvider.settings.apply.running')
              : isOfficialSelected
                ? t('agentProvider.providers.apply.official', { name: selectedProvider?.name ?? '' })
                : t('agentProvider.settings.apply.button').replace('{n}', String(selectedUsers.length))}
          </Button>
        </>
      }
    >
      <div className="space-y-4">
        {unsupportedPlatform && (
          <div className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-xs text-destructive">
            {t('agentProvider.settings.users.unsupportedPlatform')}
          </div>
        )}
        {notRoot && !unsupportedPlatform && (
          <div className="rounded-md border border-muted-foreground/40 bg-muted/30 p-2 text-xs text-muted-foreground">
            {t('agentProvider.settings.users.nonRootHint')}
          </div>
        )}

        <div className="grid gap-3 sm:grid-cols-2">
          <label className="space-y-1 text-xs">
            <span className="block font-medium">{t('agentProvider.settings.provider')}</span>
            {sortedProviders.length === 0 ? (
              <p className="text-xs text-muted-foreground">
                {t('agentProvider.settings.noProviders')}
              </p>
            ) : (
              <select
                value={providerId}
                onChange={(e) => setProviderId(e.target.value)}
                className="w-full rounded-md border bg-background px-2 py-1 text-xs"
              >
                <option value="">{t('agentProvider.settings.providerPlaceholder')}</option>
                {sortedProviders.map((p) => {
                  // 原生 <option> 不支持任意子节点, 只能拼成纯文本.
                  // 多协议用 `/` 分隔; 沿用 ProvidersPanel 的 supportedProtocols 兜底逻辑,
                  // 保证缓存里旧 schema 对象也不会让下拉崩.
                  const protocolsLabel = supportedProtocols(p).join('/')
                  const nameLabel =
                    (p.kind ?? 'custom') === 'official'
                      ? `★ ${p.name}（${t('agentProvider.providers.kind.official')}）`
                      : p.name
                  return (
                    <option key={p.id} value={p.id}>
                      {protocolsLabel ? `${nameLabel} · ${protocolsLabel}` : nameLabel}
                    </option>
                  )
                })}
              </select>
            )}
            {/* 官方 badge —— 把 "★ 官方" 这种文本提示升级为视觉徽标, 让选
                官方时一眼可见; 与"未配置/已配置" Badge 风格一致. */}
            {isOfficialSelected && (
              <div className="mt-1">
                <Badge tone="default">
                  {t('agentProvider.providers.kind.official')}
                </Badge>
                <span className="ml-2 text-xs text-muted-foreground">
                  {t('agentProvider.providers.official.badgeHint')}
                </span>
              </div>
            )}
          </label>
          <label className="space-y-1 text-xs">
            <span className="block font-medium">{t('agentProvider.settings.model')}</span>
            <select
              value={modelId}
              onChange={(e) => setModelId(e.target.value)}
              className="w-full rounded-md border bg-background px-2 py-1 text-xs"
              // 官方 provider 没有模型列表 —— 选中时禁用下拉, 把 modelId
              // 强制置空, 让预览 / 应用阶段拿到"无 modelId" → 后端走官方
              // 渲染策略而不是某条具体模型.
              disabled={!providerId || isOfficialSelected}
            >
              <option value="">
                {isOfficialSelected
                  ? t('agentProvider.settings.modelPlaceholderOfficial')
                  : t('agentProvider.settings.modelPlaceholder')}
              </option>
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
            {/* 默认模型的 1M 上下文开关 —— 仅 anthropic 系服务商 (claude-code)
                有意义。勾选后给默认模型追加小写 `[1m]`, 各留空角色一并继承。 */}
            {showMappings && (
              <label className="mt-1 flex items-center gap-1.5 text-xs font-normal text-muted-foreground">
                <input
                  type="checkbox"
                  checked={defaultModel1m}
                  onChange={(e) => setDefaultModel1m(e.target.checked)}
                  disabled={!modelId}
                  className="h-3.5 w-3.5"
                />
                <span>{t('agentProvider.settings.model1mLabel')}</span>
              </label>
            )}
          </label>
        </div>

        <div className="border-t pt-3">
          <UserMultiSelect
            credentials={credentials}
            selected={selectedUsers}
            onChange={setSelectedUsers}
            disabled={unsupportedPlatform}
          />
          {canPreview && selectedUsers.length > 0 && roles.length > 0 && (
            <p className="mt-2 text-xs text-muted-foreground">
              {t('agentProvider.settings.overwriteWarning').replace('{total}', String(overwriteEstimate))}
            </p>
          )}
        </div>

        {/* 配置文件 + 模型映射：原本行内展开的两个编辑器平移至此，按可折叠
            segment 排布；默认展开让"切换服务商 / 编辑配置 / 编辑映射"都在
            同一个弹窗中完成。 */}
        {agentId && configs.length > 0 && (
          <CollapsibleSection
            title={t('agentProvider.agents.configs')}
            defaultOpen
          >
            <AgentConfigEditor agentId={agentId} configs={configs} />
          </CollapsibleSection>
        )}
        {/* 模型映射：仅对 anthropic 系服务商 (claude-code) 显示。按角色把
            Sonnet/Opus/Fable/Haiku/Subagent 映射到已启用的模型 + 各自 1M 开关;
            留空的角色 (含 Subagent) 继承默认模型。渲染落到
            settings.json 的 ANTHROPIC_DEFAULT_*_MODEL / CLAUDE_CODE_SUBAGENT_MODEL。 */}
        {agentId && showMappings && (
          <CollapsibleSection
            title={t('agentProvider.settings.mappings.title')}
            defaultOpen
          >
            <AgentMappingsEditor
              models={enabledModels}
              value={roleMappings}
              onChange={setRoleMappings}
            />
          </CollapsibleSection>
        )}

        {/* 预览生成内容:常驻显示,与"模型映射"段并列。预览内容由后端
            preview endpoint 渲染 (与 apply 落盘走同一 render 路径), 上方
            服务商 / 模型 / 基线配置任意变化都会自动重新生成。 */}
        <div className="border-t pt-3">
          <div className="mb-2 flex items-center gap-2">
            <span className="text-xs font-medium">
              {t('agentProvider.settings.previewToggle')}
            </span>
            <span className="text-xs text-muted-foreground">
              {t('agentProvider.settings.previewHint')}
            </span>
          </div>
          <RenderedPreview
            providerId={providerId}
            defaultModelId={modelId}
            configs={configs}
            files={previewFiles}
            loading={previewMut.isPending}
            error={previewMut.error as Error | null}
            onRefresh={() => setRefreshSeq((n) => n + 1)}
          />
        </div>
      </div>
    </Dialog>
  )
}

/**
 * 折叠段：用于 AgentSettingsDialog 内的"配置文件 / 模型映射"等次级面板，
 * 不引出独立 Dialog 就能隐藏大块内容。默认展开，按标题右侧指示器切换。
 */
function CollapsibleSection({
  title,
  children,
  defaultOpen = true,
}: {
  title: string
  children: ReactNode
  defaultOpen?: boolean
}) {
  const [open, setOpen] = useState(defaultOpen)
  return (
    <div className="border-t pt-3">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        className="flex w-full items-center justify-between text-left text-xs font-medium hover:text-foreground"
      >
        <span>{title}</span>
        {open ? <ChevronDown className="h-3.5 w-3.5" /> : <ChevronRight className="h-3.5 w-3.5" />}
      </button>
      {open && <div className="mt-2">{children}</div>}
    </div>
  )
}
