// web/src/features/agent-provider/hooks/useBackups.ts
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { agentProviderApi } from '../api'
import { agentKeys } from './useAgents'

export const backupKeys = {
  list: (agentId: string, role?: string) =>
    ['agent-provider', 'backups', agentId, role ?? '*'] as const,
  /** "全部 agent" 视图的列表键 —— 不绑定具体 agent_id, 一并缓存. */
  all: (role?: string) =>
    ['agent-provider', 'backups', 'all', role ?? '*'] as const,
}

export function useBackups(agentId: string | null, role?: string) {
  return useQuery({
    queryKey: agentId
      ? backupKeys.list(agentId, role)
      : backupKeys.all(role),
    queryFn: () => agentProviderApi.listBackups(agentId, role),
  })
}

/** 恢复一个备份. 因为在 "全部 agent" 视图里点恢复时 caller 已经知道这条
 *  备份属于哪个 agent, 我们把 agentId 作为变量传进来, 成功时按具体 agent
 *  失效 configs, 而不是按一个固定值失效 (那样会漏失效/误失效). */
export function useRestoreBackup() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (vars: { id: string; agentId: string }) =>
      agentProviderApi.restoreBackup(vars.id),
    onSuccess: (_data, vars) => {
      // Restore 写入一条新的 AgentConfig 行 —— 刷新该 agent 的 configs 列
      // 表, AgentsPanel 编辑器立即看到更新后的内容.
      void qc.invalidateQueries({ queryKey: agentKeys.configs(vars.agentId) })
      // 同时刷新 backups 列表本身, 避免 restore 触发的新 "switch" 快照显示陈旧.
      void qc.invalidateQueries({ queryKey: ['agent-provider', 'backups'] })
    },
  })
}