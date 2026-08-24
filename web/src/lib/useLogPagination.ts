import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { api } from './api'

/**
 * Hook used by terminal/log surfaces (ActionCard, ActionLogsDialog, etc.)
 * to lazily load older log history when the user scrolls near the top of
 * the container.
 *
 * 方案 B (PR 3): 后端协议切换为 `GET /api/action-runs/:id/logs?offset=N&limit=M`,
 * 直接读 `run_log_chunks` 表, 不再走 `runs.stdout/stderr` 装全文的旧路径.
 * 响应包含 `total_lines` / `has_more` 字段, 前端用 `has_more` 直接判定是否
 * 还有更早历史, 不再用"fetched.length < pageSize"推断.
 *
 * `offset` 语义: 跳过前 N 行. 第一次拉取传 0, 后续每次把 `olderLogs.length`
 * 累加到 cursor. 因为 chunks 子表保证时序, cursor 单调递增不会乱序.
 *
 * Returning values:
 * - `olderLogs`: events fetched beyond the parent's `initialLogs` tail.
 *   Prepend these in front of the parent list to keep chronological order.
 * - `loadingMore` / `error`: spinner / retry affordances.
 * - `hasMore`: 后端响应里的 `has_more` 字段. false 时不再请求下一页.
 * - `attach`: ref callback bound to the scrollable container. It wires up
 *   a passive scroll listener that fires `loadOlder()` whenever the user
 *   scrolls within `topThresholdPx` of the container's top edge.
 *
 * Scroll anchoring: when `olderLogs` grows the visible viewport would
 * jump if the user was reading older history. The hook observes the
 * container's height with `useLayoutEffect` and shifts `scrollTop` by
 * the height delta so the user's reading position is preserved.
 *
 * When the live tail grows (new SSE deltas, live append) the hook does
 * NOT adjust `scrollTop` — that would push the user away from the
 * bottom. Pass `tailGrew` from the parent so the hook can distinguish
 * the two cases.
 *
 * When `runId` changes (e.g. user expanded a different run) the hook
 * resets its internal state so the caller doesn't have to.
 */
