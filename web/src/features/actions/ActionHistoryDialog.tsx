import { useState } from 'react'
import ChevronDown from 'lucide-react/dist/esm/icons/chevron-down'
import ChevronUp from 'lucide-react/dist/esm/icons/chevron-up'
import { Badge } from '../../components/ui/badge'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { statusTone } from '../../lib/actions'
import { stripAnsi } from '../../lib/logs'
import type { ActionDefinition, ActionHistoryRecord, ActionRunStatus } from '../../types'
import { statusLabel, useI18n } from '../../i18n'

const collapsedLogLineLimit = 2
const expandedLogLineLimit = 20

function duration(record: ActionHistoryRecord) {
  if (!record.finished_at) return '-'
  const started = new Date(record.started_at).getTime()
  const finished = new Date(record.finished_at).getTime()
  if (!Number.isFinite(started) || !Number.isFinite(finished)) return '-'
  return `${Math.max(0, finished - started)}ms`
}

function stateTone(state: string) {
  return statusTone((['running', 'exited', 'failed', 'stopped'].includes(state) ? state : 'not_run') as ActionRunStatus | 'not_run')
}

function logLines(output: string) {
  const lines = stripAnsi(output).replace(/\r\n/g, '\n').replace(/\r/g, '\n').split('\n')
  if (lines.length > 1 && lines[lines.length - 1] === '') lines.pop()
  return lines
}

function LogPreview({ output, expanded, onToggle }: { output: string; expanded: boolean; onToggle: () => void }) {
  const { t } = useI18n()
  if (!output) {
    return <pre className="overflow-auto whitespace-pre-wrap rounded-md border border-border bg-slate-950 p-3 font-mono text-xs text-slate-300">{t('history.noOutput')}</pre>
  }

  const lines = logLines(output)
  const visibleLimit = expanded ? expandedLogLineLimit : collapsedLogLineLimit
  const visibleLines = lines.slice(-visibleLimit)
  const canExpand = lines.length > collapsedLogLineLimit
  const hiddenCount = Math.max(0, lines.length - visibleLines.length)

  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between gap-3">
        <span className="text-xs text-muted-foreground">
          {hiddenCount > 0
            ? t('history.lastLines', { visible: visibleLines.length, total: lines.length })
            : t('history.lines', { count: lines.length })}
        </span>
        {canExpand && (
          <Button type="button" variant="outline" className="h-8 px-2 text-xs" onClick={onToggle}>
            {expanded ? <ChevronUp className="h-4 w-4" /> : <ChevronDown className="h-4 w-4" />}
            {expanded ? t('common.collapse') : t('common.expand')}
          </Button>
        )}
      </div>
      <pre className="max-h-72 overflow-auto whitespace-pre-wrap rounded-md border border-border bg-slate-950 p-3 font-mono text-xs text-slate-300">{visibleLines.join('\n')}</pre>
    </div>
  )
}

export function ActionHistoryDialog({
  action,
  records,
  isLoading,
  isError,
  onClose,
}: {
  action: ActionDefinition | null
  records: ActionHistoryRecord[]
  isLoading: boolean
  isError: boolean
  onClose: () => void
}) {
  const { language, t } = useI18n()
  const [expandedLogs, setExpandedLogs] = useState<Record<string, boolean>>({})

  return (
    <Dialog open={action !== null} title={action ? t('history.title', { name: action.name }) : t('history.executionHistory')} onClose={onClose} className="max-w-6xl">
      <div className="space-y-3">
        {isLoading && <p className="text-sm text-muted-foreground">{t('history.loading')}</p>}
        {isError && <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{t('history.loadFailed')}</div>}
        {!isLoading && !isError && records.length === 0 && (
          <p className="text-sm text-muted-foreground">{t('history.empty')}</p>
        )}
        {records.map((record) => {
          // 方案 B (PR 4): 后端不再携带 stdout/stderr, 完整日志走
          // /api/action-runs/:id/logs 分页接口. 这里 history 视图只显示
          // 元数据 + tail 片段 (如果后端将来在 record 上提供). 当前没有
          // tail, 因此 output 留空, 不再尝试拼接.
          const output = ""
          return (
            <section key={record.id} className="space-y-3 rounded-md border border-border p-3">
              <div className="flex flex-wrap items-center gap-2">
                <Badge tone={stateTone(record.state)}>{statusLabel(t, record.state)}</Badge>
                <span className="text-xs text-muted-foreground">{t('history.started')}: {new Date(record.started_at).toLocaleString(language)}</span>
                <span className="text-xs text-muted-foreground">{t('history.finished')}: {record.finished_at ? new Date(record.finished_at).toLocaleString(language) : '-'}</span>
                <span className="text-xs text-muted-foreground">{t('history.duration')}: {duration(record)}</span>
                <span className="text-xs text-muted-foreground">{t('history.exit')}: {record.status}</span>
                <span className="text-xs text-muted-foreground">{t('history.group')}: {record.group || '-'}</span>
              </div>
              <div className="rounded-md bg-muted px-3 py-2">
                <p className="break-all font-mono text-xs text-muted-foreground">{record.rendered_command}</p>
                <p className="mt-1 truncate text-xs text-muted-foreground">cwd: {record.cwd || '-'}</p>
              </div>
              <LogPreview
                output={output}
                expanded={Boolean(expandedLogs[record.id])}
                onToggle={() => setExpandedLogs((current) => ({ ...current, [record.id]: !current[record.id] }))}
              />
            </section>
          )
        })}
      </div>
    </Dialog>
  )
}
