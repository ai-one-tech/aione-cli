import type { FormEvent } from 'react'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { useI18n, type Language } from '../../i18n'

export function SettingsDialog({
  open,
  terminalLogLines,
  terminalLogBytesPerLine,
  terminalLogBytesPerRun,
  terminalLogListLines,
  probeRetentionDays,
  runsRetentionDays,
  pm2PollIntervalSecs,
  termGridPollIntervalSecs,
  language,
  error,
  isSaving,
  onClose,
  onSubmit,
  onTerminalLogLinesChange,
  onTerminalLogBytesPerLineChange,
  onTerminalLogBytesPerRunChange,
  onTerminalLogListLinesChange,
  onProbeRetentionDaysChange,
  onRunsRetentionDaysChange,
  onPm2PollIntervalSecsChange,
  onTermGridPollIntervalSecsChange,
  onLanguageChange,
}: {
  open: boolean
  terminalLogLines: string
  terminalLogBytesPerLine: string
  terminalLogBytesPerRun: string
  terminalLogListLines: string
  probeRetentionDays: string
  runsRetentionDays: string
  pm2PollIntervalSecs: string
  termGridPollIntervalSecs: string
  language: Language
  error: string | null
  isSaving: boolean
  onClose: () => void
  onSubmit: (event: FormEvent) => void
  onTerminalLogLinesChange: (value: string) => void
  onTerminalLogBytesPerLineChange: (value: string) => void
  onTerminalLogBytesPerRunChange: (value: string) => void
  onTerminalLogListLinesChange: (value: string) => void
  onProbeRetentionDaysChange: (value: string) => void
  onRunsRetentionDaysChange: (value: string) => void
  onPm2PollIntervalSecsChange: (value: string) => void
  onTermGridPollIntervalSecsChange: (value: string) => void
  onLanguageChange: (value: Language) => void
}) {
  const { t } = useI18n()
  const canSubmit =
    !isSaving &&
    !!terminalLogLines &&
    !!terminalLogBytesPerLine &&
    !!terminalLogBytesPerRun &&
    !!terminalLogListLines &&
    !!probeRetentionDays &&
    !!runsRetentionDays &&
    !!pm2PollIntervalSecs &&
    !!termGridPollIntervalSecs

  return (
    <Dialog
      open={open}
      title={t('common.settings')}
      onClose={onClose}
      footer={
        <>
          <Button type="button" variant="outline" onClick={onClose} disabled={isSaving}>
            {t('common.cancel')}
          </Button>
          <Button
            type="submit"
            form="settings-dialog-form"
            disabled={!canSubmit}
          >
            {isSaving ? t('common.saving') : t('common.save')}
          </Button>
        </>
      }
    >
      <form id="settings-dialog-form" className="space-y-5" onSubmit={onSubmit}>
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
        <div className="space-y-2">
          <label htmlFor="terminal-log-bytes-per-line" className="block text-sm font-medium">
            {t('settings.logBytesPerLine')}
          </label>
          <Input
            id="terminal-log-bytes-per-line"
            type="number"
            min={1}
            step={1}
            value={terminalLogBytesPerLine}
            onChange={(event) => onTerminalLogBytesPerLineChange(event.target.value)}
            required
          />
          <p className="text-xs text-muted-foreground">{t('settings.logBytesPerLineHint')}</p>
        </div>
        <div className="space-y-2">
          <label htmlFor="terminal-log-bytes-per-run" className="block text-sm font-medium">
            {t('settings.logBytesPerRun')}
          </label>
          <Input
            id="terminal-log-bytes-per-run"
            type="number"
            min={1}
            step={1}
            value={terminalLogBytesPerRun}
            onChange={(event) => onTerminalLogBytesPerRunChange(event.target.value)}
            required
          />
          <p className="text-xs text-muted-foreground">{t('settings.logBytesPerRunHint')}</p>
        </div>
        <div className="space-y-2">
          <label htmlFor="terminal-log-list-lines" className="block text-sm font-medium">
            {t('settings.logListLines')}
          </label>
          <Input
            id="terminal-log-list-lines"
            type="number"
            min={1}
            step={1}
            value={terminalLogListLines}
            onChange={(event) => onTerminalLogListLinesChange(event.target.value)}
            required
          />
          <p className="text-xs text-muted-foreground">{t('settings.logListLinesHint')}</p>
        </div>
        <div className="space-y-2">
          <label htmlFor="probe-retention-days" className="block text-sm font-medium">
            {t('settings.probeRetentionDays')}
          </label>
          <Input
            id="probe-retention-days"
            type="number"
            min={1}
            step={1}
            value={probeRetentionDays}
            onChange={(event) => onProbeRetentionDaysChange(event.target.value)}
            required
          />
          <p className="text-xs text-muted-foreground">{t('settings.probeRetentionDaysHint')}</p>
        </div>
        <div className="space-y-2">
          <label htmlFor="runs-retention-days" className="block text-sm font-medium">
            {t('settings.runsRetentionDays')}
          </label>
          <Input
            id="runs-retention-days"
            type="number"
            min={1}
            step={1}
            value={runsRetentionDays}
            onChange={(event) => onRunsRetentionDaysChange(event.target.value)}
            required
          />
          <p className="text-xs text-muted-foreground">{t('settings.runsRetentionDaysHint')}</p>
        </div>
        <div className="space-y-2">
          <label htmlFor="pm2-poll-interval-secs" className="block text-sm font-medium">
            {t('settings.pm2PollIntervalSecs')}
          </label>
          <Input
            id="pm2-poll-interval-secs"
            type="number"
            min={1}
            step={1}
            value={pm2PollIntervalSecs}
            onChange={(event) => onPm2PollIntervalSecsChange(event.target.value)}
            required
          />
          <p className="text-xs text-muted-foreground">{t('settings.pm2PollIntervalSecsHint')}</p>
        </div>
        <div className="space-y-2">
          <label htmlFor="term-grid-poll-interval-secs" className="block text-sm font-medium">
            {t('settings.termGridPollIntervalSecs')}
          </label>
          <Input
            id="term-grid-poll-interval-secs"
            type="number"
            min={1}
            step={1}
            value={termGridPollIntervalSecs}
            onChange={(event) => onTermGridPollIntervalSecsChange(event.target.value)}
            required
          />
          <p className="text-xs text-muted-foreground">{t('settings.termGridPollIntervalSecsHint')}</p>
        </div>
        {error && <p className="text-sm text-destructive">{error}</p>}
      </form>
    </Dialog>
  )
}