import type { ActionStatusFilter } from '../types'

export type FilterType = 'actions' | 'pm2' | 'termgrid'

export type ItemFilterState = {
  groups: string[]
  statuses: string[]
  namespaces?: string[]
  file?: string
  linkId?: string
}

export type FilterCache = {
  [type: string]: {
    [fileKey: string]: ItemFilterState
  }
}

export const FILTER_STORAGE_KEY = 'aione:panel-filters'

export function normalizePath(path: string): string {
  if (!path) return ''
  const trimmed = path.trim()
  if (trimmed === '/' || trimmed === '') return trimmed
  return trimmed.replace(/\/+$/, '')
}

export function loadFilterCache(): FilterCache {
  try {
    const raw =
      localStorage.getItem(FILTER_STORAGE_KEY) ||
      localStorage.getItem('aione-cli-panel-filters') ||
      localStorage.getItem('aione:filters')
    if (!raw) return {}
    const parsed = JSON.parse(raw)
    if (parsed && typeof parsed === 'object') {
      return parsed as FilterCache
    }
  } catch (err) {
    console.error('Failed to load filter cache from localStorage', err)
  }
  return {}
}

export function saveFilterCache(cache: FilterCache): void {
  try {
    const serialized = JSON.stringify(cache)
    localStorage.setItem(FILTER_STORAGE_KEY, serialized)
  } catch (err) {
    console.error('Failed to save filter cache to localStorage', err)
  }
}

export function getCachedFilters(
  cache: FilterCache,
  type: FilterType,
  fileKey: string = '',
  aliasKey?: string,
): { groups: string[]; statuses: string[] } {
  const typeCandidates: string[] = [type]
  if (type === 'actions') typeCandidates.push('快捷指令')
  if (type === 'termgrid') typeCandidates.push('termGrid', 'term-grid')
  if (type === 'pm2') typeCandidates.push('PM2')

  let firstFound: { groups: string[]; statuses: string[] } | null = null

  for (const t of typeCandidates) {
    const groupMap = cache[t]
    if (!groupMap) continue

    const candidates = [fileKey]
    if (aliasKey && aliasKey !== fileKey) candidates.push(aliasKey)
    if (fileKey) {
      candidates.push(normalizePath(fileKey))
      candidates.push(normalizePath(fileKey) + '/')
    }
    if (aliasKey) {
      candidates.push(normalizePath(aliasKey))
      candidates.push(normalizePath(aliasKey) + '/')
    }

    for (const key of candidates) {
      if (groupMap[key]) {
        const item = groupMap[key]
        const groups = Array.isArray(item.groups)
          ? item.groups
          : Array.isArray(item.namespaces)
            ? item.namespaces
            : []
        const statuses = Array.isArray(item.statuses) ? item.statuses : []
        if (groups.length > 0 || statuses.length > 0) {
          return { groups, statuses }
        }
        if (!firstFound) {
          firstFound = { groups, statuses }
        }
      }
    }

    for (const item of Object.values(groupMap)) {
      if (!item) continue
      const matchesId = (aliasKey && item.linkId === aliasKey) || (fileKey && item.linkId === fileKey)
      const matchesFile =
        (fileKey && item.file && normalizePath(item.file) === normalizePath(fileKey)) ||
        (aliasKey && item.file && normalizePath(item.file) === normalizePath(aliasKey))
      if (matchesId || matchesFile) {
        const groups = Array.isArray(item.groups)
          ? item.groups
          : Array.isArray(item.namespaces)
            ? item.namespaces
            : []
        const statuses = Array.isArray(item.statuses) ? item.statuses : []
        if (groups.length > 0 || statuses.length > 0) {
          return { groups, statuses }
        }
        if (!firstFound) {
          firstFound = { groups, statuses }
        }
      }
    }
  }

  return firstFound ?? { groups: [], statuses: [] }
}

export function updateCachedFilters(
  cache: FilterCache,
  type: FilterType,
  fileKey: string = '',
  updater: (prev: ItemFilterState) => ItemFilterState,
  meta?: { linkId?: string; file?: string },
): FilterCache {
  const current = getCachedFilters(cache, type, fileKey, meta?.linkId)
  const nextItem = updater({
    groups: current.groups,
    statuses: current.statuses,
    ...(meta?.file ? { file: meta.file } : {}),
    ...(meta?.linkId ? { linkId: meta.linkId } : {}),
    ...(type === 'pm2' ? { namespaces: current.groups } : {}),
  })

  // 主 key 使用规范格式：如果是 pm2 或 actions 则留空 ""
  const primaryFileKey = type === 'termgrid' ? (meta?.file ? normalizePath(meta.file) : fileKey) : ''

  const groupMap = { ...(cache[type] ?? {}) }
  groupMap[primaryFileKey] = nextItem

  // 若为 termgrid，兼顾多种索引方式（带/不带斜杠、linkId）
  if (type === 'termgrid') {
    if (meta?.file) {
      const norm = normalizePath(meta.file)
      groupMap[norm] = nextItem
      groupMap[`${norm}/`] = nextItem
    }
    if (meta?.linkId) {
      groupMap[meta.linkId] = nextItem
    }
    if (fileKey && fileKey !== primaryFileKey) {
      groupMap[fileKey] = nextItem
    }
  }

  return {
    ...cache,
    [type]: groupMap,
  }
}

export function removeTermGridFromCache(
  cache: FilterCache,
  linkId: string,
  filePath?: string,
): FilterCache {
  const termgridMap = { ...(cache.termgrid ?? {}) }
  delete termgridMap[linkId]
  if (filePath) {
    const norm = normalizePath(filePath)
    delete termgridMap[norm]
    delete termgridMap[`${norm}/`]
  }
  for (const k of Object.keys(termgridMap)) {
    const item = termgridMap[k]
    if (item?.linkId === linkId || (filePath && item?.file && normalizePath(item.file) === normalizePath(filePath))) {
      delete termgridMap[k]
    }
  }
  return {
    ...cache,
    termgrid: termgridMap,
  }
}
