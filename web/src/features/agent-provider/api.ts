// web/src/features/agent-provider/api.ts
import { api } from '../../lib/api'
import type {
  AddProviderModelRequest,
  Agent,
  AgentConfig,
  AgentTestReport,
  ApplyBindingRequest,
  ApplyBindingResult,
  BackupPage,
  BackupOperation,
  Backup,
  ManualBackupResult,
  Binding,
  Installation,
  ModelMapping,
  MultiApplyRequest,
  MultiApplyResult,
  NewMapping,
  NewProvider,
  Provider,
  ProviderKind,
  ProviderModel,
  RefreshBaselineResult,
  RenderedFile,
  RoleMappingInput,
  TestReport,
  UpdateProvider,
  UpsertConfig,
} from './types'

export const agentProviderApi = {
  // agents
  listAgents: () => api<Agent[]>('/api/agent-provider/agents'),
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
  testAgent: (agentId: string) =>
    api<AgentTestReport>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/test`, {
      method: 'POST',
    }),

  getBinding: (agentId: string) =>
    api<Binding | null>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/binding`),
  setBinding: (agentId: string, req: ApplyBindingRequest) =>
    api<ApplyBindingResult>(
      `/api/agent-provider/agents/${encodeURIComponent(agentId)}/binding`,
      { method: 'PUT', body: JSON.stringify(req) },
    ),

  previewBinding: (
    agentId: string,
    req: {
      provider_id: string
      default_model_id: string
      roles?: string[] | null
      role_mappings?: RoleMappingInput[]
      default_model_1m?: boolean
    },
  ) =>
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
  /** 可选 kind 过滤: 提供商管理页传 'custom' 隐藏官方 seed 行, 绑定弹窗不传拉全量. */
  listProviders: (kind?: ProviderKind) =>
    api<Provider[]>(
      kind
        ? `/api/agent-provider/providers?kind=${encodeURIComponent(kind)}`
        : '/api/agent-provider/providers',
    ),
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
  createManualBackup: () =>
    api<ManualBackupResult>('/api/agent-provider/backups', { method: 'POST' }),
  listOperationBackups: (operationId: string) =>
    api<Backup[]>(`/api/agent-provider/backup-operations/${encodeURIComponent(operationId)}/backups`),
  listBackupOperations: (opts: { limit?: number; offset?: number } = {}) => {
    const params = new URLSearchParams()
    if (typeof opts.limit === 'number') params.set('limit', String(opts.limit))
    if (typeof opts.offset === 'number') params.set('offset', String(opts.offset))
    return api<BackupOperation[]>(`/api/agent-provider/backup-operations?${params.toString()}`)
  },
  listBackups: (
    agentId: string | null,
    opts: { role?: string; targetUser?: string | null; limit?: number; offset?: number } = {},
  ) => {
    // agentId=null/undefined 表示「全部 agent」视图；后端在该分支走
    // list_all_backups, 前端列表里用每行 backup.agent_id 渲染 tag.
    const params = new URLSearchParams()
    if (agentId) params.set('agent_id', agentId)
    if (opts.role) params.set('role', opts.role)
    // targetUser=null/undefined = 全部用户 (含 legacy NULL 行); '' 视为
    // 未设置 (防御) —— 让"全部"真正传 None 给后端, 不要把空串当用户过滤.
    if (typeof opts.targetUser === 'string' && opts.targetUser.length > 0) {
      params.set('target_user', opts.targetUser)
    }
    if (typeof opts.limit === 'number') params.set('limit', String(opts.limit))
    if (typeof opts.offset === 'number') params.set('offset', String(opts.offset))
    return api<BackupPage>(`/api/agent-provider/backups?${params.toString()}`)
  },
  /**
   * 拉取历史出现过的 target_user 列表, 给 BackupsPanel 的"用户"dropdown
   * 当 options 用. agentId=null 表示"全部 agent"范围.
   */
  listBackupUsers: (agentId: string | null) => {
    const params = new URLSearchParams()
    if (agentId) params.set('agent_id', agentId)
    return api<string[]>(`/api/agent-provider/backup-users?${params.toString()}`)
  },
  restoreBackup: (id: string) =>
    api<{ ok: true; config: AgentConfig }>(
      `/api/agent-provider/backups/${encodeURIComponent(id)}/restore`,
      { method: 'POST' },
    ),
}
