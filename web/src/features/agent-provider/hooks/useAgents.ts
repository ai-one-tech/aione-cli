// web/src/features/agent-provider/hooks/useAgents.ts
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { agentProviderApi } from '../api'
import type { NewCustomAgent, NewMapping, UpsertConfig } from '../types'
// refresh-baseline 的 hook: 不依赖 types 里的特殊类型, 直接返回 per-role 数组。

export const agentKeys = {
  all: ['agent-provider', 'agents'] as const,
  detail: (id: string) => [...agentKeys.all, id] as const,
  configs: (id: string) => [...agentKeys.all, id, 'configs'] as const,
  mappings: (id: string) => [...agentKeys.all, id, 'mappings'] as const,
  binding: (id: string) => [...agentKeys.all, id, 'binding'] as const,
  installations: (id: string) => [...agentKeys.all, id, 'installations'] as const,
}

export function useAgents() {
  return useQuery({ queryKey: agentKeys.all, queryFn: () => agentProviderApi.listAgents() })
}

export function useRefreshAgents() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: () => agentProviderApi.refreshAgents(),
    onSuccess: () => qc.invalidateQueries({ queryKey: agentKeys.all }),
  })
}

export function useCreateCustomAgent() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (req: NewCustomAgent) => agentProviderApi.createCustomAgent(req),
    onSuccess: () => qc.invalidateQueries({ queryKey: agentKeys.all }),
  })
}

export function useDeleteCustomAgent() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => agentProviderApi.deleteCustomAgent(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: agentKeys.all }),
  })
}

export function useInstallAgent() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => agentProviderApi.installAgent(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: agentKeys.all }),
  })
}

export function useUpgradeAgent() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => agentProviderApi.upgradeAgent(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: agentKeys.all }),
  })
}

export function useAgentConfigs(agentId: string | null) {
  return useQuery({
    queryKey: agentId ? agentKeys.configs(agentId) : (['agent-provider', 'agents', 'noop'] as const),
    queryFn: () => (agentId ? agentProviderApi.listAgentConfigs(agentId) : Promise.resolve([])),
    enabled: !!agentId,
  })
}

export function useUpdateAgentConfig(agentId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: ({ role, req }: { role: string; req: UpsertConfig }) =>
      agentProviderApi.updateAgentConfig(agentId, role, req),
    onSuccess: () => qc.invalidateQueries({ queryKey: agentKeys.configs(agentId) }),
  })
}

/** 从磁盘读 agent 配置文件, 按白名单过滤后写回 DB 作为新基线。
 *  onSuccess 后失效 configs query —— UI 自动重新拉取, 新基线立即可见。 */
export function useRefreshBaseline(agentId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: () => agentProviderApi.refreshBaseline(agentId),
    onSuccess: () => qc.invalidateQueries({ queryKey: agentKeys.configs(agentId) }),
  })
}

export function useAgentMappings(agentId: string | null) {
  return useQuery({
    queryKey: agentId ? agentKeys.mappings(agentId) : (['agent-provider', 'agents', 'noop'] as const),
    queryFn: () => (agentId ? agentProviderApi.listMappings(agentId) : Promise.resolve([])),
    enabled: !!agentId,
  })
}

export function useReplaceMappings(agentId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (mappings: NewMapping[]) => agentProviderApi.replaceMappings(agentId, mappings),
    onSuccess: () => qc.invalidateQueries({ queryKey: agentKeys.mappings(agentId) }),
  })
}

export function useInstallations(agentId: string | null) {
  return useQuery({
    queryKey: agentId ? agentKeys.installations(agentId) : (['agent-provider', 'agents', 'noop'] as const),
    queryFn: () =>
      agentId ? agentProviderApi.listInstallations(agentId) : Promise.resolve([]),
    enabled: !!agentId,
    refetchInterval: (query) => {
      const data = query.state.data as Array<{ status: string }> | undefined
      return data?.some((i) => i.status === 'running') ? 2000 : false
    },
  })
}
