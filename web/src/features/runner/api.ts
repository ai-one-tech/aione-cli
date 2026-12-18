// web/src/features/runner/api.ts
import { api } from '../../lib/api'

export type RunnerState = 'connecting' | 'online' | 'offline' | 'paused'

export type RunnerStatus = {
  state: RunnerState
  pid: number
  started_at: string
  server_url: string
  ws_endpoint: string
  last_error: string | null
  connected_at: string | null
  last_heartbeat_at: string | null
  heartbeat_count: number
  last_scan_at: string | null
  reconnect_count: number
}

export type RunnerInfo = {
  /** config.yaml 中是否已存在 Runner 身份。 */
  configured: boolean
  /** Runner 进程是否存活（状态快照近期有刷新）。 */
  alive: boolean
  paused: boolean
  identity: {
    machine_id: string
    worker_id: string | null
    workspace_id: string
    server_url: string
    token_set: boolean
    token_masked: string | null
  } | null
  status: RunnerStatus | null
  heartbeat_interval_secs: number
  runner_version: string
  report: {
    computer_name: string | null
    os_name: string | null
    os_version: string | null
    mac_addresses: string | null
    internal_ips: string | null
    cpu: string | null
    memory: string | null
  }
}

export type RunnerEvent = { id: number; ts: string; level: 'info' | 'warn' | 'error'; message: string }

export type RunnerTask = {
  id: string
  correlation_id: string
  purpose: string
  provider: string
  model_id: string | null
  status: string
  exit_code: number | null
  duration_ms: number
  started_at: string
  finished_at: string
  error_message: string | null
  report_status: string | null
  reported_at: string | null
  report_error: string | null
}

export type RunnerTaskDetail = RunnerTask & {
  binary: string
  args: string
  stdout_tail: string
  stderr_tail: string
}

export type RunnerConfigUpdate = { worker_id?: string; token?: string; server_url?: string }

const post = (path: string) => api<{ ok: boolean }>(path, { method: 'POST' })

export const runnerApi = {
  get: () => api<RunnerInfo>('/api/runner'),
  events: (limit = 200) => api<RunnerEvent[]>(`/api/runner/events?limit=${limit}`),
  tasks: (limit = 50) => api<RunnerTask[]>(`/api/runner/tasks?limit=${limit}`),
  task: (id: string) => api<RunnerTaskDetail>(`/api/runner/tasks/${encodeURIComponent(id)}`),
  start: () => post('/api/runner/start'),
  restart: () => post('/api/runner/restart'),
  pause: () => post('/api/runner/pause'),
  resume: () => post('/api/runner/resume'),
  updateConfig: (body: RunnerConfigUpdate) =>
    api<{ ok: boolean }>('/api/runner/config', { method: 'PUT', body: JSON.stringify(body) }),
}
