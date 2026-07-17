import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import type { Pm2Process } from '../../types'
import { useI18n } from '../../i18n'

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
  const { t } = useI18n()
  return (
    <Dialog open={process !== null} title={t('pm2.deleteProcess')} onClose={onClose}>
      <div className="space-y-4">
        {error && <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{error}</div>}
        <div className="space-y-2 text-sm text-muted-foreground">
          <p>
            {t('pm2.deleteConfirm', { name: process?.name ?? '' })}
          </p>
          <p className="text-xs text-muted-foreground">{t('pm2.deleteHint')}</p>
        </div>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button
            type="button"
            variant="destructive"
            disabled={isDeleting || !process}
            onClick={() => {
              if (process) onConfirm(process)
            }}
          >
            {t('common.delete')}
          </Button>
        </div>
      </div>
    </Dialog>
  )
}
