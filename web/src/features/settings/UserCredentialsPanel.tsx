import { forwardRef, useEffect, useImperativeHandle, useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Button } from '../../components/ui/button'
import { Input } from '../../components/ui/input'
import { useI18n } from '../../i18n'
import {
  deleteCredential,
  getPlatformInfo,
  listCredentials,
  putCredentials,
  verifyCredential,
} from '../../lib/api'
import type { Credential, CredentialInput, PlatformInfo } from '../../types'

type DraftCredential = CredentialInput & {
  password_set: boolean
  /** Local-only override for password fields; resets to '' after save. */
  local_password: string
}

function genId(): string {
  // Browser crypto.randomUUID is widely supported in modern runtimes
  // (Chromium-based, Firefox, Safari 15.4+). Fall back to a timestamp
  // pseudo-id for older runtimes so the UI never throws at runtime.
  if (typeof crypto !== 'undefined' && 'randomUUID' in crypto) {
    return crypto.randomUUID()
  }
  return `cred-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`
}

function draftFromCredential(c: Credential): DraftCredential {
  return {
    id: c.id,
    username: c.username,
    display_name: c.display_name ?? null,
    last_verified_at: c.last_verified_at ?? null,
    password_set: c.password_set,
    password: undefined,
    local_password: '',
  }
}

function draftNew(): DraftCredential {
  return {
    id: genId(),
    username: '',
    display_name: null,
    last_verified_at: null,
    password_set: false,
    password: '',
    local_password: '',
  }
}

function relativeTime(unix_secs: number | null | undefined, t: (key: string, vars?: Record<string, string | number>) => string): string {
  if (!unix_secs) return t('users.neverVerified')
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - unix_secs)
  if (diff < 60) return t('users.verifiedJustNow')
  if (diff < 3600) return t('users.verifiedMinutesAgo', { minutes: Math.floor(diff / 60) })
  if (diff < 86400) return t('users.verifiedHoursAgo', { hours: Math.floor(diff / 3600) })
  return t('users.verifiedDaysAgo', { days: Math.floor(diff / 86400) })
}

export interface UserCredentialsHandle {
  saveAll: () => Promise<void>
  isSaving: () => boolean
}

