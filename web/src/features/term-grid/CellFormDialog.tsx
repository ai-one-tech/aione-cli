import { useEffect, useState } from 'react'
import type React from 'react'
import ChevronDown from 'lucide-react/dist/esm/icons/chevron-down'
import Check from 'lucide-react/dist/esm/icons/check'
import X from 'lucide-react/dist/esm/icons/x'
import ChevronRight from 'lucide-react/dist/esm/icons/chevron-right'
import { DirectoryField } from '../../components/DirectoryField'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { Textarea } from '../../components/ui/textarea'
import { useI18n } from '../../i18n'
import { cn } from '../../lib/utils'
import { EnvEditor, PathListEditor } from './CellListEditors'
import {
  pickerStart,
  toStoredCwd,
  buildCellInput,
  buildCellPatch,
  cellToForm,
  emptyCellForm,
  validateCellForm,
  type CellFormState,
} from './cellForm'
import { CELL_BORDER_COLORS, CELL_DELAY_MAX, CELL_ORDER_MAX, CELL_TITLE_MAX, type CellFormTarget, type CellInput, type CellPatch } from './types'

export type CellSubmit = { mode: 'create'; input: CellInput } | { mode: 'edit'; patch: CellPatch }

const PLATFORMS = ['win32', 'darwin', 'linux'] as const
const monoTextarea = 'min-h-[72px] font-mono text-xs'

