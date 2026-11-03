import { useState } from 'react'
import ArrowDown from 'lucide-react/dist/esm/icons/arrow-down'
import ArrowUp from 'lucide-react/dist/esm/icons/arrow-up'
import GitBranch from 'lucide-react/dist/esm/icons/git-branch'
import Loader2 from 'lucide-react/dist/esm/icons/loader-2'
import Eye from 'lucide-react/dist/esm/icons/eye'
import RefreshCw from 'lucide-react/dist/esm/icons/refresh-cw'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'
import { cn } from '../../lib/utils'
import { refreshGitRepo } from './api'
import { GitActionsMenu } from './GitActionsMenu'
import { GitDetailDialog } from './GitDetailDialog'
import { useGitRepoForCell } from './gitStore'
import type { GitRepo } from './types'

function Metric({
  icon,
  value,
  title,
  active,
  activeClass = 'text-foreground',
}: {
  icon: React.ReactNode
  value: string
  title: string
  active?: boolean
  /** active 时使用的颜色 class；未激活时统一弱化。 */
  activeClass?: string
}) {
  return (
    <span
      className={cn('inline-flex items-center gap-0.5 tabular-nums', active ? `font-medium ${activeClass}` : 'text-muted-foreground')}
      title={title}
    >
      {icon}
      {value}
    </span>
  )
}

export function GitSummary({ repo, hideBranch = false }: { repo: GitRepo; hideBranch?: boolean }) {
  const { t } = useI18n()
  const branchLabel = repo.detached ? t('git.detached') : (repo.branch ?? t('git.unknownBranch'))
  const unavailable = t('git.unavailable')
  return (
    <div className="flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1 text-xs">
      {!hideBranch && (
        <span className="inline-flex min-w-0 items-center gap-1 font-medium" title={repo.upstream ?? t('git.noUpstream')}>
          <GitBranch className="h-3.5 w-3.5 shrink-0" />
          <span className="truncate">{branchLabel}</span>
        </span>
      )}
      {!repo.loaded ? (
        <span className="inline-flex items-center gap-1 text-muted-foreground">
          <Loader2 className="h-3 w-3 animate-spin" />
          {t('git.loading')}
        </span>
      ) : (
        <>
          <Metric
            icon={<ArrowUp className="h-3 w-3" />}
            value={repo.ahead === null ? '-' : String(repo.ahead)}
            title={repo.ahead === null ? t('git.noUpstream') : t('git.aheadTitle', { count: repo.ahead })}
            active={!!repo.ahead}
            activeClass="text-emerald-600 dark:text-emerald-400"
          />
          <Metric
            icon={<ArrowDown className="h-3 w-3" />}
            value={repo.behind === null ? '-' : String(repo.behind)}
            title={repo.behind === null ? (repo.last_error ?? unavailable) : t('git.behindTitle', { count: repo.behind })}
            active={!!repo.behind}
            activeClass="text-sky-600 dark:text-sky-400"
          />
          {repo.dirty_count > 0 ? (
            <span
              className="inline-flex items-center gap-1 rounded-full border border-[#c9a27a]/40 bg-[#c9a27a]/10 px-2 py-0.5 text-[#8f6a45] dark:text-[#d4b48f]"
              title={t('git.dirtyTitle', { count: repo.dirty_count })}
            >
              <span aria-hidden>●</span>
              {t('git.dirtyBadge', { count: repo.dirty_count })}
            </span>
          ) : (
            <span className="inline-flex items-center gap-0.5 text-muted-foreground" title={t('git.cleanTree')}>
              <span aria-hidden>●</span>0
            </span>
          )}
          {repo.operation && (
            <span className="text-amber-600 dark:text-amber-400">{t('git.operationInProgress', { op: repo.operation })}</span>
          )}
          {repo.writing ? (
            <span className="inline-flex items-center gap-1 text-primary">
              <Loader2 className="h-3 w-3 animate-spin" />
              {t('git.running', { op: t(`git.op.${repo.writing}`) })}
            </span>
          ) : (
            repo.refreshing && (
              <span className="inline-flex items-center gap-1 text-muted-foreground">
                <Loader2 className="h-3 w-3 animate-spin" />
                {t('git.refreshing')}
              </span>
            )
          )}
        </>
      )}
    </div>
  )
}

/**
 * cell 内的 git 行。cell 不属于任何 git 仓库时不渲染。
 * 同仓库的多个 cell 读取同一个仓库对象，所以展示与 busy 状态天然一致。
 */
export function GitStatusLine({ cellId, className }: { cellId: string; className?: string }) {
  const { t } = useI18n()
  const repo = useGitRepoForCell(cellId)
  const [detailOpen, setDetailOpen] = useState(false)
  if (!repo) return null

  return (
    <div
      className={cn('flex min-w-0 items-center justify-between gap-2', className)}
      onClick={(event) => event.stopPropagation()}
    >
      <div
        role="button"
        tabIndex={0}
        className="min-w-0 cursor-pointer rounded-sm hover:bg-accent/50"
        title={t('git.view')}
        onClick={() => setDetailOpen(true)}
        onKeyDown={(event) => {
          if (event.key === 'Enter' || event.key === ' ') {
            event.preventDefault()
            setDetailOpen(true)
          }
        }}
      >
        <GitSummary repo={repo} />
      </div>
      <div className="flex shrink-0 items-center gap-1">
        <Button
          variant="ghost"
          className="h-6 px-1.5 text-xs"
          disabled={repo.refreshing || !!repo.writing}
          onClick={() => void refreshGitRepo(repo.id, true).catch(() => undefined)}
          title={t('git.refresh')}
        >
          <RefreshCw className={cn('h-3.5 w-3.5', repo.refreshing && 'animate-spin')} />
        </Button>
        <Button
          variant="ghost"
          className="h-6 px-1.5 text-xs"
          onClick={() => setDetailOpen(true)}
          title={t('git.view')}
        >
          <Eye className="h-3.5 w-3.5" />
          {t('git.view')}
        </Button>
        <GitActionsMenu repo={repo} onOpenDetail={() => setDetailOpen(true)} />
      </div>
      {detailOpen && <GitDetailDialog repoId={repo.id} onClose={() => setDetailOpen(false)} />}
    </div>
  )
}
