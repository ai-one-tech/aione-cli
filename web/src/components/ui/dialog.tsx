import { useEffect, type ReactNode } from 'react'
import X from 'lucide-react/dist/esm/icons/x'
import { cn } from '../../lib/utils'
import { useI18n } from '../../i18n'
import { Button } from './button'

export function Dialog({
  open,
  title,
  children,
  footer,
  onClose,
  className,
  bodyClassName,
}: {
  open: boolean
  title: string
  children: ReactNode
  /**
   * Optional footer pinned to the bottom of the dialog. Use this when the
   * dialog has a primary/secondary button row that should stay visible while
   * the body scrolls. When `footer` is provided, the children container keeps
   * its own scroll behavior, but the footer is rendered outside that scroll
   * region so it never moves with the content.
   */
  footer?: ReactNode
  onClose: () => void
  className?: string
  /**
   * Optional classes for the body container. Merged over the defaults via
   * `cn`/tailwind-merge, so a caller can hand scrolling to an inner element
   * instead of the whole body — e.g. pass
   * `flex min-h-0 flex-col overflow-hidden` and mark exactly one child
   * `min-h-0 flex-1 overflow-auto` to keep headers/notices pinned while only
   * that child scrolls.
   */
  bodyClassName?: string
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
      <div className={cn('flex max-h-[90vh] w-full max-w-2xl flex-col rounded-lg border bg-card text-card-foreground shadow-lg', className)}>
        <div className="flex flex-none items-center justify-between border-b px-4 py-2.5">
          <h2 className="text-sm font-semibold">{title}</h2>
          <Button type="button" variant="ghost" className="h-6 w-6 px-0" onClick={onClose} aria-label={t('common.close')}>
            <X className="h-3.5 w-3.5" />
          </Button>
        </div>
        <div className={cn('flex-1 overflow-auto p-4', bodyClassName)}>{children}</div>
        {footer ? (
          <div className="flex flex-none items-center justify-end gap-2 border-t bg-card px-4 py-2.5">
            {footer}
          </div>
        ) : null}
      </div>
    </div>
  )
}
