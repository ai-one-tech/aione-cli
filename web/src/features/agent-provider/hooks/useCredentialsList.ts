// web/src/features/agent-provider/hooks/useCredentialsList.ts
import { useQuery } from '@tanstack/react-query'
import { listCredentials } from '../../../lib/api'
import type { CredentialListResponse } from '../../../types'

/**
 * Shared query hook for `GET /api/settings/users`. Both
 * `UserCredentialsPanel` (settings) and the PR5 install dialog consume
 * the same OS-user roster — keep them on a single cache key so any
 * mutation that touches the credentials list (PUT/DELETE/verify) only
 * needs to invalidate one key.
 */
export const credentialsKeys = {
  all: ['credentials'] as const,
}

export function useCredentialsList(enabled = true) {
  return useQuery<CredentialListResponse>({
    queryKey: credentialsKeys.all,
    queryFn: ({ signal }) => listCredentials(signal),
    enabled,
  })
}
