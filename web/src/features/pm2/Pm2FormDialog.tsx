import type React from 'react'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { Textarea } from '../../components/ui/textarea'
import type { Pm2FormState } from '../../types'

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
  return (
    <Dialog open={open} title="Add PM2 Task" onClose={onClose}>
      <form className="space-y-4" onSubmit={onSubmit}>
        {error && <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{error}</div>}
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>Name</span>
          <Input value={form.name} onChange={(event) => onFormChange({ ...form, name: event.target.value })} required />
        </label>
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>Namespace</span>
          <Input
            value={form.namespace}
            onChange={(event) => onFormChange({ ...form, namespace: event.target.value })}
            placeholder="default"
          />
        </label>
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>Working Directory</span>
          <Input value={form.cwd} onChange={(event) => onFormChange({ ...form, cwd: event.target.value })} placeholder="/path/to/project" />
        </label>
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>Shell Command</span>
          <Textarea value={form.command} onChange={(event) => onFormChange({ ...form, command: event.target.value })} placeholder="npm run dev" required />
        </label>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button type="submit" disabled={isSaving}>
            Add
          </Button>
        </div>
      </form>
    </Dialog>
  )
}
