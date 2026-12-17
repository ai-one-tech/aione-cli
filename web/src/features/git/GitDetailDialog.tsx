import { useEffect, useMemo, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Button } from '../../components/ui/button'
import { Checkbox } from '../../components/ui/checkbox'
import { Dialog } from '../../components/ui/dialog'
import { Textarea } from '../../components/ui/textarea'
import { useI18n } from '../../i18n'
import { cn } from '../../lib/utils'
import { getGitRepoDetail } from './api'
import { GitBranchSelect } from './GitBranchSelect'
import { GitSummary } from './GitStatusLine'
import { useGitRepoById } from './gitStore'
import { useGitOps } from './useGitOps'
import type { GitCommit, GitFileChange } from './types'

/** ISO 时间 → `YYYY-MM-DD HH:mm`（本地时区）；解析失败时原样返回。 */
function formatCommitDate(iso: string) {
  const date = new Date(iso)
  if (Number.isNaN(date.getTime())) return iso
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`
}

function CommitSection({
  title,
  tone,
  commits,
}: {
  title: string
  tone: string
  commits: GitCommit[]
}) {
  const { t } = useI18n()
  return (
    <div className="space-y-1">
      <p className={cn('text-xs font-semibold', tone)}>
        {title} <span className="tabular-nums">({commits.length})</span>
      </p>
      {commits.length === 0 ? (
        <p className="text-xs text-muted-foreground">{t('git.noCommits')}</p>
      ) : (
        <ul className="space-y-0.5">
          {commits.map((commit) => (
            <li key={commit.hash} className="flex items-baseline gap-2 text-xs" title={`${commit.hash}\n${commit.author} · ${commit.date}`}>
              <code className="shrink-0 font-mono text-muted-foreground">{commit.short}</code>
              <span className="min-w-0 flex-1 truncate">{commit.subject}</span>
              <span className="shrink-0 tabular-nums text-muted-foreground">{formatCommitDate(commit.date)}</span>
              <span className="hidden shrink-0 text-muted-foreground sm:inline">{commit.author}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

function statusCode(file: GitFileChange) {
  return `${file.index === ' ' ? '·' : file.index}${file.worktree === ' ' ? '·' : file.worktree}`
}

export function GitDetailDialog({ repoId, onClose }: { repoId: string; onClose: () => void }) {
  const { t } = useI18n()
  const queryClient = useQueryClient()
  const repo = useGitRepoById(repoId)
  const { run, error, clearError } = useGitOps(repo)
  const [selected, setSelected] = useState<Set<string>>(new Set())
  const [message, setMessage] = useState('')

  const detailQuery = useQuery({
    queryKey: ['git-detail', repoId],
    queryFn: ({ signal }) => getGitRepoDetail(repoId, signal),
    // 仓库状态经 realtime 更新；状态变化（含写后刷新）后重取详情。
  })

  // 仓库状态变化（写后刷新、外部改动等）时同步重取详情。
  const stateKey = repo
    ? `${repo.branch}|${repo.ahead}|${repo.behind}|${repo.dirty_count}|${repo.writing}|${repo.refreshing}`
    : ''
  useEffect(() => {
    if (stateKey) void queryClient.invalidateQueries({ queryKey: ['git-detail', repoId] })
  }, [stateKey, repoId, queryClient])

  const detail = detailQuery.data
  const files = detail?.files ?? []
  // 文件列表变化后，丢弃已不存在的选中项。
  useEffect(() => {
    setSelected((prev) => {
      const paths = new Set(files.map((f) => f.path))
      const next = new Set([...prev].filter((p) => paths.has(p)))
      return next.size === prev.size ? prev : next
    })
  }, [files])

  const busy = !repo || repo.writing !== null
  const locked = busy || !!repo?.read_only
  const branches = useMemo(() => detail?.branches ?? [], [detail])

  const toggle = (path: string) =>
    setSelected((prev) => {
      const next = new Set(prev)
      if (next.has(path)) next.delete(path)
      else next.add(path)
      return next
    })

  async function handleCommit() {
    clearError()
    const ok = await run('commit', { message, files: [...selected] })
    if (ok) {
      setMessage('')
      setSelected(new Set())
    }
  }

  const remotes = detail?.remotes ?? []
  const behindCommits = detail?.behind_commits ?? []
  const aheadCommits = detail?.ahead_commits ?? []
  const opLabel = (key: string, count: number | null) => (count ? `${key} (${count})` : key)

  return (
    <Dialog
      open
      onClose={onClose}
      title={repo ? `${t('git.detailTitle')} · ${repo.name}` : t('git.detailTitle')}
      className="max-w-3xl"
      bodyClassName="space-y-4"
    >
      {!repo ? (
        <p className="text-sm text-muted-foreground">{t('git.repoGone')}</p>
      ) : (
        <>
          {/* 1. 工具条：分支 + 状态 + 同步操作（最常用，放最上） */}
          <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
            <GitBranchSelect
              branches={branches}
              currentLabel={repo.detached ? t('git.detached') : '-'}
              disabled={locked || branches.length === 0}
              onSelect={(branch) => void run('checkout', { branch: branch.checkout_target })}
            />
            <GitSummary repo={repo} hideBranch />
            <div className="ml-auto flex items-center gap-2">
              <Button variant="outline" className="h-8 px-2.5 text-xs" disabled={busy} onClick={() => void run('fetch')}>
                {t('git.op.fetch')}
              </Button>
              <Button variant="outline" className="h-8 px-2.5 text-xs" disabled={locked} onClick={() => void run('pull')}>
                {opLabel(t('git.op.pull'), repo.behind)}
              </Button>
              <Button variant="outline" className="h-8 px-2.5 text-xs" disabled={locked} onClick={() => void run('push')}>
                {opLabel(t('git.op.push'), repo.ahead)}
              </Button>
            </div>
          </div>

          {/* 2. 提示 / 错误 */}
          {repo.last_error && (
            <p className="text-xs text-amber-600 dark:text-amber-400">{t('git.fetchFailed')}</p>
          )}
          {repo.read_only && (
            <p className="text-xs text-amber-600 dark:text-amber-400">{t('git.readOnlyHint')}</p>
          )}
          {error && (
            <pre className="max-h-40 overflow-auto whitespace-pre-wrap rounded-md border border-destructive/40 bg-destructive/10 p-2 font-mono text-xs text-destructive">
              {error}
            </pre>
          )}
          {detailQuery.isError && (
            <p className="text-xs text-destructive">{(detailQuery.error as Error).message}</p>
          )}

          {/* 3. 本地改动：先看改了什么，再提交 */}
          <section className="space-y-2 rounded-md border p-3">
            <div className="flex items-center justify-between">
              <h3 className="text-xs font-semibold">
                {t('git.changes')} <span className="tabular-nums">({files.length})</span>
              </h3>
              {files.length > 0 && (
                <button
                  type="button"
                  className="text-xs text-primary hover:underline"
                  onClick={() => setSelected(selected.size === files.length ? new Set() : new Set(files.map((f) => f.path)))}
                >
                  {selected.size === files.length ? t('git.selectNone') : t('git.selectAll')}
                </button>
              )}
            </div>
            {files.length === 0 ? (
              <p className="text-xs text-muted-foreground">{t('git.cleanTree')}</p>
            ) : (
              <>
                <ul className="max-h-48 space-y-0.5 overflow-auto">
                  {files.map((file) => (
                    <li key={file.path} className="flex items-center gap-2 text-xs">
                      <Checkbox checked={selected.has(file.path)} onChange={() => toggle(file.path)} disabled={locked} />
                      <code className="w-6 shrink-0 font-mono text-muted-foreground">{statusCode(file)}</code>
                      <span className="min-w-0 flex-1 truncate" title={file.path}>{file.path}</span>
                    </li>
                  ))}
                </ul>
                <Textarea
                  rows={2}
                  placeholder={t('git.commitMessage')}
                  value={message}
                  disabled={locked}
                  onChange={(event) => setMessage(event.target.value)}
                />
                <div className="flex justify-end">
                  <Button
                    className="h-8 px-3 text-xs"
                    disabled={locked || selected.size === 0 || message.trim() === ''}
                    onClick={() => void handleCommit()}
                  >
                    {t('git.commitSelected', { count: selected.size })}
                  </Button>
                </div>
              </>
            )}
          </section>

          {/* 4. 提交历史：未拉取 / 未推送为空时不占位，只在有内容时出现 */}
          <section className="space-y-3 rounded-md border p-3">
            <h3 className="text-xs font-semibold">{t('git.history')}</h3>
            {!repo.upstream && <p className="text-xs text-muted-foreground">{t('git.noUpstreamHint')}</p>}
            {behindCommits.length > 0 && (
              <CommitSection
                title={t('git.behindSection', { upstream: repo.upstream ?? '' })}
                tone="text-sky-600 dark:text-sky-400"
                commits={behindCommits}
              />
            )}
            {aheadCommits.length > 0 && (
              <CommitSection
                title={t('git.aheadSection')}
                tone="text-emerald-600 dark:text-emerald-400"
                commits={aheadCommits}
              />
            )}
            {repo.upstream && behindCommits.length === 0 && aheadCommits.length === 0 && (
              <p className="text-xs text-muted-foreground">{t('git.upToDate', { upstream: repo.upstream })}</p>
            )}
            <CommitSection
              title={repo.upstream ? t('git.syncedSection') : t('git.recentCommits')}
              tone="text-muted-foreground"
              commits={detail?.synced_commits ?? []}
            />
          </section>

          {/* 5. 仓库信息：低频，放最下并弱化 */}
          <section className="space-y-1 text-xs text-muted-foreground">
            <p className="truncate" title={repo.root}>
              <span className="mr-2">{t('git.path')}</span>
              <span className="font-mono">{repo.root}</span>
            </p>
            {remotes.length === 0 ? (
              <p>
                <span className="mr-2">{t('git.remotes')}</span>
                {t('git.noRemote')}
              </p>
            ) : (
              remotes.map((remote, index) => (
                <p key={remote.name} className="flex min-w-0 items-baseline gap-2">
                  <span className="shrink-0">{index === 0 ? t('git.remotes') : ''}</span>
                  <span className="shrink-0 font-medium text-foreground">{remote.name}</span>
                  <span className="min-w-0 truncate font-mono" title={remote.url}>{remote.url}</span>
                </p>
              ))
            )}
            {repo.associators.length > 0 && (
              <p>
                {t('git.associators', { count: repo.associators.length })}
                <span className="ml-2">{repo.associators.map((a) => a.name).join('、')}</span>
              </p>
            )}
          </section>
        </>
      )}
    </Dialog>
  )
}
