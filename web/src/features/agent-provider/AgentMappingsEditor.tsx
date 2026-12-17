// web/src/features/agent-provider/AgentMappingsEditor.tsx
import { useI18n } from '../../i18n'
import type { ModelRole, ProviderModel } from './types'

/** 角色顺序 —— 命名角色在前, Subagent 收尾 (opt-in 语义, 与后端渲染表一致)。 */
export const ROLE_KEYS: ModelRole[] = ['sonnet', 'opus', 'fable', 'haiku', 'subagent']

/** 单角色的可编辑态 (display_name 在提交时由所选模型 label 派生, 不落编辑态)。 */
export interface RoleMappingState {
  actual_model: string
  supports_1m: boolean
}

export type RoleMappings = Record<ModelRole, RoleMappingState>

/** 全空初始态 —— 每个角色都「继承默认模型」+ 不开 1M。 */
export function emptyRoleMappings(): RoleMappings {
  return {
    sonnet: { actual_model: '', supports_1m: false },
    opus: { actual_model: '', supports_1m: false },
    fable: { actual_model: '', supports_1m: false },
    haiku: { actual_model: '', supports_1m: false },
    subagent: { actual_model: '', supports_1m: false },
  }
}

interface Props {
  /** 当前 provider 的模型列表 —— 只有已启用 (或已被选中) 的行进入下拉。 */
  models: ProviderModel[]
  value: RoleMappings
  onChange: (next: RoleMappings) => void
  disabled?: boolean
}

/**
 * 按角色映射编辑器 (仅 anthropic 系服务商显示)。每行 = 角色 + 映射模型下拉 +
 * 1M 勾选:
 * - 映射模型留空 → 该角色 (含 subagent) 继承「默认模型 + 默认 1M」。
 * - 1M 勾选 → 渲染时给该角色的 `_MODEL` 追加小写 `[1m]`。
 *
 * 只允许选「已加载/已启用」的模型 —— 下拉 options 来自传入的 models
 * (调用方已按 enabled 过滤)。
 */
export function AgentMappingsEditor({ models, value, onChange, disabled }: Props) {
  const { t } = useI18n()

  function setRole(role: ModelRole, patch: Partial<RoleMappingState>) {
    onChange({ ...value, [role]: { ...value[role], ...patch } })
  }

  return (
    <div className="space-y-2">
      <p className="text-xs text-muted-foreground">
        {t('agentProvider.settings.mappings.hint')}
      </p>
      <div className="overflow-hidden rounded-md border">
        <table className="w-full text-xs">
          <thead className="bg-muted/40 text-xs text-muted-foreground">
            <tr>
              <th className="px-2 py-1.5 text-left font-medium">
                {t('agentProvider.settings.mappings.roleColumn')}
              </th>
              <th className="px-2 py-1.5 text-left font-medium">
                {t('agentProvider.settings.mappings.modelColumn')}
              </th>
              <th className="w-16 px-2 py-1.5 text-center font-medium">
                {t('agentProvider.settings.mappings.m1Column')}
              </th>
            </tr>
          </thead>
          <tbody>
            {ROLE_KEYS.map((role) => {
              const row = value[role]
              // 选中的模型若已不在列表里(provider 切换后残留), 仍补一条
              // option 让用户看得到当前值, 直到主动改选或被裁剪 effect 清掉。
              const missing = !!row.actual_model && !models.some((m) => m.model_id === row.actual_model)
              return (
                <tr key={role} className="border-t">
                  <td className="px-2 py-1.5 align-middle">
                    {t(`agentProvider.settings.mappings.roleNames.${role}`)}
                  </td>
                  <td className="px-2 py-1.5">
                    <select
                      value={row.actual_model}
                      onChange={(e) => setRole(role, { actual_model: e.target.value })}
                      disabled={disabled}
                      className="w-full rounded-md border bg-background px-2 py-1 text-xs"
                    >
                      <option value="">
                        {t('agentProvider.settings.mappings.inherit')}
                      </option>
                      {models.map((m) => (
                        <option key={m.id} value={m.model_id}>
                          {m.label ?? m.model_id}
                        </option>
                      ))}
                      {missing && <option value={row.actual_model}>{row.actual_model}</option>}
                    </select>
                  </td>
                  <td className="px-2 py-1.5 text-center align-middle">
                    <input
                      type="checkbox"
                      checked={row.supports_1m}
                      onChange={(e) => setRole(role, { supports_1m: e.target.checked })}
                      // 继承默认模型时, 该角色的 1M 也跟随默认模型的 1M ——
                      // 勾选无意义, 禁用避免误导。
                      disabled={disabled || !row.actual_model}
                      className="h-3.5 w-3.5"
                    />
                  </td>
                </tr>
              )
            })}
          </tbody>
        </table>
      </div>
    </div>
  )
}
