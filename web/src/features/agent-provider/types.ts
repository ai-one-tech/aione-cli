// web/src/features/agent-provider/types.ts
// 与 Rust 端 serde 序列化的结构保持一致。

export type Protocol = 'openai' | 'anthropic' | 'gemini' | 'custom'

/**
 * Provider 来源类型。后端 `ap_providers.kind` 列:
 * - `custom`   —— 用户在 UI 上自建 (DB 落库), 可编辑/删除
 * - `official` —— 静态注册表 (不入 DB), 在 UI 下拉里用作"恢复官方"按钮;
 *                 ProvidersPanel 隐藏, 编辑/删除弹窗拒开
 *
 * 老行 / 早期 API 响应可能缺该字段 —— 视为 `custom` 兜底, 避免破坏现有 UI.
 */
export type ProviderKind = 'custom' | 'official'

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
  /**
   * 来源类型。后端 `ap_providers.kind` 列, 老库迁移前可能 undefined →
   * 视为 custom (与后端 ensure_column 的默认一致).
   */
  kind?: ProviderKind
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

export interface Agent {
  id: string
  display_name: string
  binary_name: string
  version_arg: string
  website: string | null
  installed_version: string | null
  /**
   * 远端最新版本号。后端按 builtin spec 的 `latest_version_source` 拉取：
   * claude-code/codex/gemini-cli 来自 npm registry，hermes 来自 GitHub releases。
   * 拉取失败时保留上一次成功值（后端语义：never clear on transient error），
   * 同时写 `latest_version_error` 给后端排查用，前端不展示。
   * 后端约定为严格的 semver 字符串。
   */
  latest_version: string | null
  /**
   * 后端算好的"是否需要升级"布尔派生值。前端只判断 true/false：
   * - true → 显示升级按钮
   * - false → 不显示升级按钮（已最新 / 信息不全 / 解析失败 都走这一路）
   * 按钮文案保持"升级"不变；按钮左侧显示"最新版本 X.Y.Z"。
   */
  upgrade_available: boolean
  created_at: string
  updated_at: string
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
  /** True iff this row was last touched by a user / apply / restore path
   *  (NOT the pristine seed from refresh). Wire payload from older clients
   *  may omit this field; consumer code should fall back to `false`. */
  is_user_baseline: boolean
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
  /** 默认模型是否启用 1M 上下文（渲染时给默认模型追加小写 `[1m]`）。
   *  老库迁移前 / 老响应可能缺该字段 → 视为 false。 */
  default_model_1m: boolean
  updated_at: string
}

/**
 * 角色模型映射键。仅 anthropic 系（claude-code）消费，对应 settings.json
 * 的 env 家族：sonnet/opus/fable/haiku → `ANTHROPIC_DEFAULT_*_MODEL`，
 * subagent → `CLAUDE_CODE_SUBAGENT_MODEL`。
 */
export type ModelRole = 'sonnet' | 'opus' | 'fable' | 'haiku' | 'subagent'

/**
 * 单条角色映射（前端编辑态 + 请求 DTO，字段与 Rust `merge::RoleModel` 1:1）。
 * - `actual_model` 为空 → 该角色继承默认模型（subagent 例外：空则不写）。
 * - `display_name` 为空 → 写 `_MODEL_NAME` 时回退到 `actual_model`。
 * - `supports_1m` → 给该角色的 `_MODEL` 追加小写 `[1m]`。
 */
export interface RoleMappingInput {
  role: ModelRole
  actual_model: string
  display_name: string
  supports_1m: boolean
}

export interface ApplyBindingRequest {
  provider_id: string
  default_model_id: string
  /** 仅 anthropic 系消费；空 → 全部角色继承默认模型。 */
  role_mappings?: RoleMappingInput[]
  /** 默认模型是否启用 1M 上下文。 */
  default_model_1m?: boolean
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
  reason: string
  /**
   * OS username this backup row belongs to. `null` for legacy single-user
   * apply rows (pre-PR3) and for the daily scheduled backup. PR 3 multi-user
   * apply rows carry `Some(username)` so two users with the same content
   * still get separate restore points.
   */
  target_user: string | null
  target_path?: string | null
  file_state?: 'present' | 'absent' | string
  source?: 'disk' | 'database' | 'generated' | string
  created_at: string
}

/**
 * 分页查询结果 —— 与后端 `agent_provider::backups::BackupPage` 一一对应。
 * `items` 是当前页（按 created_at desc），`total` 是同条件下总行数 —— UI
 * 用 `Math.ceil(total / limit)` 算总页数。
 */
export interface ManualBackupResult {
  operation_id: string
  saved: number
  skipped: number
  errors: string[]
}

export interface BackupOperation {
  id: string
  operation_type: string
  agent_id: string | null
  status: string
  backup_count: number
  created_at: string
  finished_at: string | null
  error: string | null
}

export interface BackupPage {
  items: Backup[]
  total: number
}

/** 后端默认 / 上限 —— 与 Rust `BACKUP_PAGE_DEFAULT_LIMIT / MAX_LIMIT` 一致。 */
export const BACKUP_PAGE_DEFAULT_LIMIT = 50
export const BACKUP_PAGE_MAX_LIMIT = 200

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
  /** 仅 anthropic 系消费；空 → 全部角色继承默认模型。 */
  role_mappings?: RoleMappingInput[]
  /** 默认模型是否启用 1M 上下文。 */
  default_model_1m?: boolean
}

export interface MultiApplyResult {
  binding: Binding
  per_target: PerTargetResult[]
}

/** `POST /api/agent-provider/agents/:id/refresh-baseline` 的 per-role 结果。
 *  status 决定 UI 提示;error 在 Failed 时带可读原因。
 *  - updated: 磁盘文件已读取 + 白名单过滤 + upsert 成功, DB 基线已刷新
 *  - skipped: 该 (agent, role) 没 builtin 路径(custom agent 等)
 *  - not_found: 磁盘文件不存在(用户没装过 agent 或路径写错)
 *  - failed: 读盘 / parse / upsert 失败
 */
export type RefreshBaselineStatus = 'updated' | 'skipped' | 'not_found' | 'failed'

export interface RefreshBaselineResult {
  agent_id: string
  role: string
  path: string
  status: RefreshBaselineStatus
  error: string | null
}

export interface TestReport {
  list_ok: boolean
  chat_ok: boolean
  latency_ms: number
  error: string | null
}

export type AgentTestStatus =
  | 'success'
  | 'failed'
  | 'idle_timeout'
  | 'total_timeout'
  | 'unknown_provider'
  | 'binary_not_found'
  | 'spawn_failed'

export interface AgentTestReport {
  agent_id: string
  status: AgentTestStatus
  exit_code: number | null
  duration_ms: number
  stdout_tail: string
  stderr_tail: string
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
