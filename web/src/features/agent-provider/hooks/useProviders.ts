// web/src/features/agent-provider/hooks/useProviders.ts
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { agentProviderApi } from '../api'
import type { AddProviderModelRequest, NewProvider, ProviderKind, UpdateProvider } from '../types'

export const providerKeys = {
  all: ['agent-provider', 'providers'] as const,
  // 列表按 kind 分 key: 管理页 'custom' 与绑定弹窗全量('all')各自缓存,
  // 但都在 providerKeys.all 前缀下, 现有 invalidateQueries(all) 一并失效.
  list: (kind?: ProviderKind) => [...providerKeys.all, 'list', kind ?? 'all'] as const,
  detail: (id: string) => [...providerKeys.all, id] as const,
  models: (id: string) => [...providerKeys.all, id, 'models'] as const,
}

/** kind 省略时拉全量(含官方); 传 'custom' 只拉用户自建行. */
export function useProviders(kind?: ProviderKind) {
  return useQuery({
    queryKey: providerKeys.list(kind),
    queryFn: () => agentProviderApi.listProviders(kind),
  })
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
    // 上游拉取失败(Key 错 / 地址不通 / 官方未配置)不再走右上角 toast ——
    // 由 ProviderFormDialog 用 mutateAsync 捕获, 展示在"模型列表"标题下方.
  })
}

/// 用户在 ProviderFormDialog 点 "+" 手动新增单条模型。
/// 成功后让 react-query 重新拉 models 列表, 新行立刻出现在 UI.
export function useAddProviderModel() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: ({ id, req }: { id: string; req: AddProviderModelRequest }) =>
      agentProviderApi.addProviderModel(id, req),
    onSuccess: (_data, { id }) => qc.invalidateQueries({ queryKey: providerKeys.models(id) }),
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
