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
import { useBinding } from './hooks/useBindings'
import { useAgentConfigs } from './hooks/useAgents'
import { useCredentialsList } from './hooks/useCredentialsList'
import { usePreviewBinding } from './hooks/usePreview'
import { useMultiUserApply } from './hooks/useMultiUserApply'
import { UserMultiSelect } from './UserMultiSelect'
import { RenderedPreview } from './RenderedPreview'
import { supportedProtocols } from './ProvidersPanel'
import { AgentConfigEditor } from './AgentConfigEditor'
import { AgentMappingsEditor } from './AgentMappingsEditor'
import type { Agent, MultiApplyResult, Provider, RenderedFile } from './types'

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
  const { data: configs = [] } = useAgentConfigs(agentId)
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
  const sortedProviders = useMemo(() => {
    const officials: Provider[] = []
    const customs: Provider[] = []
    for (const p of providers) {
      if ((p.kind ?? 'custom') === 'official') {
        if (agentId && p.id === `official:${agentId}`) {
          officials.push(p)
        }
        continue
      }
      customs.push(p)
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
  const [roles, setRoles] = useState<string[]>([])
  const [selectedUsers, setSelectedUsers] = useState<string[]>([])
  const [previewFiles, setPreviewFiles] = useState<RenderedFile[]>([])
  const [applyResult, setApplyResult] = useState<MultiApplyResult | null>(null)
  const [showErrors, setShowErrors] = useState(false)
  // 默认折叠预览 — 弹窗常态不再展示与 AgentConfigEditor 重复的 settings.json 内容;
  // 真正想看"切换服务商后落盘长什么样"时点 footer 的"预览"按钮展开.
  const [showPreview, setShowPreview] = useState(false)

  const previewMut = usePreviewBinding(agentId ?? '')
  const applyMut = useMultiUserApply(agentId ?? '')
  const { data: models = [] } = useProviderModels(providerId || null)

  // 当前选中的 provider 是不是官方 —— 决定模型下拉是否禁用 + 应用按钮文案.
  // 放在 providerId 声明之后, 避免 TS 报"used before declaration".
  const selectedProvider = useMemo(
    () => sortedProviders.find((p) => p.id === providerId) ?? null,
    [sortedProviders, providerId],
  )
  const isOfficialSelected = (selectedProvider?.kind ?? 'custom') === 'official'

  // open 切换 + agentId 切换 → 重置所有表单状态
  useEffect(() => {
    if (!open) return
    setProviderId(binding?.provider_id ?? '')
    setModelId(binding?.default_model_id ?? '')
    setRoles([])
    setSelectedUsers([])
    setPreviewFiles([])
    setApplyResult(null)
    setShowErrors(false)
    setShowPreview(false)
    previewMut.reset()
    applyMut.reset()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, agentId])

  // configs 加载后默认勾选所有 role
  useEffect(() => {
    if (!open) return
    if (configs.length > 0 && roles.length === 0) {
      setRoles(configs.map((c) => c.role))
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, configs])

  // 切换 provider 时清空 model
  useEffect(() => {
    if (!open) return
    setModelId((prev) => {
      if (providerId && binding?.provider_id !== providerId) return ''
      return prev
    })
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [providerId])

  // 任意 (providerId, modelId, roles) 变化触发预览
  useEffect(() => {
    if (!open || !agentId) return
    if (!providerId || roles.length === 0) {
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
        roles,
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
  }, [open, agentId, providerId, modelId, JSON.stringify(roles), isOfficialSelected])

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
    setApplyResult(null)
    setShowErrors(false)
    const result = await applyMut.mutateAsync({
      provider_id: providerId,
      // 官方 provider 后端 apply 路径会用官方渲染策略, 与 default_model
      // 无关 —— 但 schema 仍要求非空, 传占位串以满足类型.
      default_model_id: modelId || 'official-default',
      roles,
      usernames: selectedUsers,
    })
    setApplyResult(result)
  }

  function dismissResult() {
    setApplyResult(null)
    onClose()
  }

  if (!open) return null

  const successCount = applyResult?.per_target.filter((t) => t.status === 'ok').length ?? 0
  const failureCount = applyResult?.per_target.filter((t) => t.status === 'err').length ?? 0

  return (
    <Dialog open={open} title={title} onClose={onClose} className="max-w-3xl">
      <div className="space-y-4">
        {unsupportedPlatform && (
          <div className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-sm text-destructive">
            {t('agentProvider.settings.users.unsupportedPlatform')}
          </div>
        )}
        {notRoot && !unsupportedPlatform && (
          <div className="rounded-md border border-muted-foreground/40 bg-muted/30 p-2 text-xs text-muted-foreground">
            {t('agentProvider.settings.users.nonRootHint')}
          </div>
        )}

        <div className="grid gap-3 sm:grid-cols-2">
          <label className="space-y-1 text-sm">
            <span className="block font-medium">{t('agentProvider.settings.provider')}</span>
            {sortedProviders.length === 0 ? (
              <p className="text-xs text-muted-foreground">
                {t('agentProvider.settings.noProviders')}
              </p>
            ) : (
              <select
                value={providerId}
                onChange={(e) => setProviderId(e.target.value)}
                className="w-full rounded-md border bg-background px-2 py-1 text-sm"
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
          <label className="space-y-1 text-sm">
            <span className="block font-medium">{t('agentProvider.settings.model')}</span>
            <select
              value={modelId}
              onChange={(e) => setModelId(e.target.value)}
              className="w-full rounded-md border bg-background px-2 py-1 text-sm"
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
          </label>
        </div>

        {/* RenderedPreview 默认折叠 — 与 AgentConfigEditor 显示同一份
            settings.json 内容,常态下隐藏避免重复;只在 footer 点 "预览"
            按钮后才展开供校对. 预览内容、role 勾选仍由原有 effect 持续
            维护,折叠只影响可见性. */}
        {showPreview && (
          <RenderedPreview
            agentId={agentId ?? ''}
            providerId={providerId}
            defaultModelId={modelId}
            roles={roles}
            onRolesChange={setRoles}
            files={previewFiles}
            loading={previewMut.isPending}
            error={previewMut.error as Error | null}
          />
        )}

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
        {agentId && (
          <CollapsibleSection
            title={t('agentProvider.agents.mappings')}
            defaultOpen
          >
            <AgentMappingsEditor agentId={agentId} />
          </CollapsibleSection>
        )}

        {applyMut.error instanceof Error && (
          <p className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-sm text-destructive">
            {applyMut.error.message}
          </p>
        )}

        {applyResult && (
          <div className="space-y-2 rounded-md border bg-muted/30 p-3 text-sm">
            <div className="font-medium">{t('agentProvider.settings.apply.resultTitle')}</div>
            <div className="flex gap-4 text-xs">
              <span className="text-emerald-600">
                ✓ {t('agentProvider.settings.apply.successCount').replace('{n}', String(successCount))}
              </span>
              <span className="text-destructive">
                ✗ {t('agentProvider.settings.apply.failureCount').replace('{n}', String(failureCount))}
              </span>
            </div>
            {failureCount > 0 && (
              <div>
                <button
                  type="button"
                  onClick={() => setShowErrors((v) => !v)}
                  className="flex items-center gap-1 text-xs text-muted-foreground hover:text-foreground"
                >
                  {showErrors ? (
                    <ChevronDown className="h-3 w-3" />
                  ) : (
                    <ChevronRight className="h-3 w-3" />
                  )}
                  {showErrors
                    ? t('agentProvider.settings.apply.hideErrors')
                    : t('agentProvider.settings.apply.showErrors')}
                </button>
                {showErrors && (
                  <ul className="mt-1 space-y-1 text-xs">
                    {applyResult.per_target
                      .filter((p) => p.status === 'err')
                      .map((p) => (
                        <li key={`${p.username}-${p.role}`} className="text-destructive">
                          [{p.username} / {p.role}] {p.error ?? ''}
                        </li>
                      ))}
                  </ul>
                )}
              </div>
            )}
          </div>
        )}
      </div>

      <div className="mt-4 flex items-center justify-between gap-2 border-t pt-3">
        {/* 左下角:展开/收起 RenderedPreview;与右下"应用"按钮同行。折叠时
            不渲染面板,避免弹窗与 AgentConfigEditor 重复展示 settings.json. */}
        <Button
          variant="ghost"
          onClick={() => {
            // 折叠 → 展开需要先满足 canPreview;否则发 toast 提示,
            // 不展开 RenderedPreview (避免无意义的"请选择服务商和模型"
            // 占位条在弹窗里持续占位).
            if (!showPreview && !canPreview) {
              pushToast('error', t('agentProvider.settings.preview.missingProviderModel'))
              return
            }
            setShowPreview((v) => !v)
          }}
          aria-expanded={showPreview}
        >
          {t('agentProvider.settings.previewToggle')}
          {showPreview ? (
            <ChevronDown className="ml-1 h-4 w-4" />
          ) : (
            <ChevronRight className="ml-1 h-4 w-4" />
          )}
        </Button>
        <div className="flex items-center gap-2">
          {applyResult ? (
            <Button onClick={dismissResult}>{t('agentProvider.settings.apply.dismiss')}</Button>
          ) : (
            <>
              <Button variant="ghost" onClick={onClose} disabled={applyMut.isPending}>
                {t('agentProvider.settings.cancel')}
              </Button>
              <Button
                onClick={handleApply}
                disabled={!canApply || !canPreview}
              >
                {applyMut.isPending
                  ? t('agentProvider.settings.apply.running')
                  : isOfficialSelected
                    ? t('agentProvider.providers.apply.official', { name: selectedProvider?.name ?? '' })
                    : t('agentProvider.settings.apply.button').replace('{n}', String(selectedUsers.length))}
              </Button>
            </>
          )}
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
        className="flex w-full items-center justify-between text-left text-sm font-medium hover:text-foreground"
      >
        <span>{title}</span>
        {open ? <ChevronDown className="h-4 w-4" /> : <ChevronRight className="h-4 w-4" />}
      </button>
      {open && <div className="mt-2">{children}</div>}
    </div>
  )
}
