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
  name: string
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
  note: string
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
