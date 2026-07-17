import type React from 'react'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import type { TermGridLinkFormState } from '../../types'
import { useI18n } from '../../i18n'

export function TermGridLinkDialog({
  open,
  form,
  error,
  isSaving,
  onClose,
  onSubmit,
  onFormChange,
}: {
  open: boolean
  form: TermGridLinkFormState
  error: string | null
  isSaving: boolean
  onClose: () => void
  onSubmit: (event: React.FormEvent) => void
  onFormChange: (form: TermGridLinkFormState) => void
}) {
  const { t } = useI18n()
  return (
    <Dialog open={open} title={t('termGrid.linkTitle')} onClose={onClose}>
      <form className="space-y-4" onSubmit={onSubmit}>
        {error && <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{error}</div>}
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>{t('termGrid.projectPath')}</span>
          <Input
            value={form.path}
            onChange={(event) => onFormChange({ ...form, path: event.target.value })}
            placeholder="/path/to/project"
            required
            autoFocus
          />
        </label>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button type="submit" disabled={isSaving || !form.path.trim()}>
            {t('termGrid.link')}
          </Button>
        </div>
      </form>
    </Dialog>
  )
}
