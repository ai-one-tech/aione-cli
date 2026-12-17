import { useEffect, useState } from 'react'
import type React from 'react'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { useI18n } from '../../i18n'
import { GROUP_FILE_PATTERN, type Group } from './types'

const errorBox = 'rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive'

/** 把显示名转成合法文件名建议：小写、非法字符换成 -；中文等无法转换时返回空串。 */
function suggestFile(name: string) {
  return name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, '-')
    .replace(/^[^a-z0-9]+/, '')
    .replace(/-+$/, '')
}

export function CreateGroupDialog({
  open,
  error,
  isSaving,
  onClose,
  onSubmit,
}: {
  open: boolean
  error: string | null
  isSaving: boolean
  onClose: () => void
  onSubmit: (body: { file: string; name?: string }) => void
}) {
  const { t } = useI18n()
  const [file, setFile] = useState('')
  const [name, setName] = useState('')
  const [fileTouched, setFileTouched] = useState(false)
  useEffect(() => {
    if (open) {
      setFile('')
      setName('')
      setFileTouched(false)
    }
  }, [open])
  const fileValid = GROUP_FILE_PATTERN.test(file)

  function submit(event: React.FormEvent) {
    event.preventDefault()
    if (!fileValid) return
    const trimmed = name.trim()
    onSubmit({ file, ...(trimmed ? { name: trimmed } : {}) })
  }

  return (
    <Dialog open={open} title={t('termGrid.groups.createTitle')} onClose={onClose}>
      <form className="space-y-4" onSubmit={submit}>
        {error && <div className={errorBox}>{error}</div>}
        <label className="block space-y-1 text-sm text-muted-foreground">
          <span>{t('termGrid.groups.displayName')}</span>
          <Input
            value={name}
            autoFocus
            placeholder={t('termGrid.groups.displayNamePlaceholder')}
            onChange={(event) => {
              setName(event.target.value)
              if (!fileTouched) setFile(suggestFile(event.target.value))
            }}
          />
        </label>
        <label className="block space-y-1 text-sm text-muted-foreground">
          <span>{t('termGrid.groups.fileName')}</span>
          <Input
            className="font-mono"
            value={file}
            placeholder="dev"
            onChange={(event) => {
              setFileTouched(true)
              setFile(event.target.value)
            }}
          />
          <span className={file && !fileValid ? 'text-xs text-destructive' : 'text-xs'}>{t('termGrid.groups.fileNameHint')}</span>
        </label>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button type="submit" disabled={isSaving || !fileValid}>
            {t('termGrid.groups.create')}
          </Button>
        </div>
      </form>
    </Dialog>
  )
}

export function RenameGroupDialog({
  group,
  error,
  isSaving,
  onClose,
  onSubmit,
}: {
  group: Group | null
  error: string | null
  isSaving: boolean
  onClose: () => void
  onSubmit: (file: string, name: string) => void
}) {
  const { t } = useI18n()
  const [name, setName] = useState('')
  useEffect(() => {
    if (group) setName(group.name)
  }, [group])
  function submit(event: React.FormEvent) {
    event.preventDefault()
    if (group && name.trim()) onSubmit(group.file, name.trim())
  }
  return (
    <Dialog open={group !== null} title={t('termGrid.groups.renameTitle')} onClose={onClose}>
      <form className="space-y-4" onSubmit={submit}>
        {error && <div className={errorBox}>{error}</div>}
        <label className="block space-y-1 text-sm text-muted-foreground">
          <span>{t('termGrid.groups.displayName')}</span>
          <Input value={name} autoFocus onChange={(event) => setName(event.target.value)} />
        </label>
        <p className="text-xs text-muted-foreground">
          {t('termGrid.groups.renameHint', { file: group?.file ?? '' })}
        </p>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button type="submit" disabled={isSaving || !name.trim() || name.trim() === group?.name}>
            {t('common.save')}
          </Button>
        </div>
      </form>
    </Dialog>
  )
}

/** 通用二次确认对话框：删除分组、清空 cell 共用。 */
export function ConfirmDialog({
  open,
  title,
  lines,
  confirmLabel,
  error,
  isPending,
  onClose,
  onConfirm,
}: {
  open: boolean
  title: string
  lines: string[]
  confirmLabel: string
  error: string | null
  isPending: boolean
  onClose: () => void
  onConfirm: () => void
}) {
  const { t } = useI18n()
  return (
    <Dialog open={open} title={title} onClose={onClose}>
      <div className="space-y-4">
        {error && <div className={errorBox}>{error}</div>}
        <div className="space-y-2 text-sm text-muted-foreground">
          {lines.map((line) => (
            <p key={line}>{line}</p>
          ))}
        </div>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button type="button" variant="destructive" disabled={isPending} onClick={onConfirm}>
            {confirmLabel}
          </Button>
        </div>
      </div>
    </Dialog>
  )
}
