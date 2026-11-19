import { useState } from 'react'
import ChevronDown from 'lucide-react/dist/esm/icons/chevron-down'
import ChevronRight from 'lucide-react/dist/esm/icons/chevron-right'
import FolderPlus from 'lucide-react/dist/esm/icons/folder-plus'
import Layers from 'lucide-react/dist/esm/icons/layers'
import Pencil from 'lucide-react/dist/esm/icons/pencil'
import Plus from 'lucide-react/dist/esm/icons/plus'
import Trash2 from 'lucide-react/dist/esm/icons/trash-2'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'
import type { Group } from './types'

export function TermGridGroupsPanel({
  groups,
  isLoading,
  loadError,
  onCreateGroup,
  onAddCell,
  onRenameGroup,
  onDeleteGroup,
}: {
  groups: Group[]
  isLoading: boolean
  loadError: string | null
  onCreateGroup: () => void
  onAddCell: (group: Group) => void
  onRenameGroup: (group: Group) => void
  onDeleteGroup: (group: Group) => void
}) {
  const { t } = useI18n()
  // 空项目（零分组）默认展开，引导用户新建第一个分组。
  const [manualOpen, setManualOpen] = useState<boolean | null>(null)
  const open = manualOpen ?? (!isLoading && groups.length === 0)

  return (
    <div className="rounded-md border bg-card">
      <div className="flex flex-wrap items-center justify-between gap-2 px-3 py-2">
        <button
          type="button"
          className="flex items-center gap-1.5 text-xs font-semibold"
          aria-expanded={open}
          onClick={() => setManualOpen(!open)}
        >
          {open ? <ChevronDown className="h-3.5 w-3.5" /> : <ChevronRight className="h-3.5 w-3.5" />}
          <Layers className="h-3.5 w-3.5" />
          {t('termGrid.groups.title')}
          <span className="rounded-full bg-muted px-1.5 text-[10px] font-medium text-muted-foreground">{groups.length}</span>
        </button>
        <Button className="h-7 px-2 text-xs" variant="outline" onClick={onCreateGroup}>
          <FolderPlus className="h-3.5 w-3.5" />
          {t('termGrid.groups.create')}
        </Button>
      </div>
      {open && (
        <div className="space-y-2 border-t p-3">
          {loadError && <p className="text-xs text-destructive">{loadError}</p>}
          {isLoading && <p className="text-xs text-muted-foreground">{t('common.loading')}</p>}
          {!isLoading && !loadError && groups.length === 0 && (
            <div className="space-y-2 rounded-md border border-dashed p-4 text-center">
              <p className="text-sm text-muted-foreground">{t('termGrid.groups.empty')}</p>
              <Button className="h-8 px-3 text-xs" onClick={onCreateGroup}>
                <FolderPlus className="h-3.5 w-3.5" />
                {t('termGrid.groups.createFirst')}
              </Button>
            </div>
          )}
          {groups.map((group) => {
            const filled = group.cells.filter((cell) => !cell.empty).length
            const broken = group.error !== null
            return (
              <div key={group.file} className="rounded-md border px-3 py-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="min-w-0 flex-1">
                    <p className="truncate text-sm font-medium">{group.name}</p>
                    <p className="truncate text-xs text-muted-foreground">
                      <span className="font-mono">{group.file}.tg</span>
                      {' · '}
                      {t('termGrid.groups.size', { rows: group.rows, cols: group.cols })}
                      {' · '}
                      {t('termGrid.groups.cellCount', { count: filled })}
                    </p>
                  </div>
                  <div className="flex items-center gap-1.5">
                    <Button
                      variant="outline"
                      className="h-7 px-2 text-xs"
                      disabled={broken}
                      onClick={() => onAddCell(group)}
                    >
                      <Plus className="h-3.5 w-3.5" />
                      {t('termGrid.groups.addCell')}
                    </Button>
                    <Button
                      variant="outline"
                      className="h-7 px-2 text-xs"
                      disabled={broken}
                      onClick={() => onRenameGroup(group)}
                    >
                      <Pencil className="h-3.5 w-3.5" />
                      {t('termGrid.groups.rename')}
                    </Button>
                    <Button
                      variant="outline"
                      className="h-7 px-2 text-xs text-destructive hover:text-destructive"
                      onClick={() => onDeleteGroup(group)}
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                      {t('common.delete')}
                    </Button>
                  </div>
                </div>
                {broken && (
                  <p className="mt-1 break-all rounded bg-destructive/10 px-2 py-1 text-xs text-destructive">
                    {t('termGrid.groups.parseError', { error: group.error ?? '' })}
                  </p>
                )}
              </div>
            )
          })}
        </div>
      )}
    </div>
  )
}
