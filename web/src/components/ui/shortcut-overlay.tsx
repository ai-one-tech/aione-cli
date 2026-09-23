import type { ComponentType } from 'react'
import Loader2 from 'lucide-react/dist/esm/icons/loader-2'
import { cn } from '../../lib/utils'
import { Kbd } from './kbd'

/**
 * 共享的「快捷键选中态」视觉组件 —— 由 ActionCard / Pm2ProcessCard 等通用卡片复用。
 * 包含：
 *   - 半透明遮罩层（覆盖整张卡）
 *   - 中央居中的大号浮层（4 个操作键帽）
 *   - 500ms 冷却期内的「加载中...」占位
 *
 * 注意遮罩 + 浮层的位置参照最近的 `relative` 祖先，所以父组件需要在自己的
 * root Card 上加 `relative` 类。
 */
export type ShortcutOperation = {
  digit: string
  icon: ComponentType<{ className?: string }>
  label: string
  /**
   * 与对应卡片按钮的 `disabled` 状态同步：true 时键帽 / 图标 / 文字会灰显，
   * 提示用户该操作在当前状态下不可触发。是否阻断键盘事件由
   * `useCellShortcuts` 的 `isOperationAvailable` 回调统一控制，
   * 这样卡片、弹窗、键盘三方始终保持一致。
   */
  disabled?: boolean
}

export function ShortcutOverlay({
  ready,
  title,
  escapeHint,
  loadingHint,
  operations,
}: {
  /** 是否度过了双击后的冷却期。false 时显示加载中占位，避免误触第二步。 */
  ready: boolean
  /** 浮层标题（i18n 文案已在外层 t 过） */
  title: string
  /** 底部 Esc 提示文案，未传则不渲染 */
  escapeHint?: string
  /** 加载中文案，未传则 fallback 到默认 */
  loadingHint?: string
  /** 4 个第二步操作的键帽 / 图标 / 文字标签 */
  operations: ShortcutOperation[]
}) {
  return (
    <>
      {/* 全卡遮罩 —— 让中央浮窗视觉上更聚焦。z-10 比卡内普通内容高，比浮窗 z-20 低 */}
      <div
        aria-hidden
        className="pointer-events-none absolute inset-0 z-10 rounded-lg bg-background/60 backdrop-blur-[1px]"
      />
      <div
        role="dialog"
        aria-label={title}
        className="absolute left-[10%] top-[30%] z-20 flex w-[80%] flex-col gap-3 rounded-lg border-2 border-primary bg-card/95 p-4 shadow-xl backdrop-blur"
        aria-live="polite"
      >
        {ready ? (
          <>
            <p className="text-sm font-semibold text-primary">{title}</p>
            <div className="grid grid-cols-4 gap-2">
              {operations.map((op) => (
                <ShortcutOpCell
                  key={op.digit}
                  digit={op.digit}
                  icon={op.icon}
                  label={op.label}
                  disabled={op.disabled}
                />
              ))}
            </div>
            {escapeHint ? (
              <p className="text-xs text-muted-foreground">{escapeHint}</p>
            ) : null}
          </>
        ) : (
          <div className="flex items-center justify-center gap-2 py-6 text-sm text-muted-foreground">
            <Loader2 className="h-4 w-4 animate-spin text-primary" aria-hidden />
            <span>{loadingHint ?? 'Loading…'}</span>
          </div>
        )}
      </div>
    </>
  )
}

function ShortcutOpCell({
  digit,
  icon: Icon,
  label,
  disabled,
}: {
  digit: string
  icon: ComponentType<{ className?: string }>
  label: string
  disabled?: boolean
}) {
  return (
    <div
      aria-disabled={disabled || undefined}
      className={cn(
        'flex flex-col items-center gap-1.5 transition-opacity',
        disabled && 'cursor-not-allowed opacity-40',
      )}
    >
      <Kbd
        className={cn(
          'h-8 min-w-[2rem] px-2 font-mono text-base font-semibold',
          disabled && 'text-muted-foreground/70',
        )}
      >
        {digit}
      </Kbd>
      <Icon className={cn('h-5 w-5 text-primary', disabled && 'text-muted-foreground/70')} />
      <span className={cn('text-xs font-medium', disabled && 'text-muted-foreground/70')}>
        {label}
      </span>
    </div>
  )
}