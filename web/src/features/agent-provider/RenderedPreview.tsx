// web/src/features/agent-provider/RenderedPreview.tsx
import { useEffect, useMemo, useState } from 'react'
import RefreshCw from 'lucide-react/dist/esm/icons/refresh-cw'
import { Textarea } from '../../components/ui/textarea'
import { useI18n } from '../../i18n'
import type { AgentConfig, RenderedFile } from './types'

interface Props {
  providerId: string
  defaultModelId: string
  /** 该 agent 的全部 baseline configs (后端权威来源)。用它派生 role tabs
   *  —— 即使后端 preview 还没回来, 用户也能看到全部 role 标签并切换查看,
   * 避免「files 为空 → 整个 role 列表消失」导致的预览空白。 */
  configs: AgentConfig[]
  /** 后端 preview 接口返回的渲染结果, 与 apply 落盘走同一 render 路径. */
  files: RenderedFile[]
  loading: boolean
  error: Error | null
  /** 用户点击标题行最右侧"刷新"按钮时调用 — 由父组件负责重新触发
   *  previewMut (实际 API 调用在父组件一侧, 组件本身只展示后端返回的快照)。 */
  onRefresh: () => void
}

function inferFormat(path: string): 'json' | 'toml' {
  const lower = path.toLowerCase()
  if (lower.endsWith('.toml')) return 'toml'
  return 'json'
}

export function RenderedPreview({
  providerId,
  defaultModelId,
  configs,
  files,
  loading,
  error,
  onRefresh,
}: Props) {
  const { t } = useI18n()
  const [activeRole, setActiveRole] = useState('')

  // role tabs 永远从 configs 派生 —— configs 是后端权威, 后端 preview 还没
  // 返回时也能展示 tabs, 不会出现"空白预览"的视觉错觉.
  const allRoles = useMemo(() => configs.map((c) => c.role), [configs])

  // 默认激活第一个 role —— 优先用上次选中的 activeRole (configs 包含时),
  // 否则回退到第一个 config role.
  useEffect(() => {
    if (allRoles.length === 0) {
      setActiveRole('')
      return
    }
    if (!activeRole || !allRoles.includes(activeRole)) {
      setActiveRole(allRoles[0])
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [allRoles])

  const activeFile = files.find((f) => f.role === activeRole) ?? files[0] ?? null
  const noInput = !providerId || (!providerId.startsWith('official:') && !defaultModelId)
  const noConfigs = allRoles.length === 0

  return (
    <div className="space-y-2">
      {/* 顶部行：左侧"配置文件"标题，右侧刷新按钮。
          与下方 tabs 同行 — tabs 是切换 active file 的导航, 不是新的一行;
          整行始终可见, 即便为空 / 正在 loading, 用户也能立即手动重拉。 */}
      <div className="flex items-center justify-between gap-2">
        <span className="text-xs font-medium">{t('agentProvider.settings.roles')}</span>
        <button
          type="button"
          onClick={onRefresh}
          disabled={loading || noInput || noConfigs}
          className="inline-flex items-center gap-1 rounded-md border px-2 py-1 text-xs hover:bg-muted disabled:cursor-not-allowed disabled:opacity-50"
          title={t('agentProvider.settings.preview.refresh')}
          aria-label={t('agentProvider.settings.preview.refresh')}
        >
          <RefreshCw className={`h-3 w-3 ${loading ? 'animate-spin' : ''}`} />
          <span>{t('agentProvider.settings.preview.refresh')}</span>
        </button>
      </div>

      <div className="flex flex-wrap gap-2 border-b pb-2">
        {noConfigs && (
          <p className="text-xs text-muted-foreground">
            {t('agentProvider.settings.preview.empty')}
          </p>
        )}
        {configs.map((cfg) => {
          const file = files.find((f) => f.role === cfg.role)
          const fmt = file ? inferFormat(file.path) : cfg.format
          const isActive = activeRole === cfg.role
          return (
            <button
              key={cfg.role}
              type="button"
              onClick={() => setActiveRole(cfg.role)}
              className={`flex items-center gap-2 rounded-t-md px-3 py-1 text-xs ${isActive ? 'bg-muted' : 'hover:bg-muted/50'}`}
            >
              <span>{cfg.role}</span>
              <span className="text-xs text-muted-foreground">({fmt})</span>
            </button>
          )
        })}
      </div>

      {error ? (
        <p className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-xs text-destructive">
          {t('agentProvider.settings.preview.errorTitle')}: {error.message}
        </p>
      ) : noInput ? (
        <p className="text-xs text-muted-foreground">
          {t('agentProvider.settings.preview.empty')}
        </p>
      ) : (
        <>
          <Textarea
            value={activeFile?.content ?? ''}
            readOnly
            rows={14}
            spellCheck={false}
            placeholder={
              loading
                ? t('agentProvider.settings.preview.loading')
                : t('agentProvider.settings.preview.noContent')
            }
            className="font-mono text-xs"
          />
          {activeFile ? (
            <p className="text-xs text-muted-foreground">
              {t('agentProvider.settings.preview.pathTemplate').replace('{path}', activeFile.path)}
            </p>
          ) : (
            <p className="text-xs text-muted-foreground">
              {t('agentProvider.settings.preview.noContent')}
            </p>
          )}
        </>
      )}
    </div>
  )
}
