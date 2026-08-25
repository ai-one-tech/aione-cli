import type React from 'react'
import { useQuery } from '@tanstack/react-query'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { Textarea } from '../../components/ui/textarea'
import { getPlatformInfo, listCredentials } from '../../lib/api'
import type { ActionDefinition, ActionFormState } from '../../types'
import { useI18n } from '../../i18n'

export function ActionFormDialog({
  editingAction,
  form,
  error,
  isSaving,
  onClose,
  onSubmit,
  onFormChange,
}: {
  editingAction: ActionDefinition | null
  form: ActionFormState
  error: string | null
  isSaving: boolean
  onClose: () => void
  onSubmit: (event: React.FormEvent) => void
  onFormChange: (form: ActionFormState) => void
}) {
  const { t } = useI18n()
  const platformQuery = useQuery({
    queryKey: ['platform-info'],
    queryFn: ({ signal }) => getPlatformInfo(signal),
  })
  const credentialsQuery = useQuery({
    queryKey: ['credentials'],
    queryFn: ({ signal }) => listCredentials(signal),
  })
  const platform = platformQuery.data
  const isUnixLike =
    platform?.platform === 'linux' ||
    platform?.platform === 'macos' ||
    platform?.platform === 'unix'
  const notRoot = isUnixLike && platform?.runtime_uid !== 0
  const showUserSection = isUnixLike
  return (
    <Dialog open={editingAction !== null} title={editingAction?.id ? t('action.edit') : t('action.add')} onClose={onClose}>
      <form className="space-y-4" onSubmit={onSubmit}>
        {error && <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{error}</div>}
        <div className="grid gap-3 md:grid-cols-2">
          <label className="space-y-1 text-sm text-muted-foreground">
            <span>{t('action.name')}</span>
            <Input value={form.name} onChange={(event) => onFormChange({ ...form, name: event.target.value })} required />
          </label>
          <label className="space-y-1 text-sm text-muted-foreground">
            <span>{t('action.group')}</span>
            <Input value={form.group} onChange={(event) => onFormChange({ ...form, group: event.target.value })} />
          </label>
        </div>
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>{t('action.workingDirectory')}</span>
          <Input value={form.cwd} onChange={(event) => onFormChange({ ...form, cwd: event.target.value })} placeholder="/path/to/project" />
        </label>
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>{t('action.environmentVariables')}</span>
          <Textarea value={form.envText} onChange={(event) => onFormChange({ ...form, envText: event.target.value })} placeholder={'KEY=value\nPORT=3000'} />
        </label>
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>{t('action.environmentFile')}</span>
          <Input value={form.envFile} onChange={(event) => onFormChange({ ...form, envFile: event.target.value })} placeholder=".env.local" />
        </label>
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>{t('action.operationType')}</span>
          <Input value="shell" disabled />
        </label>
        <label className="space-y-1 text-sm text-muted-foreground">
          <span>{t('action.shellCommand')}</span>
          <Textarea value={form.command} onChange={(event) => onFormChange({ ...form, command: event.target.value })} required />
        </label>
        {showUserSection && (
          <div className="space-y-1">
            {notRoot && platform && (
              <div className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-sm text-destructive">
                {t('actionForm.userCredentialNotRoot', { uid: platform.runtime_uid })}
              </div>
            )}
            <label className="block text-sm text-muted-foreground">
              <span>{t('actionForm.userCredential')}</span>
              <select
                className="mt-1 flex h-10 w-full rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground ring-offset-background focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 disabled:cursor-not-allowed disabled:opacity-60"
                value={form.userCredentialId}
                onChange={(event) => onFormChange({ ...form, userCredentialId: event.target.value })}
                disabled={notRoot}
              >
                <option value="">{t('actionForm.userCredentialDefault')}</option>
                {(credentialsQuery.data?.credentials ?? []).map((cred) => (
                  <option key={cred.id} value={cred.id}>
                    {cred.display_name || cred.username}
                  </option>
                ))}
              </select>
            </label>
            <p className="text-xs text-muted-foreground">{t('actionForm.userCredentialHint')}</p>
          </div>
        )}
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button type="submit" disabled={isSaving}>
            {t('common.save')}
          </Button>
        </div>
      </form>
    </Dialog>
  )
}
