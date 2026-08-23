import type { ActionDefinition, ActionFormState, ActionRunStatus, ActionStatusFilter } from '../types'
import { emptyForm } from '../types'

export const statusFilters: ActionStatusFilter[] = ['not_run', 'running', 'stopping', 'exited', 'failed', 'stopped', 'abandoned']

export function groupName(group?: string) {
  return group?.trim() || 'default'
}

export function formFromAction(action?: ActionDefinition): ActionFormState {
  if (!action) return emptyForm
  return {
    name: action.name,
    group: groupName(action.group),
    cwd: action.cwd ?? '',
    envText: Object.entries(action.env ?? {})
      .map(([key, value]) => `${key}=${value}`)
      .join('\n'),
    envFile: action.env_file ?? '',
    command: action.command,
    userCredentialId: action.user_credential_id ?? '',
  }
}

export function envFromText(text: string) {
  return text
    .split('\n')
    .map((line) => line.trim())
    .filter(Boolean)
    .reduce<Record<string, string>>((env, line) => {
      const index = line.indexOf('=')
      if (index > 0) {
        env[line.slice(0, index).trim()] = line.slice(index + 1)
      }
      return env
    }, {})
}

export function actionPayload(form: ActionFormState) {
  const userCredentialId = form.userCredentialId.trim()
  return {
    name: form.name.trim(),
    group: groupName(form.group),
    cwd: form.cwd.trim() || undefined,
    env: envFromText(form.envText),
    env_file: form.envFile.trim() || undefined,
    type: 'shell',
    command: form.command,
    user_credential_id: userCredentialId || undefined,
  }
}

export function statusTone(status: ActionRunStatus | 'not_run') {
  if (status === 'running') return 'running'
  if (status === 'stopping') return 'warning'
  if (status === 'exited') return 'success'
  if (status === 'failed') return 'danger'
  if (status === 'stopped') return 'warning'
  // Abandoned: not an error, not a success — aione lost control of the
  // child after a hard restart. Render it as a neutral disabled tone so
  // users see it as "this is historical, the service no longer tracks it"
  // rather than a live failure.
  if (status === 'abandoned') return 'default'
  return 'default'
}

function matchesSearch(values: Array<number | string | undefined>, query: string) {
  if (!query) return true
  return values.some((value) => String(value ?? '').toLowerCase().includes(query))
}

export function actionMatchesSearch(action: ActionDefinition, query: string) {
  const envValues = Object.entries(action.env ?? {}).flatMap(([key, value]) => [key, value])
  return matchesSearch([action.name, action.id, action.command, action.cwd, action.env_file, ...(action.env_files ?? []), ...envValues], query)
}
