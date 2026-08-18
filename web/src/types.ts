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
}

export type ActionRunStatus = 'running' | 'exited' | 'failed' | 'stopped' | 'abandoned'
export type ActionStatusFilter = ActionRunStatus | 'not_run'
export type ActivePanel = 'actions' | 'pm2' | 'probe' | `term-grid:${string}`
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
  kind: 'log' | 'status'
  stream: string
  data: string
  status?: ActionRunStatus
  created_at: string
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
}

export type ActionHistoryRecord = {
  id: string
  command_id: string
  action_name?: string
  group?: string
  rendered_command: string
  cwd?: string
  stdout: string
  stderr: string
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
