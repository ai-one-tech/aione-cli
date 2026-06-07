export async function api<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await fetch(path, {
    credentials: 'include',
    headers: { 'content-type': 'application/json', ...(init?.headers ?? {}) },
    ...init,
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

export function authStatus() {
  return api<AuthStatus>('/api/auth/status')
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
