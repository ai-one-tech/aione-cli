import type React from 'react'
import { cn } from '../../lib/utils'

/**
 * 键帽组件 —— 模仿 GitHub / Linear / Raycast 的键盘提示风格。
 * 用于在卡片左上角展示「Alt+1」「1」等可触发的快捷键提示。
 *
 * 用法：
 *   <Kbd>⌥</Kbd>
 *   <Kbd>1</Kbd>
 *   <KbdGroup separator="+"><Kbd>Alt</Kbd><Kbd>1</Kbd></KbdGroup>
 */
export function Kbd({ className, ...props }: React.HTMLAttributes<HTMLElement>) {
  return (
    <kbd
      className={cn(
        'inline-flex h-5 min-w-[1.25rem] items-center justify-center rounded-md border border-border bg-muted px-1.5 font-mono text-[10px] font-medium text-muted-foreground shadow-[0_1px_0_0_var(--border)]',
        className,
      )}
      {...props}
    />
  )
}

/**
 * 把多个 Kbd 用 + / ⏎ / etc 分隔符串成一组。常用于展示 chord。
 */
export function KbdGroup({
  children,
  separator = '+',
  className,
}: {
  children: React.ReactNode
  separator?: string
  className?: string
}) {
  const items = Array.isArray(children) ? children : [children]
  return (
    <span className={cn('inline-flex items-center gap-1', className)}>
      {items.map((child, idx) => (
        <span key={idx} className="inline-flex items-center gap-1">
          {idx > 0 && (
            <span aria-hidden className="text-[10px] text-muted-foreground/70">
              {separator}
            </span>
          )}
          {child}
        </span>
      ))}
    </span>
  )
}