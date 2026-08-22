import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { api } from './api'

/**
 * Hook used by terminal/log surfaces (ActionCard, ActionLogsDialog, etc.)
 * to lazily load older log history when the user scrolls near the top of
 * the container.
 *
 * The backend paginates via the `before_lines` query parameter on
 * `GET /api/action-runs/:id`: it skips the trailing `before_lines` rows
 * and returns the next `log_lines` events. The frontend tracks the
 * "total lines already shown above the live tail" in `olderLogs.length`
 * and reuses it as the cursor on each subsequent fetch.
 *
 * Returning values:
 * - `olderLogs`: events fetched beyond the parent's `initialLogs` tail.
 *   Prepend these in front of the parent list to keep chronological order.
 * - `loadingMore` / `error`: spinner / retry affordances.
 * - `hasMore`: false once the backend returns fewer events than asked,
 *   or an empty page.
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
  }, [runId])

  const loadOlder = useCallback(async () => {
    if (!runId) return
    if (loadingRef.current) return
    if (!hasMore) return
    loadingRef.current = true
    setLoadingMore(true)
    setError(null)
    try {
      const params = new URLSearchParams()
      params.set('log_lines', String(pageSize))
      params.set('before_lines', String(linesCursor))
      const snapshot = await api<LogSnapshot>(
        `/api/action-runs/${encodeURIComponent(runId)}?${params.toString()}`,
        { signal },
      )
      const fetched = snapshot.logs ?? []
      setOlderLogs((prev) => {
        const seen = new Set<string>()
        const merged: LogEvent[] = []
        // fetched is in chronological order; prepend it in front of `prev`
        // so the final list is still chronological when the caller splices
        // it onto the live tail.
        for (const event of [...fetched, ...prev]) {
          const key = `${event.created_at}-${event.stream}-${event.data}`
          if (seen.has(key)) continue
          seen.add(key)
          merged.push(event)
        }
        return merged
      })
      setLinesCursor((prev) => prev + fetched.length)
      if (fetched.length < pageSize) {
        setHasMore(false)
      }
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
  run_id?: string
  action_id?: string
  kind: string
  stream: string
  data: string
  status?: string
  created_at: string
}

type LogSnapshot = {
  meta: unknown
  logs: LogEvent[] | null
}
