// web/src/features/agent-provider/DeleteProviderDialog.tsx
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import type { Provider } from './types'
import { useI18n } from '../../i18n'

/**
 * 删除提供商的二次确认弹窗。与 web/src/features/pm2/DeletePm2Dialog.tsx
 * 等保持同一种形态：受控显隐 (open 由 target !== null 派生)、仅两个按钮
 * (取消 / 删除, 红色 destructive)、支持 isDeleting 期间禁用提交按钮 + 错误
 * 提示条。
 *
 * 这里不附加"该 provider 下还有启用模型"这种级联风险提示 —— 用户后续如
 * 想做这类提示，加在 onConfirm 之前发起一个 model-count 查询即可，比
 * 在此组件里耦合业务查询更干净。
 */
export function DeleteProviderDialog({
  provider,
  error,
  isDeleting,
  onClose,
  onConfirm,
}: {
  provider: Provider | null
  error: string | null
  isDeleting: boolean
  onClose: () => void
  onConfirm: (provider: Provider) => void
}) {
  const { t } = useI18n()
  // 官方 provider 现在也是可删的 DB 行 —— 不再 early return null.
  // 删除会被 FK 约束挡住 (有 binding / model 引用时), 错误回填到 error 条.
  return (
    <Dialog open={provider !== null} title={t('agentProvider.providers.deleteTitle')} onClose={onClose}>
      <div className="space-y-4">
        {error && (
          <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">
            {error}
          </div>
        )}
        <div className="space-y-2 text-xs text-muted-foreground">
          <p>{t('agentProvider.providers.deleteConfirm', { name: provider?.name ?? '' })}</p>
          <p className="text-xs text-muted-foreground">{t('agentProvider.providers.deleteHint')}</p>
        </div>
        <div className="flex justify-end gap-2">
          <Button className="h-8 px-2.5 text-xs" type="button" variant="ghost" onClick={onClose} disabled={isDeleting}>
            {t('agentProvider.common.cancel')}
          </Button>
          <Button className="h-8 px-2.5 text-xs"
            type="button"
            variant="destructive"
            disabled={isDeleting || !provider}
            onClick={() => {
              if (provider) onConfirm(provider)
            }}
          >
            {t('agentProvider.common.delete')}
          </Button>
        </div>
      </div>
    </Dialog>
  )
}
