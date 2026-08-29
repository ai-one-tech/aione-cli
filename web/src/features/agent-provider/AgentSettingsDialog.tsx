// web/src/features/agent-provider/AgentSettingsDialog.tsx
import { useEffect, useMemo, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import ChevronDown from 'lucide-react/dist/esm/icons/chevron-down'
import ChevronRight from 'lucide-react/dist/esm/icons/chevron-right'
import { Dialog } from '../../components/ui/dialog'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'
import { getPlatformInfo } from '../../lib/api'
import { useProviders, useProviderModels } from './hooks/useProviders'
import { useBinding } from './hooks/useBindings'
import { useAgentConfigs } from './hooks/useAgents'
import { useCredentialsList } from './hooks/useCredentialsList'
import { usePreviewBinding } from './hooks/usePreview'
import { useMultiUserApply } from './hooks/useMultiUserApply'
import { UserMultiSelect } from './UserMultiSelect'
import { RenderedPreview } from './RenderedPreview'
import type { Agent, MultiApplyResult, RenderedFile } from './types'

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

  const previewMut = usePreviewBinding(agentId ?? '')
  const applyMut = useMultiUserApply(agentId ?? '')
  const { data: models = [] } = useProviderModels(providerId || null)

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
    if (!providerId || !modelId || roles.length === 0) {
      setPreviewFiles([])
      return
    }
    let cancelled = false
    previewMut
      .mutateAsync({ provider_id: providerId, default_model_id: modelId, roles })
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
  }, [open, agentId, providerId, modelId, JSON.stringify(roles)])

  const title = useMemo(() => {
    if (!agent) return t('agentProvider.settings.button')
    return t('agentProvider.settings.title').replace('{agent}', agent.display_name)
  }, [agent, t])

  const canPreview = !!providerId && !!modelId && roles.length > 0
  const canApply =
    !!agentId &&
    !!providerId &&
    !!modelId &&
    roles.length > 0 &&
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
      default_model_id: modelId,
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
            {providers.length === 0 ? (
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
                {providers.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </select>
            )}
          </label>
          <label className="space-y-1 text-sm">
            <span className="block font-medium">{t('agentProvider.settings.model')}</span>
            <select
              value={modelId}
              onChange={(e) => setModelId(e.target.value)}
              className="w-full rounded-md border bg-background px-2 py-1 text-sm"
              disabled={!providerId}
            >
              <option value="">{t('agentProvider.settings.modelPlaceholder')}</option>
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

      <div className="mt-4 flex items-center justify-end gap-2 border-t pt-3">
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
                : t('agentProvider.settings.apply.button').replace('{n}', String(selectedUsers.length))}
            </Button>
          </>
        )}
      </div>
    </Dialog>
  )
}
