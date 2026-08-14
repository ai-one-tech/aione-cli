import { Badge } from '../../components/ui/badge'
import { Dialog } from '../../components/ui/dialog'
import { probeLevelTone } from '../../lib/probe'
import type { ProbeEvent } from '../../types'
import { useI18n } from '../../i18n'

export function ProbeEventDetailDialog({ event, onClose }: { event: ProbeEvent | null; onClose: () => void }) {
  const { language, t } = useI18n()

  return (
    <Dialog open={event !== null} title={t('probe.detailTitle')} onClose={onClose} className="max-w-3xl">
      {event && (
        <div className="space-y-4">
          <div className="flex flex-wrap items-center gap-2">
            <Badge>{event.type}</Badge>
            {event.level && <Badge tone={probeLevelTone(event.level)}>{event.level}</Badge>}
            {event.source && <Badge tone="default">{event.source}</Badge>}
            <span className="text-xs text-muted-foreground">{new Date(event.created_at).toLocaleString(language)}</span>
          </div>
          <dl className="grid gap-2 text-sm sm:grid-cols-2">
            <div>
              <dt className="text-xs text-muted-foreground">{t('probe.appId')}</dt>
              <dd className="break-all font-mono text-xs">{event.app_id}</dd>
            </div>
            <div>
              <dt className="text-xs text-muted-foreground">{t('probe.sessionId')}</dt>
              <dd className="break-all font-mono text-xs">{event.session_id}</dd>
            </div>
            {event.location && (
              <div className="sm:col-span-2">
                <dt className="text-xs text-muted-foreground">{t('probe.location')}</dt>
                <dd className="break-all font-mono text-xs">{event.location}</dd>
              </div>
            )}
          </dl>
          <div className="space-y-1">
            <p className="text-xs text-muted-foreground">{t('probe.message')}</p>
            <p className="whitespace-pre-wrap rounded-md border bg-muted px-3 py-2 text-sm">{event.message || t('probe.noMessage')}</p>
          </div>
          <div className="space-y-1">
            <p className="text-xs text-muted-foreground">{t('probe.payload')}</p>
            <pre className="max-h-72 overflow-auto whitespace-pre-wrap rounded-md border border-border bg-slate-950 p-3 font-mono text-xs text-slate-300">
              {JSON.stringify(event.payload, null, 2)}
            </pre>
          </div>
        </div>
      )}
    </Dialog>
  )
}
