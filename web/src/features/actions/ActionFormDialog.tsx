import type React from 'react'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { Textarea } from '../../components/ui/textarea'
import type { ActionDefinition, ActionFormState } from '../../types'

export function ActionFormDialog({
  editingAction,
  form,
  error,
  isSaving,
  onClose,
  onSubmit,
  onFormChange,
}: {
  editingAction: ActionDefinition | null
  form: ActionFormState
  error: string | null
  isSaving: boolean
  onClose: () => void
  onSubmit: (event: React.FormEvent) => void
  onFormChange: (form: ActionFormState) => void
}) {
  return (
    <Dialog open={editingAction !== null} title={editingAction?.id ? 'Edit Action' : 'Add Action'} onClose={onClose}>
      <form className="space-y-4" onSubmit={onSubmit}>
        {error && <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{error}</div>}
        <div className="grid gap-3 md:grid-cols-2">
          <label className="space-y-1 text-sm text-muted-foreground">
            <span>Name</span>
            <Input value={form.name} onChange={(event) => onFormChange({ ...form, name: event.target.value })} required />
          </label>
          <label className="space-y-1 text-sm text-muted-foreground">
            <span>Group</span>
            <Input value={form.group} onChange={(event) => onFormChange({ ...form, group: event.target.value })} />
          </label>
        </div>
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>Working Directory</span>
          <Input value={form.cwd} onChange={(event) => onFormChange({ ...form, cwd: event.target.value })} placeholder="/path/to/project" />
        </label>
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>Environment Variables</span>
          <Textarea value={form.envText} onChange={(event) => onFormChange({ ...form, envText: event.target.value })} placeholder={'KEY=value\nPORT=3000'} />
        </label>
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>Environment File</span>
          <Input value={form.envFile} onChange={(event) => onFormChange({ ...form, envFile: event.target.value })} placeholder=".env.local" />
        </label>
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>Operation Type</span>
          <Input value="shell" disabled />
        </label>
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>Shell Command</span>
          <Textarea value={form.command} onChange={(event) => onFormChange({ ...form, command: event.target.value })} required />
        </label>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button type="submit" disabled={isSaving}>
            Save
          </Button>
        </div>
      </form>
    </Dialog>
  )
}
