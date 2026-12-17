import type React from 'react'
import { DirectoryField } from '../../components/DirectoryField'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { Textarea } from '../../components/ui/textarea'
import type { Pm2FormState } from '../../types'
import { useI18n } from '../../i18n'

export function Pm2FormDialog({
  open,
  form,
  error,
  isSaving,
  onClose,
  onSubmit,
  onFormChange,
}: {
  open: boolean
  form: Pm2FormState
  error: string | null
  isSaving: boolean
  onClose: () => void
  onSubmit: (event: React.FormEvent) => void
  onFormChange: (form: Pm2FormState) => void
}) {
  const { t } = useI18n()
  return (
    <Dialog open={open} title={t('pm2.addTask')} onClose={onClose}>
      <form className="space-y-4" onSubmit={onSubmit}>
        {error && <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{error}</div>}
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>{t('action.name')}</span>
          <Input value={form.name} onChange={(event) => onFormChange({ ...form, name: event.target.value })} required />
        </label>
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>{t('pm2.namespace')}</span>
          <Input
            value={form.namespace}
            onChange={(event) => onFormChange({ ...form, namespace: event.target.value })}
            placeholder="default"
          />
        </label>
        <div className="space-y-1 text-sm text-muted-foreground">
          <span>{t('action.workingDirectory')}</span>
          <DirectoryField value={form.cwd} onChange={(cwd) => onFormChange({ ...form, cwd })} placeholder="/path/to/project" />
        </div>
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>{t('action.shellCommand')}</span>
          <Textarea value={form.command} onChange={(event) => onFormChange({ ...form, command: event.target.value })} placeholder="npm run dev" required />
        </label>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button type="submit" disabled={isSaving}>
            {t('common.add')}
          </Button>
        </div>
      </form>
    </Dialog>
  )
}
