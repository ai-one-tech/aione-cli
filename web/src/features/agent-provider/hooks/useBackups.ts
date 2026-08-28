// web/src/features/agent-provider/hooks/useBackups.ts
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { agentProviderApi } from '../api'
import { agentKeys } from './useAgents'

export const backupKeys = {
  list: (agentId: string, role?: string) =>
    ['agent-provider', 'backups', agentId, role ?? '*'] as const,
}

export function useBackups(agentId: string | null, role?: string) {
  return useQuery({
    queryKey: agentId
      ? backupKeys.list(agentId, role)
      : (['agent-provider', 'backups', 'noop'] as const),
    queryFn: () =>
      agentId ? agentProviderApi.listBackups(agentId, role) : Promise.resolve([]),
    enabled: !!agentId,
  })
}

export function useRestoreBackup(agentId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => agentProviderApi.restoreBackup(id),
    onSuccess: () => {
      // Restore writes a new AgentConfig row — refresh the configs list for this
      // agent so the AgentsPanel editor sees the updated content immediately.
      void qc.invalidateQueries({ queryKey: agentKeys.configs(agentId) })
      // Also refresh the backups list itself so a new "switch" snapshot triggered
      // by the restore doesn't render stale.
      void qc.invalidateQueries({ queryKey: ['agent-provider', 'backups'] })
    },
  })
}
