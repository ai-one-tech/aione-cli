// web/src/features/agent-provider/hooks/useBackups.ts
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { agentProviderApi } from '../api'
import { agentKeys } from './useAgents'
import type { Backup, BackupPage } from '../types'

export const backupKeys = {
  list: (agentId: string, role: string | undefined, limit: number, offset: number) =>
    ['agent-provider', 'backups', agentId, role ?? '*', limit, offset] as const,
  /** "全部 agent" 视图的列表键 —— 不绑定具体 agent_id, 一并缓存. */
  all: (role: string | undefined, limit: number, offset: number) =>
    ['agent-provider', 'backups', 'all', role ?? '*', limit, offset] as const,
}

export interface UseBackupsParams {
  role?: string
  limit: number
  offset: number
}

export function useBackups(agentId: string | null, params: UseBackupsParams) {
  const { role, limit, offset } = params
  return useQuery({
    queryKey: agentId
      ? backupKeys.list(agentId, role, limit, offset)
      : backupKeys.all(role, limit, offset),
    // 类型故意标成 `BackupPage | Backup[]` —— 兼容未重启的旧后端
    // (会返回裸数组), select 兜底统一成 BackupPage.
    queryFn: () =>
      agentProviderApi.listBackups(agentId, { role, limit, offset }) as unknown as
        | BackupPage
        | Backup[],
    // 翻页时保留旧数据 —— 后端响应回来前显示上一页内容, 避免列表闪烁空白.
    placeholderData: (prev) => prev,
    // 兜底兼容老后端 (返回裸 `Backup[]`, 没有 `items` / `total` 包装):
    // 命中数组时包装成 `BackupPage`, total = items.length (有可能是全量
    // 而非本页, 但至少不会让页面静默空白). 同时打 warn 提醒运维部署新版.
    select: (raw): BackupPage => {
      if (raw && Array.isArray(raw)) {
        if (typeof console !== 'undefined') {
          console.warn(
            '[useBackups] backend returned a raw Backup[] — expected { items, total }. ' +
              'Did you restart the Rust service after the pagination update?',
          )
        }
        return { items: raw, total: raw.length }
      }
      return raw
    },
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
      // 注意: limit/offset 在 queryKey 里, 翻页状态的缓存都会被失效.
      void qc.invalidateQueries({ queryKey: ['agent-provider', 'backups'] })
    },
  })
}
