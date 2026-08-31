// web/src/features/agent-provider/api.ts
import { api } from '../../lib/api'
import type {
  AddProviderModelRequest,
  Agent,
  AgentConfig,
  ApplyBindingRequest,
  ApplyBindingResult,
  Backup,
  Binding,
  Installation,
  ModelMapping,
  MultiApplyRequest,
  MultiApplyResult,
  NewCustomAgent,
  NewMapping,
  NewProvider,
  Provider,
  ProviderModel,
  RefreshBaselineResult,
  RenderedFile,
  TestReport,
  UpdateProvider,
  UpsertConfig,
} from './types'

export const agentProviderApi = {
  // agents
  listAgents: () => api<Agent[]>('/api/agent-provider/agents'),
  createCustomAgent: (req: NewCustomAgent) =>
    api<Agent>('/api/agent-provider/agents', { method: 'POST', body: JSON.stringify(req) }),
  deleteCustomAgent: (id: string) =>
    api<{ ok: true }>(`/api/agent-provider/agents/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  refreshAgents: () =>
    api<Agent[]>('/api/agent-provider/agents/refresh', { method: 'POST' }),

  /** 从磁盘读 agent 的 builtin 配置文件, 按白名单过滤后写回 DB 作为新基线。
   *  返回每个 role 的处理结果(per-role, 不阻塞)。 */
  refreshBaseline: (agentId: string) =>
    api<RefreshBaselineResult[]>(
      `/api/agent-provider/agents/${encodeURIComponent(agentId)}/refresh-baseline`,
      { method: 'POST' },
    ),

  listAgentConfigs: (agentId: string) =>
    api<AgentConfig[]>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/configs`),
  updateAgentConfig: (agentId: string, role: string, req: UpsertConfig) =>
    api<AgentConfig>(
      `/api/agent-provider/agents/${encodeURIComponent(agentId)}/configs/${encodeURIComponent(role)}`,
      { method: 'PUT', body: JSON.stringify(req) },
    ),

  installAgent: (agentId: string) =>
    api<Installation>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/install`, { method: 'POST' }),
  listInstallations: (agentId: string) =>
    api<Installation[]>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/installations`),
  upgradeAgent: (agentId: string) =>
    api<Installation>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/upgrade`, { method: 'POST' }),

  getBinding: (agentId: string) =>
    api<Binding | null>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/binding`),
  setBinding: (agentId: string, req: ApplyBindingRequest) =>
    api<ApplyBindingResult>(
      `/api/agent-provider/agents/${encodeURIComponent(agentId)}/binding`,
      { method: 'PUT', body: JSON.stringify(req) },
    ),

  previewBinding: (agentId: string, req: { provider_id: string; default_model_id: string; roles?: string[] | null }) =>
    api<RenderedFile[]>(
      `/api/agent-provider/agents/${encodeURIComponent(agentId)}/binding/preview`,
      { method: 'POST', body: JSON.stringify(req) },
    ),
  multiUserApply: (agentId: string, req: MultiApplyRequest) =>
    api<MultiApplyResult>(
      `/api/agent-provider/agents/${encodeURIComponent(agentId)}/binding/apply-multi`,
      { method: 'POST', body: JSON.stringify(req) },
    ),

  listMappings: (agentId: string) =>
    api<ModelMapping[]>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/mappings`),
  replaceMappings: (agentId: string, mappings: NewMapping[]) =>
    api<ModelMapping[]>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/mappings`, {
      method: 'PUT',
      body: JSON.stringify(mappings),
    }),

  // providers
  listProviders: () => api<Provider[]>('/api/agent-provider/providers'),
  createProvider: (req: NewProvider) =>
    api<Provider>('/api/agent-provider/providers', { method: 'POST', body: JSON.stringify(req) }),
  getProvider: (id: string) =>
    api<Provider>(`/api/agent-provider/providers/${encodeURIComponent(id)}`),
  updateProvider: (id: string, req: UpdateProvider) =>
    api<Provider>(`/api/agent-provider/providers/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body: JSON.stringify(req),
    }),
  deleteProvider: (id: string) =>
    api<{ ok: true }>(`/api/agent-provider/providers/${encodeURIComponent(id)}`, { method: 'DELETE' }),

  fetchProviderModels: (id: string) =>
    api<{ upserted: number }>(
      `/api/agent-provider/providers/${encodeURIComponent(id)}/fetch-models`,
      { method: 'POST' },
    ),
  listProviderModels: (id: string) =>
    api<ProviderModel[]>(`/api/agent-provider/providers/${encodeURIComponent(id)}/models`),
  addProviderModel: (id: string, req: AddProviderModelRequest) =>
    api<ProviderModel>(
      `/api/agent-provider/providers/${encodeURIComponent(id)}/models`,
      { method: 'POST', body: JSON.stringify(req) },
    ),
  setProviderModelEnabled: (id: string, modelId: string, enabled: boolean) =>
    api<{ ok: true }>(
      `/api/agent-provider/providers/${encodeURIComponent(id)}/models/${encodeURIComponent(modelId)}`,
      { method: 'PUT', body: JSON.stringify({ enabled }) },
    ),
  testProvider: (id: string, modelId: string) =>
    api<TestReport>(`/api/agent-provider/providers/${encodeURIComponent(id)}/test`, {
      method: 'POST',
      body: JSON.stringify({ model_id: modelId }),
    }),

  // backups
  listBackups: (agentId: string | null, role?: string) => {
    // agentId=null/undefined 表示「全部 agent」视图；后端在该分支走
    // list_all_backups, 前端列表里用每行 backup.agent_id 渲染 tag.
    const params = new URLSearchParams()
    if (agentId) params.set('agent_id', agentId)
    if (role) params.set('role', role)
    return api<Backup[]>(`/api/agent-provider/backups?${params.toString()}`)
  },
  restoreBackup: (id: string) =>
    api<{ ok: true; config: AgentConfig }>(
      `/api/agent-provider/backups/${encodeURIComponent(id)}/restore`,
      { method: 'POST' },
    ),
}
