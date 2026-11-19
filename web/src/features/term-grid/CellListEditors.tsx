import Plus from 'lucide-react/dist/esm/icons/plus'
import X from 'lucide-react/dist/esm/icons/x'
import { Button } from '../../components/ui/button'
import { DirectoryField } from '../../components/DirectoryField'
import { Input } from '../../components/ui/input'
import { useI18n } from '../../i18n'
import { nextRowId, pickerStart, toStoredCwd, type EnvRow } from './cellForm'

/** 环境变量键值对增删列表。 */
export function EnvEditor({ rows, onChange }: { rows: EnvRow[]; onChange: (rows: EnvRow[]) => void }) {
  const { t } = useI18n()
  return (
    <div className="space-y-2">
      {rows.map((row) => (
        <div key={row.id} className="flex items-center gap-2">
          <Input
            className="h-8 w-2/5 font-mono text-xs"
            value={row.key}
            placeholder="KEY"
            onChange={(event) => onChange(rows.map((r) => (r.id === row.id ? { ...r, key: event.target.value } : r)))}
          />
          <span className="text-muted-foreground">=</span>
          <Input
            className="h-8 flex-1 font-mono text-xs"
            value={row.value}
            placeholder="value"
            onChange={(event) => onChange(rows.map((r) => (r.id === row.id ? { ...r, value: event.target.value } : r)))}
          />
          <Button
            type="button"
            variant="ghost"
            className="h-7 w-7 shrink-0 px-0"
            aria-label={t('termGrid.cell.removeRow')}
            onClick={() => onChange(rows.filter((r) => r.id !== row.id))}
          >
            <X className="h-3.5 w-3.5" />
          </Button>
        </div>
      ))}
      <Button
        type="button"
        variant="outline"
        className="h-7 px-2 text-xs"
        onClick={() => onChange([...rows, { id: nextRowId(), key: '', value: '' }])}
      >
        <Plus className="h-3.5 w-3.5" />
        {t('termGrid.cell.addEnv')}
      </Button>
    </div>
  )
}

/** 路径列表增删（env_files）。 */
export function PathListEditor({
  projectPath,
  items,
  onChange,
}: {
  projectPath: string
  items: string[]
  onChange: (items: string[]) => void
}) {
  const { t } = useI18n()
  return (
    <div className="space-y-2">
      {items.map((item, index) => (
        // 列表项本身没有稳定 id，按下标做 key；编辑时只替换同一下标的值。
        <div key={index} className="flex items-start gap-2">
          <div className="min-w-0 flex-1">
            <DirectoryField
              mode="file"
              compact
              value={item}
              placeholder=".env"
              onChange={(value) => onChange(items.map((current, i) => (i === index ? value : current)))}
              resolveStart={(value) => pickerStart(value, projectPath)}
              toValue={(picked) => toStoredCwd(picked, projectPath)}
            />
          </div>
          <Button
            type="button"
            variant="ghost"
            className="h-9 w-7 shrink-0 px-0"
            aria-label={t('termGrid.cell.removeRow')}
            onClick={() => onChange(items.filter((_, i) => i !== index))}
          >
            <X className="h-3.5 w-3.5" />
          </Button>
        </div>
      ))}
      <Button type="button" variant="outline" className="h-7 px-2 text-xs" onClick={() => onChange([...items, ''])}>
        <Plus className="h-3.5 w-3.5" />
        {t('termGrid.cell.addEnvFile')}
      </Button>
    </div>
  )
}
