import { useState, type FormEvent } from 'react'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { cn } from '../../lib/utils'
import { useI18n, type Language } from '../../i18n'
import { UserCredentialsPanel, type UserCredentialsHandle } from './UserCredentialsPanel'

type SettingsTab = 'general' | 'tunnel' | 'credentials'

export function SettingsDialog({
  open,
  terminalLogLines,
  probeRetentionDays,
  runsRetentionDays,
  language,
  error,
  isSaving,
  onClose,
  onSubmit,
  onTerminalLogLinesChange,
  // 以下 props 暂不解构：对应表单项已从弹窗隐藏，但类型签名与调用方传参
  // 全部保留，需要时把表单项恢复回来即可。
  // terminalLogBytesPerLine / terminalLogBytesPerRun / terminalLogListLines
  // pm2PollIntervalSecs / termGridPollIntervalSecs / autoStartDelaySecs
  // 及各自的 onChange 回调
  onProbeRetentionDaysChange,
  onRunsRetentionDaysChange,
  ltHost,
  onLtHostChange,
  ltDomainSuffix,
  onLtDomainSuffixChange,
  portProbeIntervalSecs,
  onPortProbeIntervalSecsChange,
  onLanguageChange,
  credentialsRef,
  onBeforeSubmit,
  credentialsBusy = false,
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
  autoStartDelaySecs: string
  onAutoStartDelaySecsChange: (value: string) => void
  ltHost: string
  onLtHostChange: (value: string) => void
  ltDomainSuffix: string
  onLtDomainSuffixChange: (value: string) => void
  portProbeIntervalSecs: string
  onPortProbeIntervalSecsChange: (value: string) => void
  onLanguageChange: (value: Language) => void
  credentialsRef?: (handle: UserCredentialsHandle | null) => void
  onBeforeSubmit?: () => Promise<boolean>
  credentialsBusy?: boolean
}) {
  const { t } = useI18n()
  const [activeTab, setActiveTab] = useState<SettingsTab>('general')
  // 只校验仍在弹窗中展示的字段；已隐藏的字段由 App.tsx 维护原值，
  // 用户无法编辑，不参与提交按钮的可用性判断。
  const canSubmit =
    !isSaving &&
    !credentialsBusy &&
    !!terminalLogLines &&
    !!probeRetentionDays &&
    !!runsRetentionDays &&
    !!portProbeIntervalSecs

  const tabs: { id: SettingsTab; label: string }[] = [
    { id: 'general', label: t('settings.tabGeneral') },
    { id: 'tunnel', label: t('settings.tabTunnel') },
    { id: 'credentials', label: t('settings.tabCredentials') },
  ]

  return (
    <Dialog
      open={open}
      title={t('common.settings')}
      onClose={onClose}
      className="max-w-3xl h-[560px]"
      bodyClassName="flex min-h-0 gap-0 p-0 overflow-hidden"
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
            {isSaving || credentialsBusy ? t('common.saving') : t('common.save')}
          </Button>
        </>
      }
    >
      {/* 左侧选项卡导航 */}
      <nav className="flex w-44 flex-none flex-col gap-1 overflow-auto border-r bg-muted/30 p-2">
        {tabs.map((tab) => (
          <button
            key={tab.id}
            type="button"
            onClick={() => setActiveTab(tab.id)}
            className={cn(
              'rounded-md px-3 py-2 text-left text-sm font-medium transition-colors',
              activeTab === tab.id
                ? 'bg-primary text-primary-foreground'
                : 'text-foreground hover:bg-muted',
            )}
          >
            {tab.label}
          </button>
        ))}
      </nav>
      {/* 右侧内容区：所有面板保持挂载，仅通过 hidden 切换，
          以保留表单状态、UserCredentialsPanel 的 ref 以及跨选项卡提交能力。*/}
      <form
        id="settings-dialog-form"
        className="min-w-0 flex-1 overflow-auto p-4"
        onSubmit={async (event) => {
          // 必须在任何 await 之前同步阻止默认行为：一旦 handler 在 await 处让出，
          // 浏览器就认为没人取消提交，会走原生表单提交导致整页跳转
          //（in-flight 的 /api/settings/* 请求被 canceled、setLanguage 的
          // localStorage 写入被丢弃，语言看起来"没保存"）。
          event.preventDefault()
          if (onBeforeSubmit) {
            const ok = await onBeforeSubmit()
            if (!ok) return
          }
          onSubmit(event)
        }}
      >
        {/* 通用设置 */}
        <div className="space-y-5" hidden={activeTab !== 'general'}>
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
          {/* 以下字段不再在设置弹窗展示，但 props / state / 提交链路全部保留，
              后续需要时把对应表单项恢复即可：
              - 单条日志字节上限 terminalLogBytesPerLine
              - 单任务日志总字节上限 terminalLogBytesPerRun
              - 列表接口每任务返回行数 terminalLogListLines
              - PM2 外部变化轮询间隔 pm2PollIntervalSecs
              - TermGrid .tg 文件轮询间隔 termGridPollIntervalSecs
              - 自动启动延迟 autoStartDelaySecs */}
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
        </div>
        {/* 动态域名 / 端口探测 */}
        <div className="space-y-4" hidden={activeTab !== 'tunnel'}>
          <div>
            <h3 className="text-sm font-semibold">{t('settings.tunnelSection')}</h3>
            <p className="text-xs text-muted-foreground">{t('settings.tunnelSectionHint')}</p>
          </div>
          <div className="space-y-2">
            <label htmlFor="lt-host" className="block text-sm font-medium">
              {t('settings.ltHost')}
            </label>
            <Input
              id="lt-host"
              value={ltHost}
              onChange={(event) => onLtHostChange(event.target.value)}
              placeholder="http://lt.cloudfame.com"
            />
            <p className="text-xs text-muted-foreground">{t('settings.ltHostHint')}</p>
          </div>
          <div className="space-y-2">
            <label htmlFor="lt-domain-suffix" className="block text-sm font-medium">
              {t('settings.ltDomainSuffix')}
            </label>
            <Input
              id="lt-domain-suffix"
              value={ltDomainSuffix}
              onChange={(event) => onLtDomainSuffixChange(event.target.value)}
              placeholder="lt.cloudfame.com"
            />
            <p className="text-xs text-muted-foreground">{t('settings.ltDomainSuffixHint')}</p>
          </div>
          <div className="space-y-2">
            <label htmlFor="port-probe-interval" className="block text-sm font-medium">
              {t('settings.portProbeInterval')}
            </label>
            <Input
              id="port-probe-interval"
              type="number"
              min={1}
              step={1}
              value={portProbeIntervalSecs}
              onChange={(event) => onPortProbeIntervalSecsChange(event.target.value)}
              required
            />
            <p className="text-xs text-muted-foreground">{t('settings.portProbeIntervalHint')}</p>
          </div>
        </div>
        {/* 用户凭证 */}
        <div className="space-y-2" hidden={activeTab !== 'credentials'}>
          <div>
            <h3 className="text-sm font-semibold">{t('users.title')}</h3>
            <p className="text-xs text-muted-foreground">{t('users.description')}</p>
          </div>
          <UserCredentialsPanel ref={credentialsRef} />
        </div>
        {error && <p className="mt-4 text-sm text-destructive">{error}</p>}
      </form>
    </Dialog>
  )
}