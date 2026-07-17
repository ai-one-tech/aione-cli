import type { FormEvent } from 'react'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { useI18n, type Language } from '../../i18n'

export function SettingsDialog({
  open,
  terminalLogLines,
  language,
  error,
  isSaving,
  onClose,
  onSubmit,
  onTerminalLogLinesChange,
  onLanguageChange,
}: {
  open: boolean
  terminalLogLines: string
  language: Language
  error: string | null
  isSaving: boolean
  onClose: () => void
  onSubmit: (event: FormEvent) => void
  onTerminalLogLinesChange: (value: string) => void
  onLanguageChange: (value: Language) => void
}) {
  const { t } = useI18n()
  return (
    <Dialog open={open} title={t('common.settings')} onClose={onClose}>
      <form className="space-y-5" onSubmit={onSubmit}>
        <div className="space-y-2">
          <label htmlFor="display-language" className="block text-sm font-medium">
            {t('settings.language')}
          </label>
          <select
            id="display-language"
            value={language}
            onChange={(event) => onLanguageChange(event.target.value as Language)}
            className="flex h-10 w-full rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground ring-offset-background focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2"
          >
            <option value="zh-CN">{t('settings.chinese')}</option>
            <option value="en-US">{t('settings.english')}</option>
          </select>
          <p className="text-xs text-muted-foreground">{t('settings.languageHint')}</p>
        </div>
        <div className="space-y-2">
          <label htmlFor="terminal-log-lines" className="block text-sm font-medium">
            {t('settings.logLines')}
          </label>
          <Input
            id="terminal-log-lines"
            type="number"
            min={1}
            step={1}
            value={terminalLogLines}
            onChange={(event) => onTerminalLogLinesChange(event.target.value)}
            required
          />
          <p className="text-xs text-muted-foreground">{t('settings.logLinesHint')}</p>
        </div>
        {error && <p className="text-sm text-destructive">{error}</p>}
        <div className="flex justify-end gap-2">
          <Button type="button" variant="outline" onClick={onClose} disabled={isSaving}>
            {t('common.cancel')}
          </Button>
          <Button type="submit" disabled={isSaving || !terminalLogLines}>
            {isSaving ? t('common.saving') : t('common.save')}
          </Button>
        </div>
      </form>
    </Dialog>
  )
}
