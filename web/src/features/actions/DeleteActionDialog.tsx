import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import type { ActionDefinition } from '../../types'

export function DeleteActionDialog({
  action,
  error,
  isDeleting,
  onClose,
  onConfirm,
}: {
  action: ActionDefinition | null
  error: string | null
  isDeleting: boolean
  onClose: () => void
  onConfirm: (action: ActionDefinition) => void
}) {
  return (
    <Dialog open={action !== null} title="Delete Action" onClose={onClose}>
      <div className="space-y-4">
        {error && <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{error}</div>}
        <div className="space-y-2 text-sm text-muted-foreground">
          <p>
            确认删除 <span className="font-medium text-foreground">{action?.name}</span>？
          </p>
          <p className="text-xs text-muted-foreground">删除后该 action 配置将被移除。</p>
        </div>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            type="button"
            variant="destructive"
            disabled={isDeleting || !action}
            onClick={() => {
              if (action) onConfirm(action)
            }}
          >
            Delete
          </Button>
        </div>
      </div>
    </Dialog>
  )
}
