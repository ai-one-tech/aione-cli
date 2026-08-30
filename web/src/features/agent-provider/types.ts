// web/src/features/agent-provider/types.ts
// 与 Rust 端 serde 序列化的结构保持一致。

export type Protocol = 'openai' | 'anthropic' | 'gemini' | 'custom'

export interface Provider {
  id: string
  name: string
  supported_protocols: Protocol[]
  base_url: string
  api_key: string
  website: string | null
  notes: string | null
  created_at: string
  updated_at: string
}

export interface NewProvider {
  name: string
  supported_protocols: Protocol[]
  base_url: string
  api_key?: string
  website?: string
  notes?: string
}

export interface UpdateProvider {
  name?: string
  supported_protocols?: Protocol[]
  base_url?: string
  api_key?: string
  website?: string
  notes?: string
}

export interface ProviderModel {
  id: string
  provider_id: string
  model_id: string
  label: string | null
  enabled: boolean
  last_seen_at: string
  /** 模型所属协议。后端在 fetch-models / 启用时填充；UI 用于"模型-协议"展示与选择。 */
  protocol: Protocol | null
  /** 上游 `/v1/models` 返回的 `owned_by` 字段（例如 "openai" / "deepmind"）。
   *  上游未返回或老行未补值时为 null，UI 列表第二行据此切换展示。 */
  owned_by: string | null
}

export type AgentKind = 'builtin' | 'custom'

export interface Agent {
  id: string
  display_name: string
  kind: AgentKind
  binary_name: string
  version_arg: string
  website: string | null
  installed_version: string | null
  /**
   * npm registry 上的最新版本号。后端拉取失败时为 null，前端据此隐藏升级按钮。
   * 后端约定为严格的 semver 字符串（来自 `registry.npmjs.org/<pkg>/latest`）。
   */
  latest_version: string | null
  created_at: string
  updated_at: string
}

export interface NewCustomAgent {
  id?: string
  display_name: string
  binary_name: string
  version_arg?: string
  website?: string
}

export type ConfigFormat = 'json' | 'toml'

export interface AgentConfig {
  id: string
  agent_id: string
  role: string
  format: ConfigFormat
  content: string
  content_hash: string
  version: number
  updated_at: string
}

export interface UpsertConfig {
  role: string
  format: ConfigFormat
  content: string
  expected_version?: number
}

export interface Binding {
  agent_id: string
  provider_id: string
  default_model_id: string
  updated_at: string
}

export interface ApplyBindingRequest {
  provider_id: string
  default_model_id: string
}

export interface RenderedFile {
  role: string
  path: string
  /** Rendered file content (after `{{KEY}}` substitution). Filled by both the
   *  apply response and the dry-run preview endpoint; the front-end shows it
   *  inline so the operator can sanity-check the JSON/TOML before applying. */
  content: string
  content_hash: string
}

export interface ApplyBindingResult {
  binding: Binding
  rendered_files: RenderedFile[]
}

export interface ModelMapping {
  id: string
  agent_id: string
  source_model: string
  target_model: string
  extra_params: Record<string, unknown> | null
}

export interface NewMapping {
  source_model: string
  target_model: string
  extra_params?: Record<string, unknown>
}

export interface Backup {
  id: string
  agent_id: string
  role: string
  format: string
  content: string
  content_hash: string
  reason: 'switch' | 'scheduled'
  /**
   * OS username this backup row belongs to. `null` for legacy single-user
   * apply rows (pre-PR3) and for the daily scheduled backup. PR 3 multi-user
   * apply rows carry `Some(username)` so two users with the same content
   * still get separate restore points.
   */
  target_user: string | null
  created_at: string
}

export interface Installation {
  id: string
  agent_id: string
  kind: 'install' | 'upgrade'
  action_run_id: string | null
  status: 'running' | 'success' | 'failed' | 'stopped'
  started_at: string
  finished_at: string | null
}

/**
 * Per-(user, role) outcome from POST /api/agent-provider/agents/:id/binding/apply-multi.
 * `path` is the resolved builtin target (or empty string when the resolver
 * returned `None`); `error` is populated only when `status === 'err'`.
 */
export type ApplyTargetStatus = 'ok' | 'err'

export interface PerTargetResult {
  username: string
  role: string
  path: string
  status: ApplyTargetStatus
  error: string | null
}

/**
 * Body for POST /api/agent-provider/agents/:id/binding/apply-multi.
 * `roles` follows the same semantics as `PreviewRequest.roles` (null /
 * empty = "all roles"); `usernames` is the list of OS users whose home
 * dirs the rendered content should be written into.
 */
export interface MultiApplyRequest {
  provider_id: string
  default_model_id: string
  roles: string[] | null
  usernames: string[]
}

export interface MultiApplyResult {
  binding: Binding
  per_target: PerTargetResult[]
}

export interface TestReport {
  list_ok: boolean
  chat_ok: boolean
  latency_ms: number
  error: string | null
}

/**
 * PUT /api/agent-provider/providers/:id/models/:model_id body.
 * `protocol` 可选：缺省时由后端启发式（claude → anthropic, gemini → gemini, 其他 → openai）。
 * `enabled=false` 时 protocol 字段被忽略（保留之前的归属）。
 */
export interface SetModelEnabledRequest {
  enabled: boolean
  protocol?: Protocol
}

/**
 * POST /api/agent-provider/providers/:id/test body.
 * `protocol` 可选：缺省时按 模型行的 protocol > 启发式 > provider 主协议 顺序解析。
 */
export interface TestProviderRequest {
  model_id: string
  protocol?: Protocol
}

/**
 * POST /api/agent-provider/providers/:id/models body.
 *
 * 用户在 ProviderFormDialog 点 "+" 手动新增单条模型。
 * - `model_id` 必填；空白会被后端拒绝。
 * - `protocol` 可选：显式优先于后端启发式（claude → anthropic, gemini → gemini, 其他 → openai）。
 * - `enabled` 可选：缺省 `false` —— 用户场景是"先添加再决定启用"。
 */
export interface AddProviderModelRequest {
  model_id: string
  label?: string
  protocol?: Protocol
  owned_by?: string
  enabled?: boolean
}
