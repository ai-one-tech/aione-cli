import { useMemo, useState, type ReactNode } from 'react'
import { useI18n } from '../../i18n'
import { pushToast } from '../../lib/toast'
import type { ActionDefinition, ActionRun, TermGridLink } from '../../types'
import { EmptyCellCard } from './EmptyCellCard'
import { CellFormDialog, type CellSubmit } from './CellFormDialog'
import { ConfirmDialog, CreateGroupDialog, RenameGroupDialog } from './GroupDialogs'
import { TermGridGroupsPanel } from './TermGridGroupsPanel'
import type { CellFormTarget, Group, GroupCell } from './types'
import { groupFilterName, useTermGridGroups } from './useTermGridGroups'

type ClearTarget = { group: Group; cell: GroupCell }

function isLive(run: ActionRun | undefined) {
  return run?.status === 'running' || run?.status === 'stopping'
}

/**
 * TermGrid 编辑能力的状态中枢：分组数据、各对话框的开关，以及接给
 * ActionCard / ActionListRow 的 编辑 / 清空 回调。页面只负责摆放返回的节点。
 */
export function useTermGridEditing(
  link: TermGridLink | null,
  latestRun: (actionId: string) => ActionRun | undefined,
  /** 空槽位的可见性条件：按分组名筛选；状态筛选 / 搜索生效时隐藏（空槽位没有状态与文本）。 */
  slotFilter: { selectedGroups: string[]; hasStatusFilter: boolean; hasSearch: boolean },
): {
  emptySlotCards: ReactNode
  accentColorOf: (action: ActionDefinition) => string | null
  groupsPanel: ReactNode
  dialogs: ReactNode
  onEditAction: (action: ActionDefinition) => void
  onClearAction: (action: ActionDefinition) => void
} {
  const { t } = useI18n()
  const api = useTermGridGroups(link?.id ?? null)

  const [creatingGroup, setCreatingGroup] = useState(false)
  const [renaming, setRenaming] = useState<Group | null>(null)
  const [deleting, setDeleting] = useState<Group | null>(null)
  const [cellTarget, setCellTarget] = useState<CellFormTarget | null>(null)
  const [clearing, setClearing] = useState<ClearTarget | null>(null)

  const errorOf = (mutation: { error: unknown; isError: boolean }) =>
    mutation.isError ? api.messageOf(mutation.error, t('termGrid.groups.saveFailed')) : null

  function locate(action: ActionDefinition): ClearTarget | null {
    for (const group of api.groups) {
      const cell = group.cells.find((c) => c.action_id === action.id)
      if (cell) return { group, cell }
    }
    return null
  }

  function onEditAction(action: ActionDefinition) {
    const hit = locate(action)
    if (!hit) return void pushToast('error', t('termGrid.cell.notFound'))
    api.updateCell.reset()
    setCellTarget({ mode: 'edit', group: hit.group, cell: hit.cell })
  }

  function onClearAction(action: ActionDefinition) {
    const hit = locate(action)
    if (!hit) return void pushToast('error', t('termGrid.cell.notFound'))
    api.clearCell.reset()
    setClearing(hit)
  }

  function submitCell(payload: CellSubmit) {
    if (!cellTarget) return
    const close = () => setCellTarget(null)
    if (payload.mode === 'create' && cellTarget.mode === 'create') {
      api.createCell.mutate({ file: cellTarget.group.file, input: payload.input }, { onSuccess: close })
    } else if (payload.mode === 'edit' && cellTarget.mode === 'edit') {
      api.updateCell.mutate(
        { file: cellTarget.group.file, cellId: cellTarget.cell.id, patch: payload.patch },
        { onSuccess: close },
      )
    }
  }

  const clearingRunning = clearing?.cell.action_id ? isLive(latestRun(clearing.cell.action_id)) : false
  const clearLines = clearing
    ? [
        t('termGrid.cell.clearConfirm', { name: clearing.cell.title, group: clearing.group.name }),
        t('termGrid.cell.clearHint'),
        ...(clearingRunning ? [t('termGrid.cell.runningNotice')] : []),
      ]
    : []

  const { selectedGroups, hasStatusFilter, hasSearch } = slotFilter
  const emptySlotCards = useMemo(() => {
    if (hasStatusFilter || hasSearch) return null
    const cards = api.groups
      .filter((g) => g.error === null)
      .filter((g) => selectedGroups.length === 0 || selectedGroups.includes(groupFilterName(g)))
      .flatMap((g) =>
        g.cells
          .filter((c) => c.empty)
          .map((c) => (
            <EmptyCellCard
              key={`${g.file}:${c.id}`}
              index={c.index}
              groupLabel={groupFilterName(g)}
              onAdd={() => {
                api.createCell.reset()
                setCellTarget({ mode: 'create', group: g })
              }}
            />
          )),
      )
    return cards.length ? cards : null
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api.groups, selectedGroups, hasStatusFilter, hasSearch])

  const groupsPanel = link ? (
    <TermGridGroupsPanel
      groups={api.groups}
      isLoading={api.isLoading}
      loadError={api.loadError}
      onCreateGroup={() => {
        api.createGroup.reset()
        setCreatingGroup(true)
      }}
      onAddCell={(group) => {
        api.createCell.reset()
        setCellTarget({ mode: 'create', group })
      }}
      onRenameGroup={(group) => {
        api.renameGroup.reset()
        setRenaming(group)
      }}
      onDeleteGroup={(group) => {
        api.deleteGroup.reset()
        setDeleting(group)
      }}
    />
  ) : null

  const dialogs = (
    <>
      <CreateGroupDialog
        open={creatingGroup}
        error={errorOf(api.createGroup)}
        isSaving={api.createGroup.isPending}
        onClose={() => setCreatingGroup(false)}
        onSubmit={(body) => api.createGroup.mutate(body, { onSuccess: () => setCreatingGroup(false) })}
      />
      <RenameGroupDialog
        group={renaming}
        error={errorOf(api.renameGroup)}
        isSaving={api.renameGroup.isPending}
        onClose={() => setRenaming(null)}
        onSubmit={(file, name) => api.renameGroup.mutate({ file, name }, { onSuccess: () => setRenaming(null) })}
      />
      <ConfirmDialog
        open={deleting !== null}
        title={t('termGrid.groups.deleteTitle')}
        lines={
          deleting
            ? [
                t('termGrid.groups.deleteConfirm', { name: deleting.name, file: deleting.file }),
                t('termGrid.groups.deleteHint'),
              ]
            : []
        }
        confirmLabel={t('common.delete')}
        error={errorOf(api.deleteGroup)}
        isPending={api.deleteGroup.isPending}
        onClose={() => setDeleting(null)}
        onConfirm={() => deleting && api.deleteGroup.mutate(deleting.file, { onSuccess: () => setDeleting(null) })}
      />
      <CellFormDialog
        target={cellTarget}
        projectPath={link?.path ?? ''}
        isSaving={api.createCell.isPending || api.updateCell.isPending}
        error={errorOf(cellTarget?.mode === 'edit' ? api.updateCell : api.createCell)}
        onClose={() => setCellTarget(null)}
        onSubmit={submitCell}
      />
      <ConfirmDialog
        open={clearing !== null}
        title={t('termGrid.cell.clearTitle')}
        lines={clearLines}
        confirmLabel={t('termGrid.cell.clear')}
        error={errorOf(api.clearCell)}
        isPending={api.clearCell.isPending}
        onClose={() => setClearing(null)}
        onConfirm={() =>
          clearing &&
          api.clearCell.mutate({ file: clearing.group.file, cellId: clearing.cell.id }, { onSuccess: () => setClearing(null) })
        }
      />
    </>
  )

  const colorByActionId = useMemo(() => {
    const map = new Map<string, string>()
    for (const g of api.groups) for (const c of g.cells) if (c.action_id && c.border_color) map.set(c.action_id, c.border_color)
    return map
  }, [api.groups])
  const accentColorOf = (action: ActionDefinition) => colorByActionId.get(action.id) ?? null

  return { accentColorOf, emptySlotCards, groupsPanel, dialogs, onEditAction, onClearAction }
}
