import { useCallback, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { useI18n } from '../../i18n'
import { pushToast } from '../../lib/toast'
import { runGitOp } from './api'
import type { GitRepo, GitWriteOp, GitWriteRequest } from './types'

const ERROR_TOAST_TTL_MS = 12_000

/**
 * 封装 git 写操作的确认流程：push 二次确认；
 * 失败时把 git 的原始 stderr 原样展示（toast + 返回给调用方）。
 */
export function useGitOps(repo: GitRepo | null) {
  const { t } = useI18n()
  const queryClient = useQueryClient()
  const [error, setError] = useState<string | null>(null)

  const run = useCallback(
    async (op: GitWriteOp, body: GitWriteRequest = {}): Promise<boolean> => {
      if (!repo) return false
      setError(null)

      if (op === 'push' && !window.confirm(t('git.confirmPush', { branch: repo.branch ?? '', upstream: repo.upstream ?? t('git.noUpstream') }))) {
        return false
      }
      try {
        await runGitOp(repo.id, op, body)
        // 写操作作为 action run 进入了日志流，刷新 run 列表即可看到。
        void queryClient.invalidateQueries({ queryKey: ['action-runs'] })
        pushToast('success', t('git.opSuccess', { op: t(`git.op.${op}`) }))
        return true
      } catch (err) {
        const message = err instanceof Error ? err.message : String(err)
        setError(message)
        pushToast('error', message, ERROR_TOAST_TTL_MS)
        return false
      }
    },
    [repo, queryClient, t],
  )

  return { run, error, clearError: () => setError(null) }
}
