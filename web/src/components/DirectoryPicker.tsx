import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import ArrowUp from 'lucide-react/dist/esm/icons/arrow-up'
import ChevronRight from 'lucide-react/dist/esm/icons/chevron-right'
import File from 'lucide-react/dist/esm/icons/file'
import Folder from 'lucide-react/dist/esm/icons/folder'
import Home from 'lucide-react/dist/esm/icons/home'
import { Button } from './ui/button'
import { Checkbox } from './ui/checkbox'
import { useI18n } from '../i18n'
import { api } from '../lib/api'
import { cn } from '../lib/utils'

export type DirEntry = { name: string; path: string; is_dir: boolean; has_term_grid: boolean }
export type DirListing = { path: string; parent: string | null; entries: DirEntry[]; truncated: boolean }

function listDirs(path: string, showHidden: boolean, includeFiles: boolean, signal?: AbortSignal) {
  const query = new URLSearchParams({ path, show_hidden: String(showHidden), include_files: String(includeFiles) })
  return api<DirListing>(`/api/fs/dirs?${query.toString()}`, { signal })
}

/** 把绝对路径拆成可点击的面包屑（兼容 POSIX 与 Windows 盘符）。 */
function breadcrumbs(path: string): { label: string; path: string }[] {
  const parts = path.replace(/\\/g, '/').split('/').filter(Boolean)
  const isWindowsDrive = /^[A-Za-z]:$/.test(parts[0] ?? '')
  const result: { label: string; path: string }[] = isWindowsDrive ? [] : [{ label: '/', path: '/' }]
  let acc = ''
  parts.forEach((part, index) => {
    acc = index === 0 && isWindowsDrive ? `${part}/` : `${acc.replace(/\/$/, '')}/${part}`
    result.push({ label: part, path: acc })
  })
  return result
}

/**
 * 服务器目录浏览器。点击进入子目录；“选择当前目录”回调 onSelect(path)。
 * 路径以服务端返回的规范化绝对路径为准。
 * mode='file'：同时列出文件，点击文件即 onSelect(文件路径)，不再提供“选择当前目录”。
 */
export function DirectoryPicker({
  initialPath = '~',
  mode = 'dir',
  onSelect,
  onCancel,
  className,
}: {
  initialPath?: string
  mode?: 'dir' | 'file'
  onSelect: (path: string) => void
  onCancel?: () => void
  className?: string
}) {
  const { t } = useI18n()
  const [current, setCurrent] = useState(initialPath.trim() || '~')
  const [showHidden, setShowHidden] = useState(false)
  const fileMode = mode === 'file'
  const query = useQuery({
    queryKey: ['fs-dirs', current, showHidden, fileMode],
    queryFn: ({ signal }) => listDirs(current, showHidden, fileMode, signal),
    retry: false,
    staleTime: 0,
    gcTime: 0,
  })
  const listing = query.data
  const crumbs = listing ? breadcrumbs(listing.path) : []

  return (
    <div className={cn('space-y-2 rounded-md border bg-background p-2', className)}>
      <div className="flex flex-wrap items-center gap-1">
        <Button
          type="button"
          variant="outline"
          className="h-7 px-2 text-xs"
          disabled={!listing?.parent}
          onClick={() => listing?.parent && setCurrent(listing.parent)}
        >
          <ArrowUp className="h-3.5 w-3.5" />
          {t('termGrid.dirPicker.up')}
        </Button>
        <Button type="button" variant="outline" className="h-7 px-2 text-xs" onClick={() => setCurrent('~')}>
          <Home className="h-3.5 w-3.5" />
          {t('termGrid.dirPicker.home')}
        </Button>
        <label className="ml-auto flex items-center gap-1.5 text-xs text-muted-foreground">
          <Checkbox checked={showHidden} onChange={() => setShowHidden((value) => !value)} />
          {t('termGrid.dirPicker.showHidden')}
        </label>
      </div>

      <div className="flex flex-wrap items-center gap-0.5 text-xs" aria-label={t('termGrid.dirPicker.breadcrumb')}>
        {crumbs.map((crumb, index) => (
          <span key={crumb.path} className="flex items-center gap-0.5">
            {index > 0 && <ChevronRight className="h-3 w-3 text-muted-foreground" />}
            <button
              type="button"
              className="rounded px-1 py-0.5 hover:bg-accent hover:text-accent-foreground"
              onClick={() => setCurrent(crumb.path)}
            >
              {crumb.label}
            </button>
          </span>
        ))}
      </div>

      <div className="h-56 overflow-auto rounded-md border">
        {query.isLoading ? (
          <p className="p-3 text-xs text-muted-foreground">{t('common.loading')}</p>
        ) : query.isError ? (
          <p className="p-3 text-xs text-destructive">
            {query.error instanceof Error ? query.error.message : t('termGrid.dirPicker.loadFailed')}
          </p>
        ) : listing && listing.entries.length === 0 ? (
          <p className="p-3 text-xs text-muted-foreground">{t('termGrid.dirPicker.empty')}</p>
        ) : (
          <ul>
            {listing?.entries.map((entry) => (
              <li key={entry.path}>
                <button
                  type="button"
                  className="flex w-full items-center gap-2 px-2 py-1.5 text-left text-sm hover:bg-accent hover:text-accent-foreground"
                  onClick={() => (entry.is_dir ? setCurrent(entry.path) : onSelect(entry.path))}
                  title={entry.path}
                >
                  {entry.is_dir ? (
                    <Folder className="h-4 w-4 shrink-0 text-muted-foreground" />
                  ) : (
                    <File className="h-4 w-4 shrink-0 text-muted-foreground" />
                  )}
                  <span className="min-w-0 flex-1 truncate">{entry.name}</span>
                  {entry.has_term_grid && (
                    <span className="shrink-0 rounded border border-primary/40 bg-primary/10 px-1.5 text-[10px] text-primary">
                      {t('termGrid.dirPicker.hasTermGrid')}
                    </span>
                  )}
                </button>
              </li>
            ))}
          </ul>
        )}
      </div>
      {listing?.truncated && <p className="text-xs text-amber-600 dark:text-amber-400">{t('termGrid.dirPicker.truncated')}</p>}

      <div className="flex items-center justify-between gap-2">
        <p className="min-w-0 flex-1 truncate text-xs text-muted-foreground" title={listing?.path}>
          {listing?.path ?? ''}
        </p>
        <div className="flex shrink-0 gap-2">
          {onCancel && (
            <Button type="button" variant="ghost" className="h-7 px-2 text-xs" onClick={onCancel}>
              {t('common.cancel')}
            </Button>
          )}
          {!fileMode && (
            <Button
              type="button"
              className="h-7 px-2 text-xs"
              disabled={!listing}
              onClick={() => listing && onSelect(listing.path)}
            >
              {t('termGrid.dirPicker.selectCurrent')}
            </Button>
          )}
        </div>
      </div>
    </div>
  )
}
