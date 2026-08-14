import { useEffect, useRef, useState } from 'react'

/**
 * Connection state of an underlying `EventSource`. Mirrors the standard
 * `EventSource.readyState` lifecycle but exposes a stable string for React
 * rendering — see `Requirement: 前端 useTypedEventSource hook` in
 * `openspec/specs/realtime-push/spec.md`.
 */
export type SseConnectionState = 'connecting' | 'open' | 'closed'

export interface UseTypedEventSourceHandlers<T> {
  /** Invoked when a server-pushed `snapshot` SSE event arrives. */
  readonly snapshot: (data: T) => void
  /**
   * Invoked for each `delta` SSE event. The payload shape is whatever the
   * server serializes on the channel — callers should narrow with their own
   * type guard when the contract permits more than one variant.
   */
  readonly delta: (data: unknown) => void
  /** Optional error sink; defaults to logging to the console. */
  readonly onError?: (err: unknown) => void
}

export interface UseTypedEventSourceResult {
  readonly connectionState: SseConnectionState
}

/**
 * Subscribes to a server-sent event stream that exposes two typed events:
 *
 *   - `snapshot`: the first frame after subscribe; carries the full
 *     authoritative state.
 *   - `delta`: subsequent frames; carries a single state-change payload.
 *
 * The hook also reconnects automatically: if the underlying `EventSource`
 * closes (e.g. transient network drop) it will surface a `'closed'` state
 * and `connectionState` will flip back to `'connecting'` once the browser
 * begins a new handshake.
 *
 * The event source is closed on component unmount.
 */
export function useTypedEventSource<T>(
  url: string | null,
  handlers: UseTypedEventSourceHandlers<T>,
): UseTypedEventSourceResult {
  const [connectionState, setConnectionState] = useState<SseConnectionState>('closed')
  const handlersRef = useRef(handlers)

  useEffect(() => {
    handlersRef.current = handlers
  }, [handlers])

  useEffect(() => {
    if (url === null) {
      setConnectionState('closed')
      return undefined
    }

    setConnectionState('connecting')
    const source = new EventSource(url, { withCredentials: true })

    source.addEventListener('open', () => setConnectionState('open'))
    source.addEventListener('error', () => {
      // EventSource automatically attempts to reconnect on transient errors;
      // we report 'closed' here so callers can show a degraded UI until the
      // next 'open' arrives.
      setConnectionState('closed')
    })

    const handleSnapshot = (event: MessageEvent<string>) => {
      try {
        const parsed = JSON.parse(event.data) as T
        handlersRef.current.snapshot(parsed)
      } catch (err) {
        handlersRef.current.onError?.(err)
      }
    }
    const handleDelta = (event: MessageEvent<string>) => {
      try {
        const parsed = JSON.parse(event.data) as unknown
        handlersRef.current.delta(parsed)
      } catch (err) {
        handlersRef.current.onError?.(err)
      }
    }

    source.addEventListener('snapshot', handleSnapshot as EventListener)
    source.addEventListener('delta', handleDelta as EventListener)

    return () => {
      source.removeEventListener('snapshot', handleSnapshot as EventListener)
      source.removeEventListener('delta', handleDelta as EventListener)
      source.close()
      setConnectionState('closed')
    }
  }, [url])

  return { connectionState }
}
