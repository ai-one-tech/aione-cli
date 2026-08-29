// web/src/features/agent-provider/RenderedPreview.tsx
import { useEffect, useState } from 'react'
import { Textarea } from '../../components/ui/textarea'
import { Checkbox } from '../../components/ui/checkbox'
import { useI18n } from '../../i18n'
import type { RenderedFile } from './types'

interface Props {
  agentId: string
  providerId: string
  defaultModelId: string
  roles: string[]
  onRolesChange: (next: string[]) => void
  files: RenderedFile[]
  loading: boolean
  error: Error | null
}

function inferFormat(path: string): 'json' | 'toml' {
  const lower = path.toLowerCase()
  if (lower.endsWith('.toml')) return 'toml'
  return 'json'
}

export function RenderedPreview({
  providerId,
  defaultModelId,
  roles,
  onRolesChange,
  files,
  loading,
  error,
}: Props) {
  const { t } = useI18n()
  const [activeRole, setActiveRole] = useState<string>('')

  // 默认激活第一个 role
  useEffect(() => {
    if (roles.length === 0) {
      setActiveRole('')
      return
    }
    if (!activeRole || !roles.includes(activeRole)) {
      setActiveRole(roles[0])
    }
  }, [roles, activeRole])

  function toggleRole(role: string, included: boolean) {
    if (included) {
      if (roles.includes(role)) return
      onRolesChange([...roles, role])
    } else {
      onRolesChange(roles.filter((r) => r !== role))
    }
  }

  const activeFile = files.find((f) => f.role === activeRole) ?? files[0] ?? null
  const noInput = !providerId || !defaultModelId

  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between">
        <span className="text-sm font-medium">{t('agentProvider.settings.roles')}</span>
      </div>

      <div className="flex flex-wrap gap-2 border-b pb-2">
        {roles.length === 0 && (
          <p className="text-xs text-muted-foreground">
            {t('agentProvider.settings.preview.empty')}
          </p>
        )}
        {roles.map((role) => {
          const file = files.find((f) => f.role === role)
          const fmt = file ? inferFormat(file.path) : null
          const isActive = activeRole === role
          return (
            <button
              key={role}
              type="button"
              onClick={() => setActiveRole(role)}
              className={`flex items-center gap-2 rounded-t-md px-3 py-1 text-sm ${isActive ? 'bg-muted' : 'hover:bg-muted/50'}`}
            >
              <Checkbox
                checked
                onChange={(e) => {
                  e.stopPropagation()
                  toggleRole(role, e.target.checked)
                }}
                onClick={(e) => e.stopPropagation()}
              />
              <span>{role}</span>
              {fmt ? (
                <span className="text-xs text-muted-foreground">({fmt})</span>
              ) : null}
            </button>
          )
        })}
      </div>

      {loading ? (
        <div className="flex h-40 items-center justify-center rounded-md border bg-muted/30 text-xs text-muted-foreground">
          {t('agentProvider.settings.preview.loading')}
        </div>
      ) : error ? (
        <p className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-sm text-destructive">
          {t('agentProvider.settings.preview.errorTitle')}: {error.message}
        </p>
      ) : noInput ? (
        <p className="text-sm text-muted-foreground">
          {t('agentProvider.settings.preview.empty')}
        </p>
      ) : (
        <>
          <Textarea
            value={activeFile?.content ?? ''}
            readOnly
            rows={14}
            spellCheck={false}
            placeholder={t('agentProvider.settings.preview.noContent')}
            className="font-mono text-xs"
          />
          {activeFile ? (
            <p className="text-xs text-muted-foreground">
              {t('agentProvider.settings.preview.pathTemplate').replace('{path}', activeFile.path)}
            </p>
          ) : null}
        </>
      )}
    </div>
  )
}
