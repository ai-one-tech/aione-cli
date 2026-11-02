import { useEffect, useMemo, useRef, useState } from 'react'
import ChevronDown from 'lucide-react/dist/esm/icons/chevron-down'
import Check from 'lucide-react/dist/esm/icons/check'
import { useI18n } from '../../i18n'
import { cn } from '../../lib/utils'
import type { GitBranch } from './types'

/** 可搜索的分支选择器：按名称模糊过滤，本地 / 远程分支分组展示。 */
export function GitBranchSelect({
  branches,
  currentLabel,
  disabled,
  onSelect,
}: {
  branches: GitBranch[]
  /** 无当前分支（detached 等）时按钮上显示的文案。 */
  currentLabel: string
  disabled?: boolean
  onSelect: (branch: GitBranch) => void
}) {
  const { t } = useI18n()
  const [open, setOpen] = useState(false)
  const [query, setQuery] = useState('')
  const rootRef = useRef<HTMLDivElement>(null)
  const current = branches.find((b) => b.current)

  useEffect(() => {
    if (!open) return undefined
    const onDocClick = (event: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) setOpen(false)
    }
    document.addEventListener('mousedown', onDocClick)
    return () => document.removeEventListener('mousedown', onDocClick)
  }, [open])

  const groups = useMemo(() => {
    const q = query.trim().toLowerCase()
    const match = (b: GitBranch) => !q || b.name.toLowerCase().includes(q)
    return (['local', 'remote'] as const)
      .map((kind) => ({
        kind,
        items: branches.filter((b) => b.kind === kind && match(b)),
      }))
      .filter((g) => g.items.length > 0)
  }, [branches, query])

  return (
    <div ref={rootRef} className="relative min-w-0 max-w-xs flex-1">
      <button
        type="button"
        disabled={disabled}
        className="flex h-8 w-full items-center rounded-md border border-input bg-background pl-2 pr-8 text-left text-xs disabled:cursor-not-allowed disabled:opacity-50"
        onClick={() => {
          setQuery('')
          setOpen((v) => !v)
        }}
        aria-haspopup="listbox"
        aria-expanded={open}
      >
        <span className="truncate">{current?.name ?? currentLabel}</span>
        <ChevronDown className="pointer-events-none absolute right-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
      </button>
      {open && (
        <div className="absolute left-0 z-40 mt-1 w-full min-w-[16rem] rounded-md border bg-popover p-1 text-popover-foreground shadow-md">
          <input
            autoFocus
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder={t('git.searchBranch')}
            className="mb-1 h-8 w-full rounded-sm border border-input bg-background px-2 text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring"
          />
          <div role="listbox" className="max-h-64 overflow-auto">
            {groups.length === 0 && (
              <p className="px-2 py-1.5 text-xs text-muted-foreground">{t('git.noBranchMatch')}</p>
            )}
            {groups.map((group) => (
              <div key={group.kind}>
                <p className="px-2 py-1 text-[11px] font-semibold text-muted-foreground">
                  {group.kind === 'local' ? t('git.localBranches') : t('git.remoteBranches')}
                </p>
                {group.items.map((b) => (
                  <button
                    key={`${b.kind}:${b.name}`}
                    type="button"
                    role="option"
                    aria-selected={b.current}
                    className={cn(
                      'flex w-full items-center gap-2 rounded-sm px-2 py-1 text-left text-xs hover:bg-accent hover:text-accent-foreground',
                      b.current && 'font-medium',
                    )}
                    onClick={() => {
                      setOpen(false)
                      if (!b.current) onSelect(b)
                    }}
                  >
                    <span className="min-w-0 flex-1 truncate">{b.name}</span>
                    {b.current && <Check className="h-3.5 w-3.5 shrink-0" />}
                  </button>
                ))}
              </div>
            ))}
          </div>
        </div>
      )}
    </div>
  )
}
