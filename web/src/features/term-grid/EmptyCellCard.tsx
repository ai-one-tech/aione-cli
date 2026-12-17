import Plus from 'lucide-react/dist/esm/icons/plus'
import { Card } from '../../components/ui/card'
import { useI18n } from '../../i18n'

/** 空槽位占位卡：.tg 里尚无命令的 cell。点击打开“新增 cell”对话框。 */
export function EmptyCellCard({
  index,
  groupLabel,
  onAdd,
}: {
  /** 槽位在分组内的下标（从 0 起） */
  index: number
  groupLabel: string
  onAdd: () => void
}) {
  const { t } = useI18n()
  return (
    <Card className="h-[310px] min-w-0 border-dashed bg-transparent p-0 shadow-none">
      <button
        type="button"
        className="flex h-full w-full items-center justify-center gap-2 rounded-lg text-sm text-muted-foreground transition-colors hover:bg-muted/50 hover:text-foreground"
        onClick={onAdd}
      >
        <span className="rounded bg-muted px-1.5 py-0.5 font-mono text-xs">{index + 1}</span>
        <span className="rounded bg-muted px-1.5 py-0.5 text-xs">{groupLabel}</span>
        <span>{t('termGrid.cell.emptySlot')}</span>
        <Plus className="h-4 w-4" />
        <span>{t('termGrid.cell.addCommand')}</span>
      </button>
    </Card>
  )
}
