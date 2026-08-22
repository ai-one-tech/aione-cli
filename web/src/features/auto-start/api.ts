import { api } from '../../lib/api'
import type { AutoStartEntry } from '../../types'

export function fetchAutoStartEntries(): Promise<AutoStartEntry[]> {
  return api<AutoStartEntry[]>('/api/auto-start')
}

export function setAutoStart(
  targetKind: 'action' | 'term_grid',
  targetId: string,
  enabled: boolean,
): Promise<AutoStartEntry> {
  return api<AutoStartEntry>(
    `/api/auto-start/${targetKind}/${encodeURIComponent(targetId)}`,
    {
      method: 'PUT',
      body: JSON.stringify({ enabled }),
    },
  )
}

export function runActionNow(targetId: string): Promise<unknown> {
  return api(`/api/actions/${encodeURIComponent(targetId)}/run`, {
    method: 'POST',
    body: JSON.stringify({}),
  })
}

export function runTermGridCellNow(targetId: string): Promise<unknown> {
  return api(
    `/api/term-grid/actions/${encodeURIComponent(targetId)}/run`,
    {
      method: 'POST',
      body: JSON.stringify({}),
    },
  )
}

export type AutoStartScope =
  | { kind: 'actions' }
  | { kind: 'term-grid'; linkId: string }

export interface AutoStartItem {
  id: string
  name: string
  running: boolean
}
