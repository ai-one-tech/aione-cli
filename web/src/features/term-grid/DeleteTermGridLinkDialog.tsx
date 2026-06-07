import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import type { TermGridLink } from '../../types'

export function DeleteTermGridLinkDialog({
  link,
  error,
  isDeleting,
  onClose,
  onConfirm,
}: {
  link: TermGridLink | null
  error: string | null
  isDeleting: boolean
  onClose: () => void
  onConfirm: (link: TermGridLink) => void
}) {
  return (
    <Dialog open={link !== null} title="解除 TermGrid 关联" onClose={onClose}>
      <div className="space-y-4">
        {error && <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{error}</div>}
        <div className="space-y-2 text-sm text-muted-foreground">
          <p>
            确认解除 <span className="font-medium text-foreground">{link?.name}</span> 的 TermGrid 关联？
          </p>
          <p className="break-all text-xs text-muted-foreground">{link?.path}</p>
          <p className="text-xs text-muted-foreground">解除后该项目的 .tg 命令会从当前界面移除，正在运行的关联脚本会先停止。</p>
        </div>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            type="button"
            variant="destructive"
            disabled={isDeleting || !link}
            onClick={() => {
              if (link) onConfirm(link)
            }}
          >
            解除关联
          </Button>
        </div>
      </div>
    </Dialog>
  )
}
