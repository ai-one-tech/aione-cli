export type ActionDefinition = {
  id: string
  name: string
  group: string
  type?: 'shell'
  action_type?: 'shell'
  cwd?: string
  env: Record<string, string>
  env_file?: string
  env_files?: string[]
  command: string
  /**
   * UUID v4 of an entry in the credentials file. When set, the spawned
   * Action shell child is switched to the OS user described by that
   * credential before exec (POSIX only). Ignored on Windows.
   */
  user_credential_id?: string | null
}

export type ActionRunStatus = 'running' | 'stopping' | 'exited' | 'failed' | 'stopped' | 'abandoned'
export type ActionStatusFilter = ActionRunStatus | 'not_run'
export type ActivePanel =
  | 'actions'
  | 'pm2'
  | 'probe'
  | 'agent-provider'
  | 'runner'
  | `term-grid:${string}`
export type ToastTone = 'success' | 'error'

export type ToastMessage = {
  id: number
  tone: ToastTone
  message: string
}

export type AppSettings = {
  terminal_log_lines: number
  terminal_log_bytes_per_line: number
  terminal_log_bytes_per_run: number
  terminal_log_list_lines: number
  probe_retention_days: number
  runs_retention_days: number
  pm2_poll_interval_secs: number
  term_grid_poll_interval_secs: number
  auto_start_delay_secs: number
  /** localtunnel `--host` 服务器地址；留空 = lt 默认服务器。 */
  lt_host: string
  /** lt 服务器域名后缀，仅供前台预览自定义子域名（`<label>.<suffix>`）。 */
  lt_domain_suffix: string
  /** 端口探测循环间隔（秒）。 */
  port_probe_interval_secs: number
}

/** 端口的动态域名（localtunnel）状态。见后端 `tunnel::TunnelInfo`。 */
export type PortTunnelStatus = 'starting' | 'active' | 'error' | 'stopped'

export type PortTunnelInfo = {
  /** 是否已在库里配置（enabled）。 */
  enabled: boolean
  /** 子域名标签；null = 随机分配。 */
  subdomain: string | null
  /** 当前/上次分配到的公网 URL。 */
  url: string | null
  status: PortTunnelStatus
  /** 错误态说明（如未安装 lt）。 */
  error?: string | null
  /** 是否随目标（action run / pm2 进程）重新出现而自动拉起隧道。 */
  auto_start: boolean
}

export type PortEntry = {
  port: number
  /** 无配置且无活跃隧道时省略。 */
  tunnel?: PortTunnelInfo | null
}

/** realtime `ports` topic 的按目标帧。target_kind: 'action' | 'pm2'。 */
export type PortsEvent = {
  target_kind: string
  target_id: string
  ports: PortEntry[]
}

export type AutoStartEntry = {
  target_kind: 'action' | 'term_grid'
  target_id: string
  enabled: boolean
  created_at: string
  updated_at: string
}

export type ProbeEvent = {
  id: string
  app_id: string
  session_id: string
  type: string
  source?: string | null
  level?: string | null
  message?: string | null
  location?: string | null
  payload: unknown
  created_at: string
}

export type ProbeSessionSummary = {
  app_id: string
  session_id: string
  event_count: number
  first_at: string
  last_at: string
}

export type McpInfo = {
  path: string
  enabled: boolean
  token: string | null
}

export type ActionRunEvent = {
  run_id: string
  action_id: string
  kind: 'log' | 'status' | 'created' | 'removed'
  stream: string
  data: string
  status?: ActionRunStatus
  created_at: string
  /** 已运行秒数(已规范化:任意 kind 的事件帧都可能在 run 处于 running 状态时由服务端 push_event / push_op_event / push_created_event 共享的 compute_uptime_secs 填入,其它状态保持 undefined;后端 skip_serializing_if 会省略该字段)。
   *  这样 ActionCard 拿到任意一条 running 期间的事件都能立刻把最新秒数同步进 cache。
   */
  uptime_secs?: number
}

