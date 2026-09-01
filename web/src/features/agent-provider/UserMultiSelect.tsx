// web/src/features/agent-provider/UserMultiSelect.tsx
import type { Credential } from '../../types'
import { Checkbox } from '../../components/ui/checkbox'
import { useI18n } from '../../i18n'

interface Props {
  credentials: Credential[]
  selected: string[]
  onChange: (next: string[]) => void
  disabled?: boolean
}

export function UserMultiSelect({ credentials, selected, onChange, disabled }: Props) {
  const { t } = useI18n()

  function toggle(username: string, checked: boolean) {
    if (checked) {
      if (selected.includes(username)) return
      onChange([...selected, username])
    } else {
      onChange(selected.filter((u) => u !== username))
    }
  }

  const allSelected = credentials.length > 0 && selected.length === credentials.length
  function toggleAll() {
    if (allSelected) {
      onChange([])
    } else {
      onChange(credentials.map((c) => c.username))
    }
  }

  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between">
        <span className="text-sm font-medium">{t('agentProvider.settings.users.title')}</span>
        {credentials.length > 0 && (
          <button
            type="button"
            onClick={toggleAll}
            disabled={disabled}
            className="flex items-center gap-2 text-xs text-muted-foreground hover:text-foreground disabled:cursor-not-allowed disabled:opacity-50"
          >
            <Checkbox
              checked={allSelected}
              disabled={disabled}
              onChange={(e) => {
                e.stopPropagation()
                toggleAll()
              }}
            />
            <span>{allSelected ? t('agentProvider.settings.users.deselectAll') : t('agentProvider.settings.users.selectAll')}</span>
          </button>
        )}
      </div>

      {disabled && (
        <p className="rounded-md border border-muted-foreground/40 bg-muted/30 p-2 text-xs text-muted-foreground">
          {t('agentProvider.settings.users.disabledHint')}
        </p>
      )}

      {credentials.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t('agentProvider.settings.users.empty')}</p>
      ) : (
        // 一行 4 列；窄屏自动退化为 2 列避免挤. 子项内部 truncate 防止长用户名撑破列宽.
        <div className="grid grid-cols-2 gap-2 md:grid-cols-4">
          {credentials.map((c) => {
            const checked = selected.includes(c.username)
            const showSubline = !c.display_name && !!c.last_verified_at
            return (
              <label
                key={c.id}
                className="flex cursor-pointer items-center gap-2 rounded-md border border-border/60 px-2 py-1.5 text-sm hover:bg-muted/40"
              >
                <Checkbox
                  checked={checked}
                  disabled={disabled}
                  onChange={(e) => toggle(c.username, e.target.checked)}
                />
                <span className="min-w-0 flex-1 truncate" title={c.username}>
                  <span className="font-medium">{c.username}</span>
                  {c.display_name ? (
                    <span className="ml-2 truncate text-xs text-muted-foreground">
                      {c.display_name}
                    </span>
                  ) : null}
                </span>
                {showSubline ? (
                  <span
                    className="shrink-0 truncate text-xs text-muted-foreground"
                    title={c.last_verified_at != null ? String(c.last_verified_at) : undefined}
                  >
                    {c.last_verified_at}
                  </span>
                ) : null}
              </label>
            )
          })}
        </div>
      )}
    </div>
  )
}
