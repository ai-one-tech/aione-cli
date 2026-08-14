import { useState, type FormEvent } from 'react'
import Copy from 'lucide-react/dist/esm/icons/copy'
import Eye from 'lucide-react/dist/esm/icons/eye'
import EyeOff from 'lucide-react/dist/esm/icons/eye-off'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { useI18n, type Language } from '../../i18n'

export function SettingsDialog({
  open,
  terminalLogLines,
  probeRetentionDays,
  pm2PollIntervalSecs,
  termGridPollIntervalSecs,
  language,
  error,
  isSaving,
  mcpEndpoint,
  mcpEnabled,
  mcpToken,
  onClose,
  onSubmit,
  onTerminalLogLinesChange,
  onProbeRetentionDaysChange,
  onPm2PollIntervalSecsChange,
  onTermGridPollIntervalSecsChange,
  onLanguageChange,
}: {
  open: boolean
  terminalLogLines: string
  probeRetentionDays: string
  pm2PollIntervalSecs: string
  termGridPollIntervalSecs: string
  language: Language
  error: string | null
  isSaving: boolean
  mcpEndpoint: string
  mcpEnabled: boolean
  mcpToken: string | null
  onClose: () => void
  onSubmit: (event: FormEvent) => void
  onTerminalLogLinesChange: (value: string) => void
  onProbeRetentionDaysChange: (value: string) => void
  onPm2PollIntervalSecsChange: (value: string) => void
  onTermGridPollIntervalSecsChange: (value: string) => void
  onLanguageChange: (value: Language) => void
}) {
  const { t } = useI18n()
  const [showToken, setShowToken] = useState(false)
  const mcpConfigSnippet = JSON.stringify(
    {
      mcpServers: {
        'aione-cli': {
          url: mcpEndpoint,
          ...(mcpEnabled && mcpToken ? { headers: { Authorization: `Bearer ${mcpToken}` } } : {}),
        },
      },
    },
    null,
    2,
  )
  return (
    <Dialog open={open} title={t('common.settings')} onClose={onClose}>
      <div className="space-y-6">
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
        <div className="flex justify-end gap-2">
          <Button type="button" variant="outline" onClick={onClose} disabled={isSaving}>
            {t('common.cancel')}
          </Button>
          <Button
            type="submit"
            disabled={
              isSaving ||
              !terminalLogLines ||
              !probeRetentionDays ||
              !pm2PollIntervalSecs ||
              !termGridPollIntervalSecs
            }
          >
            {isSaving ? t('common.saving') : t('common.save')}
          </Button>
        </div>
      </form>
      <div className="space-y-4 border-t pt-5">
        <h3 className="text-sm font-semibold">{t('settings.mcpTitle')}</h3>
        <div className="space-y-2">
          <label className="block text-sm font-medium">{t('settings.mcpEndpoint')}</label>
          <div className="relative">
            <Input readOnly value={mcpEndpoint} className="pr-12" />
            <Button
              type="button"
              variant="ghost"
              className="absolute right-1 top-1 h-8 w-8 px-0"
              onClick={() => void navigator.clipboard?.writeText(mcpEndpoint)}
              aria-label={t('settings.copy')}
              title={t('settings.copy')}
            >
              <Copy className="h-4 w-4" />
            </Button>
          </div>
          <p className="text-xs text-muted-foreground">{t('settings.mcpEndpointHint')}</p>
        </div>
        <div className="space-y-2">
          <label className="block text-sm font-medium">{t('settings.mcpToken')}</label>
          {mcpEnabled && mcpToken ? (
            <>
              <div className="relative">
                <Input readOnly type={showToken ? 'text' : 'password'} value={mcpToken} className="pr-20" />
                <div className="absolute right-1 top-1 flex items-center gap-1">
                  <Button
                    type="button"
                    variant="ghost"
                    className="h-8 w-8 px-0"
                    onClick={() => setShowToken((value) => !value)}
                    aria-label={showToken ? t('settings.mcpHideToken') : t('settings.mcpShowToken')}
                    title={showToken ? t('settings.mcpHideToken') : t('settings.mcpShowToken')}
                  >
                    {showToken ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    className="h-8 w-8 px-0"
                    onClick={() => void navigator.clipboard?.writeText(mcpToken)}
                    aria-label={t('settings.copy')}
                    title={t('settings.copy')}
                  >
                    <Copy className="h-4 w-4" />
                  </Button>
                </div>
              </div>
              <p className="text-xs text-muted-foreground">{t('settings.mcpTokenHint')}</p>
            </>
          ) : (
            <p className="text-xs text-muted-foreground">{t('settings.mcpTokenDisabled')}</p>
          )}
        </div>
        <div className="space-y-2">
          <label className="block text-sm font-medium">{t('settings.mcpConfigMethod')}</label>
          <p className="text-xs text-muted-foreground">{t('settings.mcpConfigHint')}</p>
          <div className="relative">
            <pre className="max-h-48 overflow-auto rounded-md bg-muted p-3 pr-12 text-xs text-muted-foreground">{mcpConfigSnippet}</pre>
            <Button
              type="button"
              variant="ghost"
              className="absolute right-1 top-1 h-8 w-8 px-0"
              onClick={() => void navigator.clipboard?.writeText(mcpConfigSnippet)}
              aria-label={t('settings.copy')}
              title={t('settings.copy')}
            >
              <Copy className="h-4 w-4" />
            </Button>
          </div>
        </div>
      </div>
      </div>
    </Dialog>
  )
}
