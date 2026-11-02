import { useEffect, useState } from 'react'
import ChevronDown from 'lucide-react/dist/esm/icons/chevron-down'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'
import { useGitOps } from './useGitOps'
import type { GitRepo } from './types'

/** 待处理数量大于 0 时附加到标签后；null（不可用）与 0 都不显示。 */
function withCount(label: string, count: number | null) {
  return count ? `${label} (${count})` : label
}

/** Git 操作二级下拉。写操作进行中，同仓库所有 cell 的入口统一置灰。 */
export function GitActionsMenu({
  repo,
  onOpenDetail,
}: {
  repo: GitRepo
  onOpenDetail: () => void
}) {
  const { t } = useI18n()
  const [open, setOpen] = useState(false)
  const { run } = useGitOps(repo)
  const busy = repo.writing !== null
  const writeDisabled = busy || repo.read_only
  // 无 upstream 的分支 push 会走 --set-upstream；detached / 进行中只读。
  const readOnlyHint = repo.read_only ? t('git.readOnlyHint') : undefined

  useEffect(() => {
    if (!open) return undefined
    const onDocClick = (event: MouseEvent) => {
      const target = event.target
      if (target instanceof Element && target.closest('[data-git-actions-menu]')) return
      setOpen(false)
    }
    document.addEventListener('mousedown', onDocClick)
    return () => document.removeEventListener('mousedown', onDocClick)
  }, [open])

  const items: { key: string; label: string; disabled: boolean; title?: string; onSelect: () => void }[] = [
    { key: 'commit', label: t('git.op.commit'), disabled: writeDisabled, title: readOnlyHint, onSelect: onOpenDetail },
    { key: 'push', label: withCount(t('git.op.push'), repo.ahead), disabled: writeDisabled, title: readOnlyHint, onSelect: () => void run('push') },
    { key: 'pull', label: withCount(t('git.op.pull'), repo.behind), disabled: writeDisabled, title: readOnlyHint, onSelect: () => void run('pull') },
    { key: 'fetch', label: t('git.op.fetch'), disabled: busy, onSelect: () => void run('fetch') },
  ]

  return (
    <div className="relative" data-git-actions-menu>
      <Button
        variant="outline"
        className="h-6 min-w-[5.5rem] shrink-0 whitespace-nowrap px-2 text-xs"
        onClick={() => setOpen((value) => !value)}
        aria-haspopup="menu"
        aria-expanded={open}
        data-git-actions-menu
      >
        {busy ? t('git.running', { op: t(`git.op.${repo.writing}`) }) : t('git.actions')}
        <ChevronDown className="h-3 w-3" />
      </Button>
      {open && (
        <div
          role="menu"
          data-git-actions-menu
          className="absolute right-0 z-30 mt-1 w-40 rounded-md border bg-popover p-1 text-popover-foreground shadow-md"
        >
          {items.map((item) => (
            <button
              key={item.key}
              type="button"
              role="menuitem"
              disabled={item.disabled}
              title={item.title}
              className="flex w-full items-center rounded-sm px-2 py-1.5 text-left text-sm hover:bg-accent hover:text-accent-foreground disabled:pointer-events-none disabled:opacity-50"
              onClick={() => {
                setOpen(false)
                item.onSelect()
              }}
            >
              {item.label}
            </button>
          ))}
        </div>
      )}
    </div>
  )
}
