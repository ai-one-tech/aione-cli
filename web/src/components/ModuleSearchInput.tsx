import Search from 'lucide-react/dist/esm/icons/search'
import X from 'lucide-react/dist/esm/icons/x'
import { Button } from './ui/button'
import { Input } from './ui/input'
import { useI18n } from '../i18n'

export function ModuleSearchInput({
  id,
  value,
  placeholder,
  onChange,
  onClear,
}: {
  id: string
  value: string
  placeholder: string
  onChange: (value: string) => void
  onClear: () => void
}) {
  const { t } = useI18n()

  return (
    <div className="relative w-full sm:max-w-xl">
      <label htmlFor={id} className="sr-only">
        {t('common.search')}
      </label>
      <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
      <Input
        id={id}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        placeholder={placeholder}
        className="h-9 pl-9 pr-9 text-xs"
      />
      {value && (
        <Button
          type="button"
          variant="ghost"
          className="absolute right-1 top-1/2 h-6 w-6 -translate-y-1/2 px-0 text-muted-foreground hover:text-foreground"
          onClick={onClear}
          aria-label={t('app.clearSearch')}
          title={t('app.clearSearch')}
        >
          <X className="h-4 w-4" />
        </Button>
      )}
    </div>
  )
}