export type ActionRun = {
  id: string
  action_id: string
  action_name: string
  group: string
  rendered_command: string
  cwd?: string
  status: ActionRunStatus
  exit_code?: number
  started_at: string
  finished_at?: string
  /** 已运行秒数。仅在 status === 'running' 时由服务端 snapshot / heartbeat
   *  实时计算并填充，前端直接读取展示。 */
  uptime_secs?: number
  /** May be omitted entirely when the list endpoint was called with
   *  `include_logs=none`. Callers should treat undefined as "not requested". */
  logs?: ActionRunEvent[]
  /** 前端本地字段（后端从不下发）。每次一次真正的「清空日志」操作
   *  （WS `op_logs_cleared` 帧或 clear-logs mutation 成功）落到这个
   *  run 上时自增。ActionCard / ActionLogsDialog 用它的变化驱动
   *  useLogPagination 的 resetKey —— 不能用 `logs.length` 从非空变
   *  空来推断，因为该 run 进入终态后 `logs` 早就可能已经因为
   *  `invalidateQueries(['action-runs'])` 触发的 summary 重拉变成
   *  空数组，此时再点清空,`logs.length` 不会再发生 0→0 之外的变化。 */
  logsClearedAt?: number
}

/**
 * 方案 B (PR 4): 后端 RunRecord 不再携带 stdout / stderr 字段,
 * 前端 ActionHistoryDialog 也不再读 record.stdout/stderr. 详情日志
 * 走 `/api/action-runs/:id/logs?offset=N&limit=M` (useLogPagination).
 *
 * 这里保留两个字段为可选 + `unknown` 占位, 仅用于兼容老版本后端响应
 * (如果有缓存的 JSON 反序列化). 新代码不要再读这两个字段.
 */
export type ActionHistoryRecord = {
  id: string
  command_id: string
  action_name?: string
  group?: string
  rendered_command: string
  cwd?: string
  /** @deprecated 后端已删除字段, 仅保留类型占位. */
  stdout?: unknown
  /** @deprecated 后端已删除字段, 仅保留类型占位. */
  stderr?: unknown
  status: number
  state: ActionRunStatus | string
  created_at: string
  started_at: string
  finished_at?: string
  updated_at: string
}

export type Pm2Process = {
  id: number
  name: string
  namespace: string
  status: string
  cpu: number
  memory: number
  restarts: number
  uptime?: number
  cwd?: string
  script?: string
  interpreter?: string
}

export type Pm2LogEvent = {
  stream: string
  data: string
}

export type ActionFormState = {
  name: string
  group: string
  cwd: string
  envText: string
  envFile: string
  command: string
  userCredentialId: string
}

export type TermGridLink = {
  id: string
  name: string
  path: string
  action_count: number
}

export type TermGridLinkFormState = {
  path: string
}

export type Pm2FormState = {
  name: string
  namespace: string
  cwd: string
  command: string
}

export const emptyForm: ActionFormState = {
  name: '',
  group: 'default',
  cwd: '',
  envText: '',
  envFile: '',
  command: '',
  userCredentialId: '',
}

export const emptyTermGridLinkForm: TermGridLinkFormState = {
  path: '',
}

export const emptyPm2Form: Pm2FormState = {
  name: '',
  namespace: '',
  cwd: '',
  command: '',
}

// --- User credential types (POSIX only; see backend credentials module) ---

export type CredentialInput = {
  id: string
  username: string
  /** Optional; when omitted in a PUT body the server keeps the existing password. */
  password?: string
  display_name?: string | null
  /** Server-managed; clients should round-trip it but the server always overwrites. */
  last_verified_at?: number | null
}

export type Credential = {
  id: string
  username: string
  display_name?: string | null
  last_verified_at?: number | null
  password_set: boolean
}

export type CredentialListResponse = {
  credentials: Credential[]
}

export type VerifyResult = {
  ok: boolean
  reason: string | null
  verified_at: number | null
}

export type PlatformInfo = {
  platform: 'linux' | 'macos' | 'windows' | 'unix' | 'other'
  runtime_uid: number
}
