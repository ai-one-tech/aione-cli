import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useCallback } from 'react'
import { useI18n } from '../../i18n'
import { pushToast } from '../../lib/toast'
import { clearCell, createCell, createGroup, deleteGroup, listGroups, renameGroup, updateCell } from './api'
import type { CellInput, CellPatch, Group } from './types'

export const termGridGroupsKey = (linkId: string | null) => ['term-grid-groups', linkId] as const

/** 筛选 chip / action.group 的分组名；必须与后端 actions_from_file 的命名一致。 */
export function groupFilterName(group: Pick<Group, 'file' | 'name'>) {
  const stem = group.file.replace(/\.tg$/i, '')
  const cfg = group.name.trim()
  return !cfg || cfg === stem ? stem : `${stem} / ${cfg}`
}

function messageOf(err: unknown, fallback: string) {
  return err instanceof Error && err.message ? err.message : fallback
}

/**
 * 当前 link 的分组数据 + 所有写操作。
 * 每个写操作成功后：刷新分组缓存，并让 link 列表（action_count）与 action 列表失效。
 */
export function useTermGridGroups(linkId: string | null) {
  const { t } = useI18n()
  const queryClient = useQueryClient()

  const query = useQuery({
    queryKey: termGridGroupsKey(linkId),
    queryFn: ({ signal }) => listGroups(linkId as string, signal),
    enabled: linkId !== null,
  })

  const afterWrite = useCallback(
    (group?: Group) => {
      if (group && linkId) {
        queryClient.setQueryData<Group[]>(termGridGroupsKey(linkId), (prev) => {
          if (!prev) return prev
          return prev.some((g) => g.file === group.file)
            ? prev.map((g) => (g.file === group.file ? group : g))
            : [...prev, group]
        })
      }
      void queryClient.invalidateQueries({ queryKey: termGridGroupsKey(linkId) })
      void queryClient.invalidateQueries({ queryKey: ['term-grid-links'] })
      void queryClient.invalidateQueries({ queryKey: ['term-grid-actions'] })
    },
    [queryClient, linkId],
  )

  const need = () => {
    if (!linkId) throw new Error('no active link')
    return linkId
  }

  const createGroupMutation = useMutation({
    mutationFn: (body: { file: string; name?: string }) => createGroup(need(), body),
    onSuccess: (group) => {
      afterWrite(group)
      pushToast('success', t('termGrid.groups.created'))
    },
  })
  const renameGroupMutation = useMutation({
    mutationFn: (vars: { file: string; name: string }) => renameGroup(need(), vars.file, vars.name),
    onSuccess: (group) => {
      afterWrite(group)
      pushToast('success', t('termGrid.groups.renamed'))
    },
  })
  const deleteGroupMutation = useMutation({
    mutationFn: (file: string) => deleteGroup(need(), file),
    onSuccess: (_data, file) => {
      if (linkId) {
        queryClient.setQueryData<Group[]>(termGridGroupsKey(linkId), (prev) => prev?.filter((g) => g.file !== file))
      }
      afterWrite()
      pushToast('success', t('termGrid.groups.deleted'))
    },
  })
  const createCellMutation = useMutation({
    mutationFn: (vars: { file: string; input: CellInput }) => createCell(need(), vars.file, vars.input),
    onSuccess: (group) => {
      afterWrite(group)
      pushToast('success', t('termGrid.cell.created'))
    },
  })
  const updateCellMutation = useMutation({
    mutationFn: (vars: { file: string; cellId: string; patch: CellPatch }) =>
      updateCell(need(), vars.file, vars.cellId, vars.patch),
    onSuccess: (group) => {
      afterWrite(group)
      pushToast('success', t('termGrid.cell.updated'))
    },
  })
  const clearCellMutation = useMutation({
    mutationFn: (vars: { file: string; cellId: string }) => clearCell(need(), vars.file, vars.cellId),
    onSuccess: (group) => {
      afterWrite(group)
      pushToast('success', t('termGrid.cell.cleared'))
    },
  })

  return {
    groups: query.data ?? [],
    isLoading: query.isLoading,
    loadError: query.isError ? messageOf(query.error, t('termGrid.groups.loadFailed')) : null,
    createGroup: createGroupMutation,
    renameGroup: renameGroupMutation,
    deleteGroup: deleteGroupMutation,
    createCell: createCellMutation,
    updateCell: updateCellMutation,
    clearCell: clearCellMutation,
    messageOf,
  }
}

export type TermGridGroupsApi = ReturnType<typeof useTermGridGroups>
