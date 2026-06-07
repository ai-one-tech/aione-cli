import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import type { Pm2Process } from '../../types'

export function DeletePm2Dialog({
  process,
  error,
  isDeleting,
  onClose,
  onConfirm,
}: {
  process: Pm2Process | null
  error: string | null
  isDeleting: boolean
  onClose: () => void
  onConfirm: (process: Pm2Process) => void
}) {
  return (
    <Dialog open={process !== null} title="Delete PM2 Process" onClose={onClose}>
      <div className="space-y-4">
        {error && <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{error}</div>}
        <div className="space-y-2 text-sm text-muted-foreground">
          <p>
            确认从 PM2 删除 <span className="font-medium text-foreground">{process?.name}</span>？
          </p>
          <p className="text-xs text-muted-foreground">删除后该进程会从 PM2 进程列表中移除。</p>
        </div>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            type="button"
            variant="destructive"
            disabled={isDeleting || !process}
            onClick={() => {
              if (process) onConfirm(process)
            }}
          >
            Delete
          </Button>
        </div>
      </div>
    </Dialog>
  )
}
