import type { Pm2FormState, Pm2Process } from '../types'

export function pm2Tone(status: string): 'default' | 'success' | 'warning' | 'danger' {
  if (status === 'online') return 'success'
  if (status === 'stopped' || status === 'stopping') return 'warning'
  if (status === 'errored' || status === 'launching') return 'danger'
  return 'default'
}

export function formatBytes(bytes: number) {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B'
  const units = ['B', 'KB', 'MB', 'GB']
  let value = bytes
  let unit = 0
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024
    unit += 1
  }
  return `${value.toFixed(unit === 0 ? 0 : 1)} ${units[unit]}`
}

export function formatUptime(startedAt?: number) {
  if (!startedAt) return '-'
  const seconds = Math.max(0, Math.floor((Date.now() - startedAt) / 1000))
  const hours = Math.floor(seconds / 3600)
  const minutes = Math.floor((seconds % 3600) / 60)
  if (hours > 0) return `${hours}h ${minutes}m`
  return `${minutes}m`
}

export function pm2Payload(form: Pm2FormState) {
  return {
    name: form.name.trim(),
    namespace: form.namespace.trim() || undefined,
    cwd: form.cwd.trim() || undefined,
    command: form.command.trim(),
  }
}

function matchesSearch(values: Array<number | string | undefined>, query: string) {
  if (!query) return true
  return values.some((value) => String(value ?? '').toLowerCase().includes(query))
}

export function pm2ProcessMatchesSearch(process: Pm2Process, query: string) {
  return matchesSearch([process.name, process.namespace, process.id, process.cwd, process.script, process.interpreter], query)
}

export function pm2ActionSuccessMessage(action: 'start' | 'stop' | 'restart' | 'reload') {
  const messages = {
    start: 'PM2 started',
    stop: 'PM2 stopped',
    restart: 'PM2 restarted',
    reload: 'PM2 reloaded',
  }
  return messages[action]
}
