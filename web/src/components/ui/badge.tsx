import type React from 'react'
import { cn } from '../../lib/utils'

const toneClass = {
  default: 'border-transparent bg-secondary text-secondary-foreground',
  running: 'border-primary/40 bg-primary/10 text-primary',
  success: 'border-emerald-400/40 bg-emerald-500/10 text-emerald-600 dark:text-emerald-400',
  warning: 'border-amber-400/40 bg-amber-500/10 text-amber-600 dark:text-amber-400',
  danger: 'border-rose-400/40 bg-rose-500/10 text-rose-600 dark:text-rose-400',
}

export function Badge({
  className,
  tone = 'default',
  ...props
}: React.HTMLAttributes<HTMLSpanElement> & { tone?: keyof typeof toneClass }) {
  return (
    <span
      className={cn(
        'inline-flex h-6 items-center rounded-md border px-2 text-xs font-medium',
        toneClass[tone],
        className,
      )}
      {...props}
    />
  )
}
