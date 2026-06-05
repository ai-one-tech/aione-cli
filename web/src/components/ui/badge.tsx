import type React from 'react'
import { cn } from '../../lib/utils'

const toneClass = {
  default: 'border-slate-700 bg-slate-800 text-slate-200',
  running: 'border-cyan-400/40 bg-cyan-400/10 text-cyan-200',
  success: 'border-emerald-400/40 bg-emerald-400/10 text-emerald-200',
  warning: 'border-amber-400/40 bg-amber-400/10 text-amber-200',
  danger: 'border-rose-400/40 bg-rose-400/10 text-rose-200',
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
