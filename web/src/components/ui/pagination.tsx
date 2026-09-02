import { useI18n } from '../../i18n'
import { Button } from './button'

/**
 * 通用分页器 —— 给上层"已分页"的数据列表用（备份历史、安装历史等）。
 *
 * 设计要点：
 * - 受控：父组件持有 `page` state（0-indexed），本组件不内部 state。
 * - 边界 disabled：第一页禁用 prev，最后一页禁用 next；不主动 clamp，
 *   让父组件决定越界时的行为（一般是把 page 重置到 0）。
 * - 文案走 i18n：prev / next / pageInfo / rangeInfo。
 * - 居中铺底：父容器通常用 `flex justify-center` 或直接 `w-full` 容纳。
 *
 * 父组件务必同时管 `placeholderData: keepPreviousData`，否则翻页会闪空白。
 */
export interface PaginationProps {
  /** 0-indexed 当前页码 */
  page: number
  /** 每页条数 */
  limit: number
  /** 同条件下总行数 */
  total: number
  /** 跳到第 `page` 页（page 同样 0-indexed） */
  onPageChange: (page: number) => void
  /** 是否正在加载下一页（加载时禁用两个按钮，防止快速连点） */
  loading?: boolean
  /** 自定义容器类名，默认居中 */
  className?: string
}

export function Pagination({
  page,
  limit,
  total,
  onPageChange,
  loading = false,
  className,
}: PaginationProps) {
  const { t } = useI18n()
  // 安全的总页数 —— total <= 0 时直接是 0 页; limit <= 0 不可能（clamp 过）。
  const totalPages = Math.max(0, Math.ceil(total / Math.max(1, limit)))
  const start = total === 0 ? 0 : page * limit + 1
  const end = Math.min(total, (page + 1) * limit)
  const atFirst = page <= 0
  const atLast = page >= totalPages - 1

  // 没有数据时不渲染 —— 空列表由父组件显示 empty 文案更合理，
  // 这里硬塞一个"第 0 页 / 共 0 条"反而显得啰嗦。
  if (total === 0) return null

  return (
    <div
      className={`flex flex-wrap items-center justify-between gap-3 text-xs text-muted-foreground ${className ?? ''}`}
    >
      <span>
        {t('pagination.rangeInfo', {
          start,
          end,
          total,
        })}
      </span>
      <div className="flex items-center gap-2">
        <Button
          type="button"
          variant="outline"
          onClick={() => onPageChange(page - 1)}
          disabled={atFirst || loading}
          aria-label={t('pagination.prev')}
          className="h-7 px-2 text-xs"
        >
          ‹ {t('pagination.prev')}
        </Button>
        <span className="px-1 tabular-nums">
          {t('pagination.pageInfo', { page: page + 1, totalPages })}
        </span>
        <Button
          type="button"
          variant="outline"
          onClick={() => onPageChange(page + 1)}
          disabled={atLast || loading}
          aria-label={t('pagination.next')}
          className="h-7 px-2 text-xs"
        >
          {t('pagination.next')} ›
        </Button>
      </div>
    </div>
  )
}
