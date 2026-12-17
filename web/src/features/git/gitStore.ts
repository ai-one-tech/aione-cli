import { useSyncExternalStore } from 'react'
import { useRealtimeTopic } from '../../lib/useRealtime'
import type { GitEvent, GitRepo } from './types'

/**
 * 模块级 git 仓库池。realtime `git_repos` topic 直接喂进来（帧按仓库粒度，
 * 与 React Query 缓存无从属关系）；cell 通过 `useGitRepoForCell` 只读取用。
 * 同仓库的多个 cell 读取同一个对象，因此状态天然一致。
 */
let repos = new Map<string, GitRepo>()
const listeners = new Set<() => void>()

function commit(next: Map<string, GitRepo>) {
  repos = next
  listeners.forEach((l) => l())
}

function applySnapshot(data: GitRepo[]) {
  commit(new Map((Array.isArray(data) ? data : []).map((repo) => [repo.id, repo])))
}

function applyDelta(raw: unknown) {
  if (typeof raw !== 'object' || raw === null) return
  const event = raw as GitEvent
  const next = new Map(repos)
  if (event.kind === 'removed') {
    next.delete(event.id)
  } else if (event.kind === 'upsert') {
    const { kind: _kind, ...repo } = event
    next.set(repo.id, repo)
  } else {
    return
  }
  commit(next)
}

function subscribe(listener: () => void) {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

/** 在 TermGrid 页挂载一次，保持仓库池与后端同步。 */
export function useGitRealtime(enabled = true) {
  useRealtimeTopic<GitRepo[]>(
    'git_repos',
    { snapshot: applySnapshot, delta: applyDelta },
    enabled,
  )
}

export function useGitRepoForCell(cellId: string): GitRepo | null {
  return useSyncExternalStore(subscribe, () => {
    for (const repo of repos.values()) {
      if (repo.associators.some((a) => a.id === cellId)) return repo
    }
    return null
  })
}

export function useGitRepoById(id: string | null): GitRepo | null {
  return useSyncExternalStore(subscribe, () => (id ? (repos.get(id) ?? null) : null))
}
