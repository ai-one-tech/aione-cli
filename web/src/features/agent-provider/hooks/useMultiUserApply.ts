// web/src/features/agent-provider/hooks/useMultiUserApply.ts
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { agentProviderApi } from '../api'
import { agentKeys } from './useAgents'
import type { MultiApplyRequest, MultiApplyResult } from '../types'

/**
 * Multi-user apply: render once, write the rendered config to each
 * (username, role) target. The Rust handler upserts the canonical binding
 * row, the per-role `ap_agent_configs` row, and one backup row per
 * (user, role) — so on success we invalidate:
 *   - the binding query (canonical row changed),
 *   - the configs query (per-role content may have changed),
 *   - the backups query (new "switch" rows landed),
 * so the AgentsPanel editor, BackupsPanel history, and any binding
 * indicator all refresh in one tick.
 */
export function useMultiUserApply(agentId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (req: MultiApplyRequest) =>
      agentProviderApi.multiUserApply(agentId, req),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: agentKeys.binding(agentId) })
      void qc.invalidateQueries({ queryKey: agentKeys.configs(agentId) })
      void qc.invalidateQueries({ queryKey: ['agent-provider', 'backups'] })
      // 新 apply 可能产生新的 (agent, user) 备份, 用户 dropdown 同步失效.
      void qc.invalidateQueries({ queryKey: ['agent-provider', 'backup-users'] })
    },
  })
}

export type MultiUserApplyResult = MultiApplyResult
