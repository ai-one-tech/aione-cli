export type GitAssociator = {
  id: string
  name: string
  kind: string
}

export type GitRepo = {
  id: string
  root: string
  name: string
  /** 首次刷新完成前为 false。 */
  loaded: boolean
  branch: string | null
  detached: boolean
  upstream: string | null
  /** 无 upstream 时为 null。 */
  ahead: number | null
  /** 无 upstream 或 fetch 失败时为 null（「不可用」，不是 0）。 */
  behind: number | null
  dirty_count: number
  operation: string | null
  read_only: boolean
  last_fetch_at: string | null
  refreshing: boolean
  /** 正在执行的写操作名；null 表示空闲。 */
  writing: string | null
  last_error: string | null
  associators: GitAssociator[]
}

export type GitEvent =
  | ({ kind: 'upsert' } & GitRepo)
  | { kind: 'removed'; id: string }

export type GitBranch = {
  name: string
  kind: 'local' | 'remote'
  current: boolean
  checkout_target: string
}

export type GitCommit = {
  hash: string
  short: string
  author: string
  date: string
  subject: string
}

export type GitFileChange = {
  path: string
  index: string
  worktree: string
}

export type GitRemote = {
  name: string
  url: string
}

export type GitRepoDetail = {
  snapshot: GitRepo
  remotes: GitRemote[]
  branches: GitBranch[]
  behind_commits: GitCommit[]
  ahead_commits: GitCommit[]
  synced_commits: GitCommit[]
  files: GitFileChange[]
}

export type GitRunningCells = {
  count: number
  cells: GitAssociator[]
}

export type GitWriteOp = 'commit' | 'push' | 'pull' | 'fetch' | 'checkout'

export type GitWriteRequest = {
  message?: string
  files?: string[]
  branch?: string
}

export type GitWriteOutcome = {
  run_id: string
  output: string
}
