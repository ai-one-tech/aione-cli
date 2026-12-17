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
  initialBeforeCreatedAt,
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
   * 方案 B (PR 5): 上界游标初值 —— 即 liveLogs 里的最小 created_at.
   * 取自父组件实时持有的 `run.logs[]` (WS 推过来的真实行写入时刻).
   * 严格小于比较保证历史分页第一页跳过"已通过 WS 实时推送看到的行",
   * 即便分页第一行与 WS 最新一行 data 完全相同 (例如重复 icmp_seq)
   * 也不会再被拉到. None = 还没拿到任何 live 行, 退化到从最早历史读.
   */
  initialBeforeCreatedAt?: string | null
  /**
   * Bump this whenever the caller wants to forcibly drop every prepended
   * older-log row (e.g. right after a successful `clear-logs` mutation so
   * the UI matches the now-empty `run_log_chunks` table without waiting
   * for a full page reload). The hook reacts identically to a `runId`
   * change — wiping `olderLogs`, the `beforeCreatedAt` cursor, the
   * `hasMore` flag, and the scroll anchor baseline — but leaves `runId`
   * alone so React keeps the same component instance mounted.
   */
  resetKey?: number
}) {
  const [olderLogs, setOlderLogs] = useState<LogEvent[]>([])
  const [loadingMore, setLoadingMore] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [hasMore, setHasMore] = useState(true)

  // 方案 B (PR 5): 上界游标 —— 后端按 created_at 严格小于这个值的行往下
  // 切片. 初次进入时由父组件传入 liveLogs 最小 created_at (因为 WS 帧
  // 与 SQLite 落库共用同一份字符串字面量, 这是"用户已看到的最早一行"的
  // 物理上限). 后续每次 loadOlder 成功后用 fetched 第一行的 created_at
  // 推进. None 时退化到从最早历史读.
  const [beforeCreatedAt, setBeforeCreatedAt] = useState<string | null>(
    initialBeforeCreatedAt ?? null,
  )
  const loadingRef = useRef(false)
  const containerRef = useRef<HTMLDivElement | null>(null)
  // Stores the scrollHeight observed on the previous render so we can
  // compute the height delta caused by a freshly prepended batch.
  const lastHeightRef = useRef(0)
  // Bump every time the parent pushes new tail rows. The anchor effect
  // compares this against the previous value to know whether the height
  // change came from olderLogs or the live tail.
  const lastTailGrewRef = useRef(0)
  // `initialBeforeCreatedAt` 是父组件按 liveLogs 当前最小 created_at 算出
  // 来的 —— 对一个还在跑的 run, liveLogs 是被裁到 logLineLimit 的滑动窗口
  // (见 App.tsx 'log' 分支的 next.slice), 每来一条新行, 最老的一行就被挤
  // 出窗口, 于是这个值每次都会往后漂移. 用 ref 存它, 只在 effect 里读取
  // "触发这次 reset 时刻" 的值, 不把它放进 deps —— 否则每次 liveLogs 窗口
  // 一滑动, 这个 effect 就跟着重跑, 把已经翻到更早历史的 beforeCreatedAt
  // 和 olderLogs 全部冲掉, 表现为"游标只跟着当前时间漂移, 越滚越新, 翻不
  // 到更早的历史".
  const initialBeforeCreatedAtRef = useRef(initialBeforeCreatedAt)
  initialBeforeCreatedAtRef.current = initialBeforeCreatedAt

  useEffect(() => {
    setOlderLogs([])
    setError(null)
    setHasMore(true)
    setBeforeCreatedAt(initialBeforeCreatedAtRef.current ?? null)
    loadingRef.current = false
    // Reset the anchor baseline so the next render isn't treated as a
    // prepend. Without this, swapping runId would compute a giant delta
    // from the old container's height and visibly jump the viewport.
    lastHeightRef.current = 0
    // eslint-disable-next-line react-hooks/exhaustive-deps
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
      if (beforeCreatedAt) params.set('before_created_at', beforeCreatedAt)
      params.set('limit', String(pageSize))
      const slice = await api<RunLogSlice>(
        `/api/action-runs/${encodeURIComponent(runId)}/logs?${params.toString()}`,
        { signal },
      )
      // 后端把全局 (created_at, seq) 升序的行按 stream 分桶到 stdout_lines
      // / stderr_lines —— 两桶各自升序, 但桶与桶之间没有全局时序保证.
      // 这里先合成统一 LogEvent 流, 再按 (created_at, seq) 全局升序排,
      // 这样 fetched[0] 才是真正的"本次最早一行", 推进 beforeCreatedAt
      // 时不会跳过更早的 stdout (反之亦然).
      const fetched: LogEvent[] = [
        ...slice.stderr_lines.map((line) => ({
          kind: 'log',
          stream: 'stderr',
          data: line.data,
          created_at: line.created_at,
          seq: line.seq,
        })),
        ...slice.stdout_lines.map((line) => ({
          kind: 'log',
          stream: 'stdout',
          data: line.data,
          created_at: line.created_at,
          seq: line.seq,
        })),
      ]
      fetched.sort((a, b) => {
        // RFC3339 字符串字典序与时间序并不严格等价 —— 整数秒 "..03+00:00" 的
        // '+' (0x2B) 比小数秒 ".7" 的 '.' (0x2E) 更小, 一旦后端出现过 nanos=0
        // 的行 (整数秒, 无小数部分), 字典序会把"更晚一秒"的行排到"更早一行"
        // 之前, 游标 fetched[0]?.created_at 会取到偏晚的时间戳, 早期行永久
        // 丢失. Date.parse 把字符串统一归一到 UTC 毫秒数, 跨时区 / 跨小数秒
        // 位数都安全; 解析失败时退化到 seq 兜底保持稳定次序.
        const ta = Date.parse(a.created_at)
        const tb = Date.parse(b.created_at)
        if (!Number.isNaN(ta) && !Number.isNaN(tb) && ta !== tb) {
          return ta - tb
        }
        return a.seq - b.seq
      })
      // 推进游标: 直接取"本次 API 返回数据"排序后的第一条 (即本次响应里
      // 最早的一行) 的 created_at 作为下一页的 before_created_at. 这样每
      // 请求一次游标就往更早推进一次, 不会因为翻到最早历史后 merged[0]
      // 固定不动而卡住、重复请求同一个 before_created_at. fetched 已在上
      // 面按 (created_at, seq) 全局升序排过, 所以 fetched[0] 就是本次最早行.
      const nextCursor = fetched[0]?.created_at
      setOlderLogs((prev) => {
        const merged: LogEvent[] = [...fetched, ...prev]
        // olderLogs 在 UI 上位于 liveLogs 之前, 必须保持全局时序, 否则
        // 多次 prepend 之间会产生"老-新-老-新"错位. 排序键稳定 (created_at
        // + seq), 重复跑不会抖动.
        merged.sort((a, b) => {
          // 见外层 fetched.sort 同款注释: 必须用 Date.parse 解析成毫秒数,
          // 不能直接字典序比 RFC3339 字符串, 否则整数秒 vs 小数秒会倒挂.
          const ta = Date.parse(a.created_at)
          const tb = Date.parse(b.created_at)
          if (!Number.isNaN(ta) && !Number.isNaN(tb) && ta !== tb) {
            return ta - tb
          }
          return a.seq - b.seq
        })
        return merged
      })
      // 只有本次确实拿到数据才推进游标; fetched 为空时保持原游标不动
      // (通常此时 has_more 也为 false, 分页自然停止).
      if (nextCursor) setBeforeCreatedAt(nextCursor)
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
  }, [runId, pageSize, beforeCreatedAt, hasMore, signal])

  // 挂载 / 重置(resetKey 变化)时，如果此刻还没有任何实时行可看
  // (initialBeforeCreatedAtRef.current === null —— 例如列表/WS 快照默认
  // `include_logs=none` 不带 logs，或者一个只跑了几秒就已经结束的 run)，
  // 就主动补拉一页历史。不能指望用户把日志框滚到顶部去触发 loadOlder ——
  // 内容本来就没填满容器时压根不会出现滚动条，历史就永远拉不到，UI 会一
  // 直卡在"暂无日志输出"，即便 SQLite 里其实已经有记录。
  useEffect(() => {
    if (!runId) return
    if (initialBeforeCreatedAtRef.current != null) return
    void loadOlder()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [runId, resetKey])

  // 窗口很高 / 内容没撑满容器时不会出现滚动条，onScroll 永远不会触发，
  // 上一页就加载不出来。这里在每次内容变化（含加载完一页后）检查一次：
  // 容器不可滚动且仍有更多历史时，继续补拉，直到填满出现滚动条或 hasMore=false。
  // error 非空时不再自动重试，避免请求失败后死循环。
  const loadOlderRef = useRef(loadOlder)
  loadOlderRef.current = loadOlder
  const checkFill = useCallback(() => {
    const el = containerRef.current
    if (!el || !runId || !hasMore || loadingMore || error) return
    if (el.scrollHeight <= el.clientHeight + 1) {
      void loadOlderRef.current()
    }
  }, [runId, hasMore, loadingMore, error])
  const checkFillRef = useRef(checkFill)
  checkFillRef.current = checkFill

  useEffect(() => {
    const frame = requestAnimationFrame(checkFill)
    return () => cancelAnimationFrame(frame)
  }, [checkFill, olderLogs.length, tailGrew, beforeCreatedAt])

  // Track the currently-attached element + listener so we can detach
  // before swapping to a new one. Without this, re-running the parent
  // effect (e.g. on a different runId or when the dialog opens) would
  // stack additional scroll listeners and fire `loadOlder` several
  // times per scroll event.
  const boundElementRef = useRef<HTMLDivElement | null>(null)
  const boundListenerRef = useRef<((event: Event) => void) | null>(null)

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
      // 容器刚挂载（如弹窗打开）时也检查一次是否需要补拉。
      requestAnimationFrame(() => checkFillRef.current())
      const onScroll = (event: Event) => {
        const target = event.currentTarget as HTMLDivElement
        if (target.scrollTop <= topThresholdPx) {
          // 走 ref 调用,保证拿到最新的 loadOlder (beforeCreatedAt 闭包是最新的).
          void loadOlder()
        }
      }
      element.addEventListener('scroll', onScroll, { passive: true })
      boundListenerRef.current = onScroll
    },
    // 仅依赖 topThresholdPx. loadOlder 通过 ref 调用,所以这个 callback
    // 引用稳定,父组件可以放心把它从 effect deps 里 omit,避免每次新日志
    // 进来都重跑 attach 副作用。
    [topThresholdPx, loadOlder],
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

export type LogEvent = {
  kind: string
  stream: string
  data: string
  created_at: string
  // 后端 RunLogLine.seq —— 用来在同一 created_at 内做稳定排序, 避免相邻
  // 秒内的多行 fetch 后顺序抖动.
  seq: number
}

/**
 * 方案 B (PR 5): 历史分页用 `before_created_at` 作上界游标 (rfc3339
 * 字符串, 严格小于比较). 后端返回每行带 created_at + seq, 前端拿
 * 最早一行的 created_at 推进游标 —— 严格小于比较保证 WS 已经推送过
 * 来的行不会在历史分页里被重复返回 (WS 帧与 SQLite 落库共用同一份
 * created_at 字面量, 见 spawn_reader).
 */
type RunLogLine = {
  seq: number
  created_at: string
  data: string
}

type RunLogSlice = {
  run_id: string
  total_lines: number
  has_more: boolean
  stdout_lines: RunLogLine[]
  stderr_lines: RunLogLine[]
}
