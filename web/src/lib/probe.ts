import type { ProbeEvent } from '../types'

export function probeLevelTone(level?: string | null): 'default' | 'success' | 'warning' | 'danger' {
  if (level === 'error' || level === 'fatal') return 'danger'
  if (level === 'warn' || level === 'warning') return 'warning'
  if (level === 'info') return 'success'
  return 'default'
}

function matchesSearch(values: Array<string | null | undefined>, query: string) {
  if (!query) return true
  return values.some((value) => String(value ?? '').toLowerCase().includes(query))
}

function payloadToText(payload: unknown): string {
  if (payload == null) return ''
  if (typeof payload === 'string') return payload
  try {
    return JSON.stringify(payload)
  } catch {
    return String(payload)
  }
}

export function probeEventMatchesSearch(event: ProbeEvent, query: string) {
  if (!query) return true
  const needle = query.toLowerCase()
  const haystacks: Array<string | null | undefined> = [
    event.app_id,
    event.session_id,
    event.type,
    event.level,
    event.message,
    event.location,
  ]
  if (haystacks.some((value) => String(value ?? '').toLowerCase().includes(needle))) {
    return true
  }
  return payloadToText(event.payload).toLowerCase().includes(needle)
}
