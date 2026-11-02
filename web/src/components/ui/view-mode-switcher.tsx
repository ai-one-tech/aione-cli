import { useEffect, useRef, useState, type ComponentType } from 'react'
import ChevronDown from 'lucide-react/dist/esm/icons/chevron-down'
import { cn } from '../../lib/utils'
import { Button } from './button'

export type ViewModeOption<T extends string> = {
  value: T
  label: string
  icon: ComponentType<{ className?: string }>
}

/**
 * 通用「显示方式」切换控件 —— 图标按钮（当前模式图标）+ 下拉箭头，点击展开
 * 选项列表。`options` 是外部传入的数组，以后新增展示方式（如 table）只需
 * 在调用方的数组里加一项，这个组件本身不用改。
 */
export function ViewModeSwitcher<T extends string>({
  value,
  options,
  onChange,
  label,
}: {
  value: T
  options: ViewModeOption<T>[]
  onChange: (value: T) => void
  /** 触发按钮的 aria-label / title，以及下拉列表的 aria-label */
  label: string
}) {
  const [open, setOpen] = useState(false)
  const rootRef = useRef<HTMLDivElement | null>(null)
  const current = options.find((option) => option.value === value) ?? options[0]
  const CurrentIcon = current?.icon

  useEffect(() => {
    if (!open) return
    function handlePointerDown(event: PointerEvent) {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) {
        setOpen(false)
      }
    }
    function handleKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape') setOpen(false)
    }
    window.addEventListener('pointerdown', handlePointerDown)
    window.addEventListener('keydown', handleKeyDown)
    return () => {
      window.removeEventListener('pointerdown', handlePointerDown)
      window.removeEventListener('keydown', handleKeyDown)
    }
  }, [open])

  return (
    <div ref={rootRef} className="relative inline-flex shrink-0">
      <Button
        type="button"
        variant="outline"
        className="h-7 gap-1 px-1.5"
        onClick={() => setOpen((prev) => !prev)}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-label={label}
        title={label}
      >
        {CurrentIcon && <CurrentIcon className="h-3.5 w-3.5" />}
        <ChevronDown className="h-3 w-3 text-muted-foreground" />
      </Button>
      {open && (
        <div
          role="listbox"
          aria-label={label}
          className="absolute right-0 top-full z-30 mt-1 min-w-[8rem] rounded-md border bg-popover p-1 text-popover-foreground shadow-md"
        >
          {options.map((option) => {
            const Icon = option.icon
            const active = option.value === value
            return (
              <button
                key={option.value}
                type="button"
                role="option"
                aria-selected={active}
                className={cn(
                  'flex w-full items-center gap-2 rounded-sm px-2 py-1 text-left text-xs transition-colors hover:bg-accent hover:text-accent-foreground',
                  active && 'bg-accent/60 font-medium text-accent-foreground',
                )}
                onClick={() => {
                  onChange(option.value)
                  setOpen(false)
                }}
              >
                <Icon className="h-3.5 w-3.5" />
                {option.label}
              </button>
            )
          })}
        </div>
      )}
    </div>
  )
}
