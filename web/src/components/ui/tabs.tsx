import type React from 'react'
import { cn } from '../../lib/utils'

export function TabsList({ className, ...props }: React.HTMLAttributes<HTMLDivElement>) {
  return <div className={cn('flex flex-wrap items-center gap-2', className)} {...props} />
}

export function TabsTrigger({
  active,
  className,
  ...props
}: React.ButtonHTMLAttributes<HTMLButtonElement> & { active?: boolean }) {
  return (
    <button
      className={cn(
        'h-9 rounded-md border px-3 text-sm font-medium transition-colors',
        active
          ? 'border-cyan-400 bg-cyan-400 text-slate-950'
          : 'border-slate-800 bg-slate-900 text-slate-300 hover:bg-slate-800 hover:text-slate-100',
        className,
      )}
      {...props}
    />
  )
}
