import { useEffect, useMemo, useState } from 'react'
import type { ActionDefinition, ActionRun, TermGridLink } from '../../types'
import { Button } from '../../components/ui/button'
import { Checkbox } from '../../components/ui/checkbox'
import { Dialog } from '../../components/ui/dialog'
import { useI18n } from '../../i18n'
import {
  fetchAutoStartEntries,
  runActionNow,
  runTermGridCellNow,
  setAutoStart,
  type AutoStartScope,
} from './api'

type EnabledMap = Record<string, boolean>

function buildScopeItems(
  scope: AutoStartScope,
  actions: ActionDefinition[],
  termGridActions: ActionDefinition[],
  activeLink: TermGridLink | null,
  termGridLinks: TermGridLink[],
  runs: ActionRun[],
): { id: string; name: string; running: boolean }[] {
  const runningIds = new Set(runs.filter((r) => r.status === 'running').map((r) => r.action_id))
  if (scope.kind === 'actions') {
    return actions.map((a) => ({
      id: a.id,
      name: a.name,
      running: runningIds.has(a.id),
    }))
  }
  // term-grid: 仅列当前 link 的 cell
  const link = activeLink ?? termGridLinks.find((l) => l.id === scope.linkId) ?? null
  const prefix = `term-grid:${scope.linkId}:`
  return termGridActions
    .filter((a) => a.id.startsWith(prefix))
    .map((a) => {
      const cellId = a.id.slice(prefix.length)
      return {
        id: a.id,
        cellId:cellId,
        name: a.name,
        running: runningIds.has(a.id),
      }
    })
}