export function useLogPagination({
  runId,
  pageSize,
  tailGrew,
  topThresholdPx = 32,
  signal,
  resetKey = 0,
}: {
  runId: string | null | undefined
  pageSize: number
  /**
   * Increments every time the live tail grows (e.g. an SSE delta was
   * merged into the run's logs). Used to distinguish tail growth (where
   * we must preserve `scrollTop`) from older-log prepending (where we
   * must shift `scrollTop` by the height delta).
   */
  tailGrew: number
  topThresholdPx?: number
  signal?: AbortSignal
  /**
   * Bump this whenever the caller wants to forcibly drop every prepended
   * older-log row (e.g. right after a successful `clear-logs` mutation so
   * the UI matches the now-empty `run_log_chunks` table without waiting
   * for a full page reload). The hook reacts identically to a `runId`
   * change — wiping `olderLogs`, the line cursor, the `hasMore` flag, and
   * the scroll anchor baseline — but leaves `runId` alone so React keeps
   * the same component instance mounted.
   */
  resetKey?: number
}) {
  const [olderLogs, setOlderLogs] = useState<LogEvent[]>([])
  const [loadingMore, setLoadingMore] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [hasMore, setHasMore] = useState(true)

  // The `lines` cursor tracks the number of stdout+stderr rows already
  // shown above the live tail. Backend slices everything above this
  // offset, so the cursor monotonically grows as the user scrolls up.
  const [linesCursor, setLinesCursor] = useState(0)
  const loadingRef = useRef(false)
  const containerRef = useRef<HTMLDivElement | null>(null)
  // Stores the scrollHeight observed on the previous render so we can
  // compute the height delta caused by a freshly prepended batch.
  const lastHeightRef = useRef(0)
  // Bump every time the parent pushes new tail rows. The anchor effect
  // compares this against the previous value to know whether the height
  // change came from olderLogs or the live tail.
  const lastTailGrewRef = useRef(0)

  useEffect(() => {
    setOlderLogs([])
    setError(null)
    setHasMore(true)
    setLinesCursor(0)
    loadingRef.current = false
    // Reset the anchor baseline so the next render isn't treated as a
    // prepend. Without this, swapping runId would compute a giant delta
    // from the old container's height and visibly jump the viewport.
    lastHeightRef.current = 0
  }, [runId, resetKey])

  const loadOlder = useCallback(async () => {
    if (!runId) return
    if (loadingRef.current) return
    if (!hasMore) return
    loadingRef.current = true
    setLoadingMore(true)
    setError(null)
    try {
      const params = new URLSearchParams()
      params.set('offset', String(linesCursor))
      params.set('limit', String(pageSize))
      const slice = await api<RunLogSlice>(
        `/api/action-runs/${encodeURIComponent(runId)}/logs?${params.toString()}`,
        { signal },
      )
      // 后端按 stream asc (stderr 在前) 返回, 这里把两个数组拼成
      // 单一时序事件流 — stderr 先, stdout 后. 跟历史顺序一致.
      const fetched: LogEvent[] = [
        ...slice.stderr_lines.map((data) => ({
          kind: 'log',
          stream: 'stderr',
          data,
          created_at: '',
        })),
        ...slice.stdout_lines.map((data) => ({
          kind: 'log',
          stream: 'stdout',
          data,
          created_at: '',
        })),
      ]
      setOlderLogs((prev) => {
        const seen = new Set<string>()
        const merged: LogEvent[] = []
        for (const event of [...fetched, ...prev]) {
          const key = `${event.created_at}-${event.stream}-${event.data}`
          if (seen.has(key)) continue
          seen.add(key)
          merged.push(event)
        }
        return merged
      })
      setLinesCursor((prev) => prev + fetched.length)
      // 方案 B (PR 3): 直接用后端 has_more 判定, 不再用 fetched.length 推断.
      // 这避免了 "最后一片恰好等于 pageSize" 时误判 hasMore=false 的问题.
      setHasMore(slice.has_more)
    } catch (err) {
      if ((err as { name?: string }).name === 'AbortError') return
      setError((err as Error).message ?? 'failed to load older logs')
    } finally {
      loadingRef.current = false
      setLoadingMore(false)
    }
  }, [runId, pageSize, linesCursor, hasMore, signal])

  // Track the currently-attached element + listener so we can detach
  // before swapping to a new one. Without this, re-running the parent
  // effect (e.g. on a different runId or when the dialog opens) would
  // stack additional scroll listeners and fire `loadOlder` several
  // times per scroll event.
  const boundElementRef = useRef<HTMLDivElement | null>(null)
  const boundListenerRef = useRef<(() => void) | null>(null)

  const attach = useCallback(
    (element: HTMLDivElement | null) => {
      containerRef.current = element
      // Detach the previous listener if the parent handed us a new
      // element (or re-attached to the same one on a re-render).
      const prev = boundElementRef.current
      const prevListener = boundListenerRef.current
      if (prev && prevListener) {
        prev.removeEventListener('scroll', prevListener)
      }
      boundElementRef.current = element
      boundListenerRef.current = null
      if (!element) return
      const onScroll = (event: Event) => {
        const target = event.currentTarget as HTMLDivElement
        if (target.scrollTop <= topThresholdPx) {
          void loadOlder()
        }
      }
      element.addEventListener('scroll', onScroll, { passive: true })
      boundListenerRef.current = onScroll
    },
    [loadOlder, topThresholdPx],
  )

  // After older rows are prepended the container's scrollHeight grows by
  // the height of the new rows. We sample the previous render's height
  // before React paints the new layout, then bump `scrollTop` by the
  // delta so the user's reading position is preserved. We skip the
  // adjustment when the height change came from live-tail growth —
  // otherwise the user's "stuck to the bottom" experience breaks the
  // moment a new SSE delta lands.
  useLayoutEffect(() => {
    const container = containerRef.current
    if (!container) return
    const tailChanged = tailGrew !== lastTailGrewRef.current
    lastTailGrewRef.current = tailGrew
    const newHeight = container.scrollHeight
    const prevHeight = lastHeightRef.current
    if (!tailChanged && prevHeight > 0 && newHeight > prevHeight) {
      container.scrollTop = container.scrollTop + (newHeight - prevHeight)
    }
    lastHeightRef.current = newHeight
  })

  return { olderLogs, loadingMore, error, hasMore, attach, loadOlder }
}

type LogEvent = {
  kind: string
  stream: string
  data: string
  created_at: string
}

/**
 * 方案 B (PR 3): `RunLogSlice` 与后端 `Database::load_run_logs` 返回结构
 * 1:1 对齐. 实际 HTTP 字段是 snake_case (Rust 直接 Serialize), 这里按
 * JSON 协议写出.
 */
type RunLogSlice = {
  run_id: string
  total_lines: number
  offset: number
  limit: number
  has_more: boolean
  stdout_lines: string[]
  stderr_lines: string[]
}
