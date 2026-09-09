// web/src/features/agent-provider/hooks/useBindings.ts
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { agentProviderApi } from '../api'
import type { ApplyBindingRequest, Binding, ModelMapping } from '../types'
import { agentKeys } from './useAgents'

export function useBinding(agentId: string | null) {
  return useQuery({
    queryKey: agentId ? agentKeys.binding(agentId) : (['agent-provider', 'agents', 'noop'] as const),
    queryFn: () =>
      agentId ? agentProviderApi.getBinding(agentId) : Promise.resolve(null as Binding | null),
    enabled: !!agentId,
  })
}

/**
 * 读该 agent 已保存的模型映射行 (source_model=角色键)。AgentSettingsDialog
 * 打开时用它回填「按角色映射」编辑器。apply 成功后 useMultiUserApply /
 * useSetBinding 会失效 binding, 但映射单独一份 key, 这里由 dialog 在打开时
 * 主动 refetch 兜底 (映射不常变, 不做跨 mutation 自动失效)。
 */
export function useMappings(agentId: string | null) {
  return useQuery({
    queryKey: agentId ? agentKeys.mappings(agentId) : (['agent-provider', 'agents', 'noop'] as const),
    queryFn: () =>
      agentId ? agentProviderApi.listMappings(agentId) : Promise.resolve([] as ModelMapping[]),
    enabled: !!agentId,
  })
}

export function useSetBinding(agentId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (req: ApplyBindingRequest) => agentProviderApi.setBinding(agentId, req),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: agentKeys.binding(agentId) })
      void qc.invalidateQueries({ queryKey: agentKeys.configs(agentId) })
      void qc.invalidateQueries({ queryKey: ['agent-provider', 'backups'] })
      // 单用户 apply 也可能产生新的 (agent, target_user) 备份行 —— 同步失效.
      void qc.invalidateQueries({ queryKey: ['agent-provider', 'backup-users'] })
    },
  })
}
