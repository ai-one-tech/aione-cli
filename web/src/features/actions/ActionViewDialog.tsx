import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { Textarea } from '../../components/ui/textarea'
import { useI18n } from '../../i18n'
import type { ActionDefinition } from '../../types'

export function ActionViewDialog({ action, onClose }: { action: ActionDefinition | null; onClose: () => void }) {
  const { t } = useI18n()
  const envText = action ? Object.entries(action.env ?? {}).map(([key, value]) => `${key}=${value}`).join('\n') : ''
  const envFiles = action ? [...(action.env_files ?? []), action.env_file].filter(Boolean).join('\n') : ''

  return (
    <Dialog open={action !== null} title={t('action.viewTitle')} onClose={onClose}>
      <div className="space-y-4">
        <div className="grid gap-3 md:grid-cols-2">
          <label className="space-y-1 text-sm text-muted-foreground"><span>{t('action.name')}</span><Input value={action?.name ?? ''} readOnly /></label>
          <label className="space-y-1 text-sm text-muted-foreground"><span>{t('action.group')}</span><Input value={action?.group ?? ''} readOnly /></label>
        </div>
        <label className="space-y-1 text-sm text-muted-foreground"><span>{t('action.workingDirectory')}</span><Input value={action?.cwd ?? ''} readOnly /></label>
        <label className="space-y-1 text-sm text-muted-foreground"><span>{t('action.environmentVariables')}</span><Textarea value={envText} readOnly /></label>
        <label className="space-y-1 text-sm text-muted-foreground"><span>{t('action.environmentFile')}</span><Textarea value={envFiles} readOnly /></label>
        <label className="space-y-1 text-sm text-muted-foreground"><span>{t('action.operationType')}</span><Input value={action?.type ?? action?.action_type ?? 'shell'} readOnly /></label>
        <label className="space-y-1 text-sm text-muted-foreground"><span>{t('action.shellCommand')}</span><Textarea className="min-h-[180px]" value={action?.command ?? ''} readOnly /></label>
        <div className="flex justify-end"><Button type="button" variant="ghost" onClick={onClose}>{t('common.close')}</Button></div>
      </div>
    </Dialog>
  )
}
