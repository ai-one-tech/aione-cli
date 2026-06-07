import type React from 'react'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import type { TermGridLinkFormState } from '../../types'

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
  return (
    <Dialog open={open} title="Link TermGrid Project" onClose={onClose}>
      <form className="space-y-4" onSubmit={onSubmit}>
        {error && <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{error}</div>}
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>Project Path</span>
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
            Cancel
          </Button>
          <Button type="submit" disabled={isSaving || !form.path.trim()}>
            Link
          </Button>
        </div>
      </form>
    </Dialog>
  )
}
