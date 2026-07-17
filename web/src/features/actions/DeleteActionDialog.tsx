import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import type { ActionDefinition } from '../../types'
import { useI18n } from '../../i18n'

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
  const { t } = useI18n()
  return (
    <Dialog open={action !== null} title={t('action.delete')} onClose={onClose}>
      <div className="space-y-4">
        {error && <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{error}</div>}
        <div className="space-y-2 text-sm text-muted-foreground">
          <p>
            {t('action.deleteConfirm', { name: action?.name ?? '' })}
          </p>
          <p className="text-xs text-muted-foreground">{t('action.deleteHint')}</p>
        </div>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button
            type="button"
            variant="destructive"
            disabled={isDeleting || !action}
            onClick={() => {
              if (action) onConfirm(action)
            }}
          >
            {t('common.delete')}
          </Button>
        </div>
      </div>
    </Dialog>
  )
}