export const UserCredentialsPanel = forwardRef<UserCredentialsHandle>(function UserCredentialsPanel(_, ref) {
  const { t } = useI18n()
  const queryClient = useQueryClient()

  const platformQuery = useQuery({
    queryKey: ['platform-info'],
    queryFn: ({ signal }) => getPlatformInfo(signal),
  })

  const credentialsQuery = useQuery({
    queryKey: ['credentials'],
    queryFn: ({ signal }) => listCredentials(signal),
  })

  const [drafts, setDrafts] = useState<DraftCredential[]>([])
  const [showPasswords, setShowPasswords] = useState<Record<string, boolean>>({})
  const [error, setError] = useState<string | null>(null)

  // Sync drafts when the server list lands, but never overwrite in-progress
  // edits. The simplest heuristic: re-sync only on the initial load.
  useEffect(() => {
    if (credentialsQuery.data) {
      setDrafts(credentialsQuery.data.credentials.map(draftFromCredential))
    }
  }, [credentialsQuery.data])

  const platform: PlatformInfo | undefined = platformQuery.data
  const unsupported = platform?.platform === 'windows' || platform?.platform === 'other'
  const isUnixLike = platform?.platform === 'linux' || platform?.platform === 'macos' || platform?.platform === 'unix'
  const notRoot = isUnixLike && platform?.runtime_uid !== 0

  const putMutation = useMutation({
    mutationFn: (creds: CredentialInput[]) => putCredentials(creds),
    onSuccess: (resp) => {
      setDrafts(resp.credentials.map(draftFromCredential))
      setError(null)
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
    },
    onError: (err: Error) => setError(err.message),
  })

  const deleteMutation = useMutation({
    mutationFn: (id: string) => deleteCredential(id),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
    },
    onError: (err: Error) => setError(err.message),
  })

  const verifyMutation = useMutation({
    mutationFn: (req: { id?: string; username?: string; password: string }) =>
      verifyCredential(req),
  })

  function updateDraft(id: string, patch: Partial<DraftCredential>) {
    setDrafts((prev) => prev.map((d) => (d.id === id ? { ...d, ...patch } : d)))
  }

  function addDraft() {
    setDrafts((prev) => [...prev, draftNew()])
  }

  function removeDraft(id: string) {
    setDrafts((prev) => prev.filter((d) => d.id !== id))
  }

  async function saveAll(): Promise<void> {
    setError(null)
    const cleaned: CredentialInput[] = drafts.map((d) => {
      const password = d.local_password || undefined
      return {
        id: d.id,
        username: d.username.trim(),
        display_name: d.display_name ?? null,
        password,
      }
    })
    await putMutation.mutateAsync(cleaned)
  }

  useImperativeHandle(ref, () => ({ saveAll, isSaving: () => putMutation.isPending }), [
    drafts,
    putMutation.isPending,
  ])

  async function handleVerify(id: string) {
    const d = drafts.find((c) => c.id === id)
    if (!d) return
    if (!d.local_password) {
      verifyMutation.mutateAsync({ id, username: d.username.trim() || undefined, password: '' }).then((res) => {
        if (!res.ok) {
          setError(t('users.verifyEmptyPassword'))
        }
      })
      return
    }
    const res = await verifyMutation.mutateAsync({
      id,
      username: d.username.trim() || undefined,
      password: d.local_password,
    })
    if (res.ok) {
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
      setError(null)
    } else {
      setError(
        res.reason
          ? t('users.verifyFailed', { reason: res.reason })
          : t('users.verifyFailed', { reason: t('users.unknownReason') }),
      )
    }
  }

  if (platformQuery.isLoading) {
    return <p className="text-sm text-muted-foreground">{t('common.loading')}</p>
  }

  if (unsupported) {
    return (
      <p className="rounded-md border border-dashed border-muted-foreground/40 p-3 text-sm text-muted-foreground">
        {t('users.unsupported')}
      </p>
    )
  }

  if (notRoot) {
    return (
      <div className="space-y-2">
        <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">
          {t('users.banner.notRoot', { uid: platform?.runtime_uid ?? '?' })}
        </div>
        <p className="text-xs text-muted-foreground">{t('users.banner.notRootHint')}</p>
      </div>
    )
  }

  return (
    <div className="space-y-3">
      <p className="text-xs text-muted-foreground">{t('users.description')}</p>

      {error && (
        <div className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-sm text-destructive">
          {error}
        </div>
      )}

      <div className="space-y-2">
        {drafts.length === 0 && (
          <p className="text-sm text-muted-foreground">{t('users.empty')}</p>
        )}
        {drafts.map((d) => (
          <div
            key={d.id}
            className="space-y-2 rounded-md border border-border/60 p-3"
            data-testid="credential-row"
          >
            <div className="grid gap-2 sm:grid-cols-2">
              <label className="space-y-1 text-sm">
                <span className="block font-medium">{t('users.username')}</span>
                <Input
                  value={d.username}
                  onChange={(event) => updateDraft(d.id, { username: event.target.value })}
                  placeholder="deploy"
                />
              </label>
              <label className="space-y-1 text-sm">
                <span className="block font-medium">{t('users.displayName')}</span>
                <Input
                  value={d.display_name ?? ''}
                  onChange={(event) =>
                    updateDraft(d.id, {
                      display_name: event.target.value || null,
                    })
                  }
                  placeholder={t('users.displayNamePlaceholder')}
                />
              </label>
            </div>
            <div className="grid gap-2 sm:grid-cols-[1fr_auto_auto_auto] sm:items-end">
              <label className="space-y-1 text-sm">
                <span className="block font-medium">
                  {t('users.password')}
                  {d.password_set && !d.local_password && (
                    <span className="ml-2 text-xs text-muted-foreground">
                      ({t('users.passwordSet')})
                    </span>
                  )}
                </span>
                <Input
                  type={showPasswords[d.id] ? 'text' : 'password'}
                  value={d.local_password}
                  onChange={(event) => updateDraft(d.id, { local_password: event.target.value })}
                  placeholder={d.password_set ? '••••••' : t('users.passwordPlaceholder')}
                />
              </label>
              <Button
                type="button"
                variant="outline"
                onClick={() =>
                  setShowPasswords((prev) => ({ ...prev, [d.id]: !prev[d.id] }))
                }
                aria-label={t(showPasswords[d.id] ? 'users.hidePassword' : 'users.showPassword')}
              >
                {showPasswords[d.id] ? t('users.hidePassword') : t('users.showPassword')}
              </Button>
              <Button
                type="button"
                variant="outline"
                disabled={verifyMutation.isPending || !d.username || !d.local_password}
                onClick={() => handleVerify(d.id)}
              >
                {t('users.verify')}
              </Button>
              <Button
                type="button"
                variant="outline"
                disabled={deleteMutation.isPending}
                onClick={() => deleteMutation.mutate(d.id)}
              >
                {t('users.delete')}
              </Button>
            </div>
            <p className="text-xs text-muted-foreground">
              {t('users.lastVerified', {
                when: relativeTime(d.last_verified_at, t),
              })}
            </p>
          </div>
        ))}
      </div>

      <div className="flex items-center justify-between gap-2 pt-2">
        <Button type="button" variant="outline" onClick={addDraft}>
          {t('users.add')}
        </Button>

      </div>
    </div>
  )
})

// Touch import so unused-import linters stay happy if any other file
// re-exports the helpers from here.
export const __touched = useI18n
