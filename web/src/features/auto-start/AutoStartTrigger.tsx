import { useState } from 'react'
import { Button } from '../../components/ui/button'
import type { ActionDefinition, ActionRun, TermGridLink } from '../../types'
import { useI18n } from '../../i18n'
import { AutoStartDialog } from './AutoStartDialog'
import type { AutoStartScope } from './api'

export function AutoStartTrigger({
  scope,
  actions,
  termGridActions,
  activeLink,
  termGridLinks,
  runs,
  onSaved,
}: {
  scope: AutoStartScope
  actions: ActionDefinition[]
  termGridActions: ActionDefinition[]
  activeLink: TermGridLink | null
  termGridLinks: TermGridLink[]
  runs: ActionRun[]
  onSaved?: (next: {
    entries: { target_kind: 'action' | 'term_grid'; target_id: string; enabled: boolean }[]
    runNowIds: string[]
  }) => void
}) {
  const { t } = useI18n()
  const [open, setOpen] = useState(false)
  const label = scope.kind === 'actions'
    ? t('autoStart.triggerActions')
    : t('autoStart.triggerTermGrid')
  return (
    <>
      <Button type="button" variant="outline" className="h-8 px-2.5 text-xs" onClick={() => setOpen(true)}>
        {label}
      </Button>
      <AutoStartDialog
        open={open}
        scope={scope}
        actions={actions}
        termGridActions={termGridActions}
        activeLink={activeLink}
        termGridLinks={termGridLinks}
        runs={runs}
        onClose={() => setOpen(false)}
        onSaved={(payload) => {
          onSaved?.(payload)
          setOpen(false)
        }}
      />
    </>
  )
}
