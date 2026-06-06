import type React from 'react'
import Check from 'lucide-react/dist/esm/icons/check'
import { cn } from '../../lib/utils'

export function Checkbox({
  className,
  ...props
}: Omit<React.InputHTMLAttributes<HTMLInputElement>, 'type'>) {
  return (
    <span className="relative inline-flex h-4 w-4 shrink-0 items-center justify-center">
      <input
        type="checkbox"
        className={cn(
          'peer h-4 w-4 cursor-pointer appearance-none rounded border border-slate-600 bg-slate-950 transition-colors checked:border-cyan-400 checked:bg-cyan-400 disabled:cursor-not-allowed disabled:opacity-50',
          className,
        )}
        {...props}
      />
      <Check className="pointer-events-none absolute h-3 w-3 text-slate-950 opacity-0 peer-checked:opacity-100" />
    </span>
  )
}
