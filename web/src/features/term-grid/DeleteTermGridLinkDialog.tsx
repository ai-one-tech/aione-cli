import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import type { TermGridLink } from '../../types'
import { useI18n } from '../../i18n'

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
  const { t } = useI18n()
  return (
    <Dialog open={link !== null} title={t('termGrid.unlinkTitle')} onClose={onClose}>
      <div className="space-y-4">
        {error && <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{error}</div>}
        <div className="space-y-2 text-sm text-muted-foreground">
          <p>
            {t('termGrid.unlinkConfirm', { name: link?.name ?? '' })}
          </p>
          <p className="break-all text-xs text-muted-foreground">{link?.path}</p>
          <p className="text-xs text-muted-foreground">{t('termGrid.unlinkHint')}</p>
        </div>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button
            type="button"
            variant="destructive"
            disabled={isDeleting || !link}
            onClick={() => {
              if (link) onConfirm(link)
            }}
          >
            {t('app.unlink')}
          </Button>
        </div>
      </div>
    </Dialog>
  )
}
