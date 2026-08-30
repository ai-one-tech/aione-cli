// web/src/features/agent-provider/hooks/useProviders.ts
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { agentProviderApi } from '../api'
import type { NewProvider, UpdateProvider } from '../types'

export const providerKeys = {
  all: ['agent-provider', 'providers'] as const,
  detail: (id: string) => [...providerKeys.all, id] as const,
  models: (id: string) => [...providerKeys.all, id, 'models'] as const,
}

export function useProviders() {
  return useQuery({ queryKey: providerKeys.all, queryFn: () => agentProviderApi.listProviders() })
}

export function useCreateProvider() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (req: NewProvider) => agentProviderApi.createProvider(req),
    onSuccess: () => qc.invalidateQueries({ queryKey: providerKeys.all }),
  })
}

export function useUpdateProvider() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: ({ id, req }: { id: string; req: UpdateProvider }) =>
      agentProviderApi.updateProvider(id, req),
    onSuccess: (_d, { id }) => {
      qc.invalidateQueries({ queryKey: providerKeys.all })
      // 编辑 baseUrl / apiKey 之后该 provider 的模型列表也要失效
      qc.invalidateQueries({ queryKey: providerKeys.models(id) })
    },
  })
}

export function useDeleteProvider() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => agentProviderApi.deleteProvider(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: providerKeys.all }),
  })
}

export function useFetchProviderModels() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => agentProviderApi.fetchProviderModels(id),
    onSuccess: (_data, id) => qc.invalidateQueries({ queryKey: providerKeys.models(id) }),
  })
}

export function useProviderModels(providerId: string | null) {
  return useQuery({
    queryKey: providerId ? providerKeys.models(providerId) : ['agent-provider', 'providers', 'noop'],
    queryFn: () => (providerId ? agentProviderApi.listProviderModels(providerId) : Promise.resolve([])),
    enabled: !!providerId,
  })
}

export function useToggleProviderModel() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: ({ id, modelId, enabled }: { id: string; modelId: string; enabled: boolean }) =>
      agentProviderApi.setProviderModelEnabled(id, modelId, enabled),
    onSuccess: (_d, { id }) => qc.invalidateQueries({ queryKey: providerKeys.models(id) }),
  })
}

export function useTestProvider() {
  return useMutation({
    mutationFn: ({ id, modelId }: { id: string; modelId: string }) =>
      agentProviderApi.testProvider(id, modelId),
  })
}
