import { useState } from 'react'
import FolderOpen from 'lucide-react/dist/esm/icons/folder-open'
import { DirectoryPicker } from './DirectoryPicker'
import { Button } from './ui/button'
import { Input } from './ui/input'
import { useI18n } from '../i18n'
import { cn } from '../lib/utils'

/**
 * 目录输入框 = 文本框 + “查看”按钮 + 目录浏览器。
 * 回车或点“查看”：浏览器跳转到输入框里的路径；路径为空时不可查看。
 * 浏览器里“选择当前目录”只回填输入框，不提交外层表单。
 */
export function DirectoryField({
  value,
  onChange,
  placeholder,
  required,
  autoFocus,
  mode = 'dir',
  defaultOpen = false,
  compact = false,
  resolveStart = (path) => path,
  toValue = (path) => path,
}: {
  value: string
  onChange: (value: string) => void
  placeholder?: string
  required?: boolean
  autoFocus?: boolean
  /** 'file'：浏览器同时列出文件，点击文件即回填。 */
  mode?: 'dir' | 'file'
  /** 打开表单时浏览器是否默认展开。 */
  defaultOpen?: boolean
  /** 紧凑尺寸（h-9 text-xs），与同表单里的其他输入框对齐。 */
  compact?: boolean
  /** 输入值 → 浏览起点（如相对路径换算成绝对路径）；返回空串表示无法查看。 */
  resolveStart?: (value: string) => string
  /** 浏览器选中的绝对路径 → 写回输入框的值。 */
  toValue?: (picked: string) => string
}) {
  const { t } = useI18n()
  const [open, setOpen] = useState(defaultOpen)
  const [view, setView] = useState(() => ({ path: resolveStart(value.trim()) || '~', nonce: 0 }))
  const start = resolveStart(value.trim())
  const size = compact ? 'h-9 text-xs' : 'h-10'

  const viewPath = () => {
    if (!start) return
    setView((prev) => ({ path: start, nonce: prev.nonce + 1 }))
    setOpen(true)
  }

  return (
    <div className="space-y-2">
      <div className="flex items-center gap-2">
        <Input
          className={cn(size, mode === 'file' && 'font-mono text-xs')}
          value={value}
          onChange={(event) => onChange(event.target.value)}
          onKeyDown={(event) => {
            // 回车 = 点击“查看”，而不是提交外层表单；输入法选词中的回车除外
            if (event.key !== 'Enter' || event.nativeEvent.isComposing) return
            event.preventDefault()
            viewPath()
          }}
          placeholder={placeholder}
          required={required}
          autoFocus={autoFocus}
        />
        <Button type="button" variant="outline" className={cn('shrink-0', size)} disabled={!start} onClick={viewPath}>
          <FolderOpen className="h-4 w-4" />
          {t('termGrid.dirPicker.view')}
        </Button>
      </div>
      {open && (
        <DirectoryPicker
          key={view.nonce}
          initialPath={view.path}
          mode={mode}
          onSelect={(path) => {
            onChange(toValue(path))
            // 常驻展开的浏览器（defaultOpen）保持显示；按需展开的选完即收起
            if (!defaultOpen) setOpen(false)
          }}
          onCancel={defaultOpen ? undefined : () => setOpen(false)}
        />
      )}
    </div>
  )
}