export function CellFormDialog({
  target,
  projectPath,
  isSaving,
  error,
  onClose,
  onSubmit,
}: {
  target: CellFormTarget | null
  projectPath: string
  isSaving: boolean
  error: string | null
  onClose: () => void
  onSubmit: (payload: CellSubmit) => void
}) {
  const { t } = useI18n()
  const [form, setForm] = useState<CellFormState>(emptyCellForm)
  const [showPlatforms, setShowPlatforms] = useState(false)
  const [localError, setLocalError] = useState<string | null>(null)

  useEffect(() => {
    if (!target) return
    const next = target.mode === 'edit' ? cellToForm(target.cell) : emptyCellForm()
    setForm(next)
    setShowPlatforms(PLATFORMS.some((key) => next.command[key] !== ''))
    setLocalError(null)
  }, [target])

  function submit(event: React.FormEvent) {
    event.preventDefault()
    if (!target) return
    const errorKey = validateCellForm(form)
    if (errorKey) {
      setLocalError(t(errorKey))
      return
    }
    setLocalError(null)
    if (target.mode === 'create') {
      onSubmit({ mode: 'create', input: buildCellInput(form) })
      return
    }
    const patch = buildCellPatch(form, target.cell)
    if (Object.keys(patch).length === 0) {
      onClose()
      return
    }
    onSubmit({ mode: 'edit', patch })
  }

  const shownError = localError ?? error
  const title = target
    ? target.mode === 'create'
      ? t('termGrid.cell.createTitle', { group: target.group.name })
      : t('termGrid.cell.editTitle', { name: target.cell.title })
    : ''

  return (
    <Dialog
      open={target !== null}
      title={title}
      onClose={onClose}
      className="max-w-3xl"
      footer={
        <>
          <Button type="button" variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button type="submit" form="term-grid-cell-form" disabled={isSaving}>
            {isSaving ? t('common.saving') : t('common.save')}
          </Button>
        </>
      }
    >
      <form id="term-grid-cell-form" className="space-y-4" onSubmit={submit}>
        {shownError && (
          <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{shownError}</div>
        )}
        <label className="block space-y-1 text-sm text-muted-foreground">
          <span>{t('termGrid.cell.title')}</span>
          <Input
            value={form.title}
            maxLength={CELL_TITLE_MAX}
            autoFocus
            onChange={(event) => setForm({ ...form, title: event.target.value })}
          />
        </label>

        <div className="space-y-2">
          <label className="block space-y-1 text-sm text-muted-foreground">
            <span>{t('termGrid.cell.command')}</span>
            <Textarea
              className={monoTextarea}
              value={form.command.default}
              placeholder={t('termGrid.cell.commandPlaceholder')}
              onChange={(event) => setForm({ ...form, command: { ...form.command, default: event.target.value } })}
            />
          </label>
          <button
            type="button"
            className="flex items-center gap-1 text-xs text-muted-foreground hover:text-foreground"
            onClick={() => setShowPlatforms((value) => !value)}
          >
            {showPlatforms ? <ChevronDown className="h-3.5 w-3.5" /> : <ChevronRight className="h-3.5 w-3.5" />}
            {t('termGrid.cell.platformOverrides')}
          </button>
          {showPlatforms && (
            <div className="space-y-2 rounded-md border bg-muted/30 p-2">
              <p className="text-xs text-muted-foreground">{t('termGrid.cell.platformHint')}</p>
              {PLATFORMS.map((platform) => (
                <label key={platform} className="block space-y-1 text-xs text-muted-foreground">
                  <span className="font-mono">{platform}</span>
                  <Textarea
                    className={monoTextarea}
                    value={form.command[platform]}
                    onChange={(event) => setForm({ ...form, command: { ...form.command, [platform]: event.target.value } })}
                  />
                </label>
              ))}
            </div>
          )}
        </div>

        <div className="space-y-1 text-sm text-muted-foreground">
          <span>{t('termGrid.cell.cwd')}</span>
          <DirectoryField
            value={form.cwd}
            placeholder={t('termGrid.cell.cwdPlaceholder')}
            onChange={(cwd) => setForm({ ...form, cwd })}
            resolveStart={(value) => pickerStart(value, projectPath)}
            toValue={(picked) => toStoredCwd(picked, projectPath)}
          />
          <p className="text-xs">{t('termGrid.cell.cwdHint')}</p>
        </div>

        <div className="space-y-1 text-sm text-muted-foreground">
          <span>{t('termGrid.cell.env')}</span>
          <EnvEditor rows={form.env} onChange={(env) => setForm({ ...form, env })} />
        </div>

        <div className="space-y-1 text-sm text-muted-foreground">
          <span>{t('termGrid.cell.envFiles')}</span>
          <PathListEditor projectPath={projectPath} items={form.envFiles} onChange={(envFiles) => setForm({ ...form, envFiles })} />
        </div>

        <div className="grid gap-4 sm:grid-cols-2">
          <div className="space-y-1 text-sm text-muted-foreground">
            <span>{t('termGrid.cell.borderColor')}</span>
            <div className="flex flex-wrap items-center gap-2" role="radiogroup" aria-label={t('termGrid.cell.borderColor')}>
              <button
                type="button"
                role="radio"
                aria-checked={!form.borderColor}
                title={t('termGrid.cell.colorNone')}
                className={cn(
                  'flex h-7 w-7 items-center justify-center rounded-full border-2 bg-background text-muted-foreground',
                  !form.borderColor ? 'border-primary' : 'border-border',
                )}
                onClick={() => setForm({ ...form, borderColor: '' })}
              >
                <X className="h-3.5 w-3.5" />
              </button>
              {CELL_BORDER_COLORS.map((color) => (
                <button
                  key={color}
                  type="button"
                  role="radio"
                  aria-checked={form.borderColor.toLowerCase() === color}
                  title={color}
                  className={cn(
                    'flex h-7 w-7 items-center justify-center rounded-full border-2 text-white',
                    form.borderColor.toLowerCase() === color ? 'border-primary ring-2 ring-primary/30' : 'border-transparent',
                  )}
                  style={{ backgroundColor: color }}
                  onClick={() => setForm({ ...form, borderColor: color })}
                >
                  {form.borderColor.toLowerCase() === color && <Check className="h-3.5 w-3.5" />}
                </button>
              ))}
              {form.borderColor && !(CELL_BORDER_COLORS as readonly string[]).includes(form.borderColor.toLowerCase()) && (
                <span className="flex items-center gap-1 font-mono text-xs">
                  <span className="h-4 w-4 rounded-full border" style={{ backgroundColor: form.borderColor }} />
                  {form.borderColor}
                </span>
              )}
            </div>
          </div>
          <label className="block space-y-1 text-sm text-muted-foreground">
            <span>{t('termGrid.cell.delay')}</span>
            <Input
              type="number"
              min={0}
              max={CELL_DELAY_MAX}
              step={1}
              value={form.delay}
              onChange={(event) => setForm({ ...form, delay: event.target.value })}
            />
          </label>
          <label className="block space-y-1 text-sm text-muted-foreground">
            <span>{t('termGrid.cell.order')}</span>
            <Input
              type="number"
              min={1}
              max={CELL_ORDER_MAX}
              step={1}
              placeholder={target?.mode === 'create' ? t('termGrid.cell.orderAuto') : undefined}
              value={form.order}
              onChange={(event) => setForm({ ...form, order: event.target.value })}
            />
            <span className="block text-xs">{t('termGrid.cell.orderHint')}</span>
          </label>
        </div>
      </form>
    </Dialog>
  )
}