export function AutoStartDialog({
  open,
  scope,
  actions,
  termGridActions,
  activeLink,
  termGridLinks,
  runs,
  onClose,
  onSaved,
}: {
  open: boolean
  scope: AutoStartScope
  actions: ActionDefinition[]
  termGridActions: ActionDefinition[]
  activeLink: TermGridLink | null
  termGridLinks: TermGridLink[]
  runs: ActionRun[]
  onClose: () => void
  onSaved: (next: { entries: { target_kind: 'action' | 'term_grid'; target_id: string; enabled: boolean }[]; runNowIds: string[] }) => void
}) {
  const { t } = useI18n()
  const targetKind: 'action' | 'term_grid' = scope.kind === 'actions' ? 'action' : 'term_grid'

  const items = useMemo(
    () => buildScopeItems(scope, actions, termGridActions, activeLink, termGridLinks, runs),
    [scope, actions, termGridActions, activeLink, termGridLinks, runs],
  )

  const [serverEnabled, setServerEnabled] = useState<EnabledMap>({})
  const [draft, setDraft] = useState<EnabledMap>({})
  const [runNow, setRunNow] = useState(false)
  const [isSaving, setIsSaving] = useState(false)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    if (!open) return
    setError(null)
    setRunNow(false)
    fetchAutoStartEntries()
      .then((entries) => {
        const map: EnabledMap = {}
        for (const entry of entries) {
          if (entry.target_kind === targetKind) {
            map[entry.target_id] = entry.enabled
          }
        }
        setServerEnabled(map)
        setDraft({ ...map })
      })
      .catch((err) => {
        setError(err instanceof Error ? err.message : String(err))
      })
  }, [open, targetKind])

  const toggle = (id: string) => {
    setDraft((prev) => ({ ...prev, [id]: !prev[id] }))
  }

  const selectAllState = useMemo(() => {
    if (items.length === 0) return 'none' as const
    const checkedCount = items.reduce((acc, item) => acc + (draft[item.id] ? 1 : 0), 0)
    if (checkedCount === 0) return 'none' as const
    if (checkedCount === items.length) return 'all' as const
    return 'some' as const
  }, [items, draft])

  const toggleAll = () => {
    const enable = selectAllState !== 'all'
    setDraft((prev) => {
      const next = { ...prev }
      for (const item of items) next[item.id] = enable
      return next
    })
  }

  const dirtyIds = useMemo(() => {
    const out: string[] = []
    for (const item of items) {
      const cur = !!draft[item.id]
      const orig = !!serverEnabled[item.id]
      if (cur !== orig) out.push(item.id)
    }
    return out
  }, [items, draft, serverEnabled])

  const handleClose = () => {
    if (isSaving) return
    onClose()
  }

  const handleSave = async () => {
    if (isSaving) return
    setError(null)
    setIsSaving(true)
    try {
      // 仅提交改动过的项；逐条 PUT 便于单条失败回滚
      const saved = []
      for (const id of dirtyIds) {
        const enabled = !!draft[id]
        const result = await setAutoStart(targetKind, id, enabled)
        saved.push(result)
      }
      const nextEnabled = { ...serverEnabled }
      for (const r of saved) nextEnabled[r.target_id] = r.enabled
      setServerEnabled(nextEnabled)
      setDraft({ ...nextEnabled })

      // 立刻启动：只针对 draft=true 且 server=false 且当前未运行的项
      const runNowIds: string[] = []
      if (runNow) {
        const runningIds = new Set(
          runs.filter((r) => r.status === 'running').map((r) => r.action_id),
        )
        for (const id of dirtyIds) {
          const enabled = !!draft[id]
          if (enabled && !runningIds.has(id)) runNowIds.push(id)
        }
        const results = await Promise.allSettled(
          runNowIds.map((id) =>
            targetKind === 'action'
              ? runActionNow(id)
              : runTermGridCellNow(id),
          ),
        )
        const failed = results.filter((r) => r.status === 'rejected').length
        if (failed > 0) {
          setError(t('autoStart.runNowFailed'))
        }
      }

      onSaved({
        entries: Object.entries(nextEnabled).map(([target_id, enabled]) => ({
          target_kind: targetKind,
          target_id,
          enabled,
        })),
        runNowIds,
      })
      onClose()
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setIsSaving(false)
    }
  }

  const title =
    scope.kind === 'actions'
      ? t('autoStart.titleActions')
      : t('autoStart.titleTermGrid')

  return (
    <Dialog
      open={open}
      title={title}
      onClose={handleClose}
      footer={
        <div className="flex w-full items-center justify-between gap-3">
          <label className="flex items-center gap-2 text-sm text-muted-foreground">
            <Checkbox
              checked={runNow}
              onChange={(event) => setRunNow(event.currentTarget.checked)}
              disabled={isSaving}
            />
            {t('autoStart.runNow')}
          </label>
          <div className="flex items-center gap-2">
            <Button type="button" variant="outline" onClick={handleClose} disabled={isSaving}>
              {t('common.cancel')}
            </Button>
            <Button type="button" onClick={handleSave} disabled={isSaving || dirtyIds.length === 0}>
              {isSaving ? t('common.saving') : t('common.save')}
            </Button>
          </div>
        </div>
      }
    >
      <div className="space-y-3">
        <p className="text-sm text-muted-foreground">{t('autoStart.subtitle')}</p>
        {error && (
          <p className="text-sm text-destructive">{error}</p>
        )}
        {items.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t('autoStart.empty')}</p>
        ) : (
          <div className="rounded-md border">
            <table className="w-full text-sm">
              <thead className="bg-muted/50 text-xs uppercase text-muted-foreground">
                <tr>
                  <th className="w-12 px-3 py-2 text-left">{t('autoStart.colIndex')}</th>
                  <th className="px-3 py-2 text-left">{t('autoStart.colName')}</th>
                  <th className="px-3 py-2 text-left">{t('autoStart.colStatus')}</th>
                  <th className="w-30 px-3 py-2 text-center">
                    <label
                      className="inline-flex cursor-pointer items-center gap-1 select-none"
                      onClick={(e) => e.stopPropagation()}
                    >
                      <input
                        type="checkbox"
                        aria-label={t('autoStart.selectAll')}
                        className="h-4 w-4 cursor-pointer accent-primary"
                        ref={(el) => {
                          if (el) el.indeterminate = selectAllState === 'some'
                        }}
                        checked={selectAllState === 'all'}
                        onChange={toggleAll}
                        disabled={isSaving || items.length === 0}
                      />
                      <span>{t('autoStart.colEnabled')}</span>
                    </label>
                  </th>
                </tr>
              </thead>
              <tbody>
                {items.map((item, idx) => (
                  <tr
                    key={item.id}
                    className={
                      'cursor-pointer border-t transition-colors hover:bg-muted/40 ' +
                      (draft[item.id] ? 'bg-primary/5 ' : '')
                    }
                    onClick={() => {
                      if (isSaving) return
                      toggle(item.id)
                    }}
                  >
                    <td className="px-3 py-2 text-muted-foreground">{idx + 1}</td>
                    <td className="px-3 py-2 font-medium">{item.name}</td>
                    <td className="px-3 py-2">
                      <span
                        className={
                          item.running
                            ? 'inline-flex items-center rounded-full bg-emerald-500/10 px-2 py-0.5 text-xs font-medium text-emerald-600 dark:text-emerald-400'
                            : 'inline-flex items-center rounded-full bg-muted px-2 py-0.5 text-xs font-medium text-muted-foreground'
                        }
                      >
                        {item.running ? t('status.running') : t('status.not_run')}
                      </span>
                    </td>
                    <td className="px-3 py-2 text-center">
                      <span
                        onClick={(e) => e.stopPropagation()}
                        className="inline-flex"
                      >
                        <Checkbox
                          checked={!!draft[item.id]}
                          onChange={() => toggle(item.id)}
                          disabled={isSaving}
                        />
                      </span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </Dialog>
  )
}
