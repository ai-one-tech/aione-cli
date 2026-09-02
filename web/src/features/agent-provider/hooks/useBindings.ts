// web/src/features/agent-provider/hooks/useBindings.ts
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { agentProviderApi } from '../api'
import type { ApplyBindingRequest, Binding } from '../types'
import { agentKeys } from './useAgents'

export function useBinding(agentId: string | null) {
  return useQuery({
    queryKey: agentId ? agentKeys.binding(agentId) : (['agent-provider', 'agents', 'noop'] as const),
    queryFn: () =>
      agentId ? agentProviderApi.getBinding(agentId) : Promise.resolve(null as Binding | null),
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
