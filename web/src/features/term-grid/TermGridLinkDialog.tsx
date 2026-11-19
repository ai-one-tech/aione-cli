import { useEffect, useState } from 'react'
import type React from 'react'
import FolderOpen from 'lucide-react/dist/esm/icons/folder-open'
import { DirectoryPicker } from '../../components/DirectoryPicker'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import type { TermGridLinkFormState } from '../../types'
import { useI18n } from '../../i18n'

export function TermGridLinkDialog({
  open,
  form,
  error,
  isSaving,
  onClose,
  onSubmit,
  onFormChange,
}: {
  open: boolean
  form: TermGridLinkFormState
  error: string | null
  isSaving: boolean
  onClose: () => void
  onSubmit: (event: React.FormEvent) => void
  onFormChange: (form: TermGridLinkFormState) => void
}) {
  const { t } = useI18n()
  // 浏览器默认展开；每次打开或点击“查看”都以 key 重挂载，跳转到输入框里的路径。
  const [view, setView] = useState({ path: '~', nonce: 0 })
  const formPath = form.path
  const viewPath = () => {
    const path = form.path.trim()
    if (path) setView((prev) => ({ path, nonce: prev.nonce + 1 }))
  }
  useEffect(() => {
    if (open) setView((prev) => ({ path: formPath.trim() || '~', nonce: prev.nonce + 1 }))
    // 仅在打开时同步一次起点
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open])
  return (
    <Dialog open={open} title={t('termGrid.linkTitle')} onClose={onClose}>
      <form className="space-y-4" onSubmit={onSubmit}>
        {error && <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{error}</div>}
        <div className="space-y-1 text-sm text-muted-foreground">
          <span>{t('termGrid.projectPath')}</span>
          <div className="flex items-center gap-2">
            <Input
              value={form.path}
              onChange={(event) => onFormChange({ ...form, path: event.target.value })}
              onKeyDown={(event) => {
                // 回车 = 点击“查看”，而不是提交关联表单
                if (event.key !== 'Enter' || event.nativeEvent.isComposing) return
                event.preventDefault()
                viewPath()
              }}
              placeholder="/path/to/project"
              required
              autoFocus
            />
            <Button
              type="button"
              variant="outline"
              className="h-10 shrink-0"
              disabled={!form.path.trim()}
              onClick={viewPath}
            >
              <FolderOpen className="h-4 w-4" />
              {t('termGrid.dirPicker.view')}
            </Button>
          </div>
        </div>
        <DirectoryPicker
          key={view.nonce}
          initialPath={view.path}
          onSelect={(path) => onFormChange({ ...form, path })}
        />

        <p className="text-xs text-muted-foreground">{t('termGrid.linkHint')}</p>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button type="submit" disabled={isSaving || !form.path.trim()}>
            {t('termGrid.link')}
          </Button>
        </div>
      </form>
    </Dialog>
  )
}
