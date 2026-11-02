import { Badge } from '../../components/ui/badge'
import { Card } from '../../components/ui/card'
import { probeLevelTone } from '../../lib/probe'
import type { ProbeEvent } from '../../types'
import { useI18n } from '../../i18n'

export function ProbeEventCard({ event, onOpenDetail }: { event: ProbeEvent; onOpenDetail: (event: ProbeEvent) => void }) {
  const { language, t } = useI18n()

  return (
    <Card
      className="cursor-pointer space-y-2 transition-colors hover:bg-accent/40"
      onClick={() => onOpenDetail(event)}
      role="button"
      tabIndex={0}
      onKeyDown={(keyEvent) => {
        if (keyEvent.key === 'Enter' || keyEvent.key === ' ') onOpenDetail(event)
      }}
    >
      <div className="flex items-start justify-between gap-2">
        <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
          <Badge>{event.type}</Badge>
          {event.level && <Badge tone={probeLevelTone(event.level)}>{event.level}</Badge>}
          <span className="truncate text-xs text-muted-foreground">
            app: {event.app_id} · session: {event.session_id}
            {event.location ? ` · ${event.location}` : ''}
          </span>
        </div>
        <span className="shrink-0 text-xs text-muted-foreground">
          {new Date(event.created_at).toLocaleString(language)}
        </span>
      </div>
      <p className="line-clamp-2 break-words text-xs font-medium">{event.message || t('probe.noMessage')}</p>
    </Card>
  )
}
