import type { McpInfo } from '../types'

const defaultApiBaseUrl = import.meta.env.DEV ? 'http://127.0.0.1:37891' : ''
const apiBaseUrl = (import.meta.env.VITE_API_BASE_URL ?? defaultApiBaseUrl).replace(/\/$/, '')

export function apiUrl(path: string): string {
  if (/^https?:\/\//.test(path)) {
    return path
  }
  return `${apiBaseUrl}${path.startsWith('/') ? path : `/${path}`}`
}

export async function api<T>(path: string, init?: RequestInit): Promise<T> {
  const headers = new Headers(init?.headers)
  if (init?.body !== undefined && !headers.has('content-type')) {
    headers.set('content-type', 'application/json')
  }
  const response = await fetch(apiUrl(path), {
    credentials: 'include',
    ...init,
    headers,
  })
  if (!response.ok) {
    const text = await response.text()
    let message = text || response.statusText
    try {
      const parsed = JSON.parse(text) as { error?: string }
      message = parsed.error || message
    } catch {
      // Keep the original response text when it is not JSON.
    }
    throw new Error(message)
  }
  return response.json()
}

export type AuthStatus = {
  enabled: boolean
  authenticated: boolean
  version?: string
}

export function authStatus(signal?: AbortSignal) {
  return api<AuthStatus>('/api/auth/status', { signal })
}

export function login(token: string) {
  return api<AuthStatus>('/api/auth/login', {
    method: 'POST',
    body: JSON.stringify({ token }),
  })
}

export function logout() {
  return api<AuthStatus>('/api/auth/logout', {
    method: 'POST',
    body: JSON.stringify({}),
  })
}

export function mcpInfo(signal?: AbortSignal) {
  return api<McpInfo>('/api/mcp/info', { signal })
}

// --- User credential management (POSIX only) ---

import type {
  Credential,
  CredentialInput,
  CredentialListResponse,
  PlatformInfo,
  VerifyResult,
} from '../types'

export function listCredentials(signal?: AbortSignal) {
  return api<CredentialListResponse>('/api/settings/users', { signal })
}

export function putCredentials(credentials: CredentialInput[]) {
  return api<CredentialListResponse>('/api/settings/users', {
    method: 'PUT',
    body: JSON.stringify({ credentials }),
  })
}

export function deleteCredential(id: string) {
  return api<{ ok: boolean; id: string }>(`/api/settings/users/${encodeURIComponent(id)}`, {
    method: 'DELETE',
  })
}

export function verifyCredential(body: { id?: string; username?: string; password: string }) {
  return api<VerifyResult>('/api/settings/users/verify', {
    method: 'POST',
    body: JSON.stringify(body),
  })
}

export function getPlatformInfo(signal?: AbortSignal) {
  return api<PlatformInfo>('/api/settings/platform', { signal })
}

// --- Coding Tools: 本地工具 ---

export type LocalToolDescriptor = {
  id: string
  /**
   * 后端下发的兜底名称（固定中文，见 `src/tools.rs::list_tools`）。
   * UI 优先按 `id` 查 i18n（`localTools.items.<id>.name`），只有查不到时才用它。
   */
  name: string
  /** 同 `name`：后端兜底描述，UI 优先查 `localTools.items.<id>.description`。 */
  description: string
}

export type LocalProcessPort = {
  protocol: 'tcp' | 'udp' | string
  address: string
  port: string
}

export type LocalProcess = {
  pid: number
  process_name: string | null
  exe_path: string | null
  cmd: string[]
  /** 进程正在监听的本地端口；空数组表示不监听任何端口。 */
  ports: LocalProcessPort[]
}

export type StopProcessResult = {
  pid: number
  force: boolean
  stopped: boolean
  /** 后端下发的兜底文案（固定中文）。UI 优先用 `note_code` 查 i18n。 */
  note: string
  /**
   * `note` 的机器可读版本，用于查 `localProcesses.note.*`。
   * 旧后端不返回该字段，所以是可选的 —— 缺失时 UI 回退到 `note`。
   */
  note_code?: 'terminate_process' | 'sigkill' | 'sigterm' | string
  /** 信号已送达但进程还在；UI 据此套 `localProcesses.note.stillRunning` 模板。 */
  still_running?: boolean
}

export function listLocalTools(signal?: AbortSignal) {
  return api<LocalToolDescriptor[]>('/api/tools', { signal })
}

export function listLocalProcesses(signal?: AbortSignal) {
  return api<LocalProcess[]>('/api/tools/local-processes', { signal })
}

export function stopLocalProcess(pid: number, force: boolean) {
  return api<StopProcessResult>(
    `/api/tools/local-processes/processes/${encodeURIComponent(String(pid))}/stop`,
    {
      method: 'POST',
      body: JSON.stringify({ force }),
    },
  )
}

export type SqlQueryResult = {
  columns: string[]
  rows: Array<Array<string | number | boolean | null>>
  row_count: number
  truncated: boolean
  elapsed_ms: number
}

export function runSqlQuery(sql: string, signal?: AbortSignal) {
  return api<SqlQueryResult>('/api/tools/sql-query', {
    method: 'POST',
    body: JSON.stringify({ sql }),
    signal,
  })
}

// --- Coding Tools: 内网穿透 ---

export type IntranetTunnelSource = 'manual' | 'action' | 'pm2'
export type IntranetTunnelStatus = 'starting' | 'running' | 'stopped' | 'error'

/** 内网穿透实现方式；目前只有 `localtunnel`，未来接入 ngrok/frp 等时在此扩展联合类型。 */
export type IntranetTunnelProvider = 'localtunnel'

export type IntranetTunnelRecord = {
  id: string
  binding_key: string
  source: IntranetTunnelSource
  provider: IntranetTunnelProvider
  target_kind: string | null
  target_id: string | null
  name: string
  forward_host: string
  port: number
  subdomain: string | null
  lt_host: string | null
  auto_start: boolean
  status: IntranetTunnelStatus
  last_url: string | null
  error: string | null
  created_at: string
  updated_at: string
}

export function listIntranetTunnels(signal?: AbortSignal) {
  return api<IntranetTunnelRecord[]>('/api/tools/intranet-tunnel/tunnels', { signal })
}

export function createIntranetTunnel(body: {
  provider: IntranetTunnelProvider
  name: string
  forward_host: string
  port: number
  subdomain?: string
  auto_start: boolean
}) {
  return api<IntranetTunnelRecord>('/api/tools/intranet-tunnel/tunnels', {
    method: 'POST',
    body: JSON.stringify(body),
  })
}

export function updateIntranetTunnel(
  id: string,
  body: {
    name: string
    forward_host: string
    port: number
    subdomain?: string
    auto_start: boolean
  },
) {
  return api<IntranetTunnelRecord>(
    `/api/tools/intranet-tunnel/tunnels/${encodeURIComponent(id)}`,
    { method: 'PUT', body: JSON.stringify(body) },
  )
}

export function startIntranetTunnel(id: string) {
  return api<IntranetTunnelRecord>(
    `/api/tools/intranet-tunnel/tunnels/${encodeURIComponent(id)}/start`,
    { method: 'POST' },
  )
}

export function stopIntranetTunnel(id: string) {
  return api<IntranetTunnelRecord>(
    `/api/tools/intranet-tunnel/tunnels/${encodeURIComponent(id)}/stop`,
    { method: 'POST' },
  )
}

export function deleteIntranetTunnel(id: string) {
  return api<{ ok: boolean }>(
    `/api/tools/intranet-tunnel/tunnels/${encodeURIComponent(id)}`,
    { method: 'DELETE' },
  )
}
