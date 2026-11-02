import { api } from '../../lib/api'
import type {
  GitRepo,
  GitRepoDetail,
  GitRunningCells,
  GitWriteOp,
  GitWriteOutcome,
  GitWriteRequest,
} from './types'

export function listGitRepos(signal?: AbortSignal) {
  return api<GitRepo[]>('/api/git/repos', { signal })
}

/** 重算关联者并异步刷新；结果经 realtime `git_repos` topic 推送。 */
export function refreshGitRepos(options: { ids?: string[]; force?: boolean } = {}) {
  return api<GitRepo[]>('/api/git/repos/refresh', {
    method: 'POST',
    body: JSON.stringify(options),
  })
}

export function refreshGitRepo(id: string, force = false) {
  return api<GitRepo>(`/api/git/repos/${id}/refresh`, {
    method: 'POST',
    body: JSON.stringify({ force }),
  })
}

export function getGitRepoDetail(id: string, signal?: AbortSignal) {
  return api<GitRepoDetail>(`/api/git/repos/${id}/detail`, { signal })
}

export function getGitRunningCells(id: string) {
  return api<GitRunningCells>(`/api/git/repos/${id}/running-cells`)
}

/** 同步等待写操作结束；失败时抛出的 Error.message 即 git 原始 stderr。 */
export function runGitOp(id: string, op: GitWriteOp, body: GitWriteRequest = {}) {
  return api<GitWriteOutcome>(`/api/git/repos/${id}/ops/${op}`, {
    method: 'POST',
    body: JSON.stringify(body),
  })
}
