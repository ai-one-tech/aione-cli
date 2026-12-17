import { api } from '../../lib/api'
import type { CellInput, CellPatch, Group } from './types'

function base(linkId: string) {
  return `/api/term-grid/links/${encodeURIComponent(linkId)}/groups`
}

export function listGroups(linkId: string, signal?: AbortSignal) {
  return api<Group[]>(base(linkId), { signal })
}

export function createGroup(linkId: string, body: { file: string; name?: string }) {
  return api<Group>(base(linkId), { method: 'POST', body: JSON.stringify(body) })
}

export function renameGroup(linkId: string, file: string, name: string) {
  return api<Group>(`${base(linkId)}/${encodeURIComponent(file)}`, {
    method: 'PATCH',
    body: JSON.stringify({ name }),
  })
}

export function deleteGroup(linkId: string, file: string) {
  return api<{ ok: boolean }>(`${base(linkId)}/${encodeURIComponent(file)}`, { method: 'DELETE' })
}

export function createCell(linkId: string, file: string, body: CellInput) {
  return api<Group>(`${base(linkId)}/${encodeURIComponent(file)}/cells`, {
    method: 'POST',
    body: JSON.stringify(body),
  })
}

export function updateCell(linkId: string, file: string, cellId: string, patch: CellPatch) {
  return api<Group>(`${base(linkId)}/${encodeURIComponent(file)}/cells/${encodeURIComponent(cellId)}`, {
    method: 'PATCH',
    body: JSON.stringify(patch),
  })
}

/** “清空”cell：变回空占位，位置不变。 */
export function clearCell(linkId: string, file: string, cellId: string) {
  return api<Group>(`${base(linkId)}/${encodeURIComponent(file)}/cells/${encodeURIComponent(cellId)}`, {
    method: 'DELETE',
  })
}
