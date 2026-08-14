import { useEffect, type React } from 'react'
import X from 'lucide-react/dist/esm/icons/x'
import { cn } from '../../lib/utils'
import { useI18n } from '../../i18n'
import { Button } from './button'

export function Dialog({
  open,
  title,
  children,
  onClose,
  className,
}: {
  open: boolean
  title: string
  children: React.ReactNode
  onClose: () => void
  className?: string
}) {
  const { t } = useI18n()

  useEffect(() => {
    if (!open) return
    function handleKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        event.preventDefault()
        onClose()
      }
    }
    window.addEventListener('keydown', handleKeyDown)
    return () => window.removeEventListener('keydown', handleKeyDown)
  }, [open, onClose])

  if (!open) return null

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-background/80 backdrop-blur-sm p-4">
      <div className={cn('max-h-[90vh] w-full max-w-2xl overflow-auto rounded-lg border bg-card text-card-foreground shadow-lg', className)}>
        <div className="flex items-center justify-between border-b px-4 py-3">
          <h2 className="text-base font-semibold">{title}</h2>
          <Button type="button" variant="ghost" className="h-8 w-8 px-0" onClick={onClose} aria-label={t('common.close')}>
            <X className="h-4 w-4" />
          </Button>
        </div>
        <div className={cn('p-4')}>{children}</div>
      </div>
    </div>
  )
}
