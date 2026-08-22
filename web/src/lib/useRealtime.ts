import { useEffect, useRef, useSyncExternalStore } from 'react'

import { apiUrl } from './api'

/**
 * Realtime wire format. Every frame over `/api/realtime` is one of:
 *
 *   { type: 'snapshot', topic: 'action_runs',  data: <topic payload> }
 *   { type: 'delta',    topic: 'action_runs',  data: <topic payload> }
 *   { type: 'ping'                                                  }
 *
 * Topic names match the backend `src/realtime.rs::topic` constants.
 */
export type RealtimeTopic =
  | 'term_grid_actions'
  | 'action_runs'
  | 'runs'
  | 'pm2_processes'
  | 'probe_events'

/** Canonical order for diagnostic display. */
export const REALTIME_TOPICS: readonly RealtimeTopic[] = [
  'action_runs',
  'runs',
  'pm2_processes',
  'term_grid_actions',
  'probe_events',
]

export type RealtimeFrameKind = 'snapshot' | 'delta' | 'ping'

export interface RealtimeFrame<T = unknown> {
  readonly type: RealtimeFrameKind
  readonly topic?: RealtimeTopic
  readonly data?: T
}

export type RealtimeConnectionState = 'connecting' | 'open' | 'closed'

export interface RealtimeHandlers<T> {
  readonly snapshot: (data: T) => void
  readonly delta: (data: unknown) => void
}

/**
 * Lightweight diagnostics snapshot. The UI badge consumes this to show
 * uptime / reconnect count / subscribed topics inside the popover. Kept
 * small and serializable so it's safe to read from `useSyncExternalStore`.
 */
export interface RealtimeDiagnostics {
  readonly state: RealtimeConnectionState
  readonly url: string
  readonly topics: readonly RealtimeTopic[]
  /** Millisecond timestamp of the most recent successful onopen. `null` if never connected. */
  readonly lastConnectedAt: number | null
  /** Millisecond timestamp of the most recent onclose (or pre-open failure). `null` if never closed. */
  readonly lastClosedAt: number | null
  /** Number of reconnect attempts since the page loaded. Resets only on full page reload. */
  readonly reconnectAttempts: number
  /** True when the underlying socket is gone and a retry is scheduled. */
  readonly reconnectScheduled: boolean
}

interface TopicRegistryEntry<T> {
  readonly handlers: Set<RealtimeHandlers<T>>
}

/**
 * One WebSocket, many topics. The class owns the socket lifecycle (single
 * browser connection per tab) and dispatches incoming frames to topic
 * subscribers. State changes are surfaced via `useSyncExternalStore` so
 * React re-renders cheaply when the socket flips between
 * connecting / open / closed.
 *
 * Reconnect uses exponential backoff capped at 15s. On every reconnect the
 * server re-emits snapshots for every topic, so client caches are
 * re-aligned automatically — handlers don't need to do anything special.
 */
class RealtimeClient {
  private socket: WebSocket | null = null
  private readonly handlers = new Map<RealtimeTopic, TopicRegistryEntry<unknown>>()
  private diagnostics: RealtimeDiagnostics = {
    state: 'closed',
    url: realtimeUrl(),
    topics: [],
    lastConnectedAt: null,
    lastClosedAt: null,
    reconnectAttempts: 0,
    reconnectScheduled: false,
  }
  private readonly diagnosticsListeners = new Set<() => void>()
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null
  private explicitlyStopped = false

  /** Starts (or returns to) the connection. Safe to call repeatedly. */
  start(): void {
    this.explicitlyStopped = false
    if (this.socket || this.reconnectTimer) return
    if (typeof window === 'undefined') return
    this.openSocket()
  }

  /**
   * Closes the socket and prevents auto-reconnect. Used by the diagnostics
   * panel's "Reconnect" button: the UI calls `stop()` then `start()` to
   * force a fresh handshake outside the backoff schedule.
   */
  stop(): void {
    this.explicitlyStopped = true
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer)
      this.reconnectTimer = null
    }
    if (this.socket) {
      this.socket.close()
      this.socket = null
    }
    this.updateDiagnostics({ reconnectScheduled: false })
  }

  /**
   * Force a reconnect: closes the current socket (if any) and starts a
   * fresh handshake immediately, ignoring the backoff timer.
   */
  forceReconnect(): void {
    this.explicitlyStopped = false
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer)
      this.reconnectTimer = null
    }
    if (this.socket) {
      this.socket.close()
      this.socket = null
    }
    this.openSocket()
  }

  subscribe<T>(topic: RealtimeTopic, handlers: RealtimeHandlers<T>): () => void {
    const entry = (this.handlers.get(topic) as TopicRegistryEntry<T> | undefined) ?? {
      handlers: new Set(),
    }
    entry.handlers.add(handlers)
    this.handlers.set(topic, entry as TopicRegistryEntry<unknown>)
    this.refreshTopicList()
    // First subscriber on any topic triggers the connection. Otherwise
    // opening the socket eagerly would leak a connection for users who
    // land on a page that never mounts a realtime hook.
    if (!this.socket && !this.reconnectTimer && !this.explicitlyStopped) this.openSocket()
    return () => {
      entry.handlers.delete(handlers)
      if (entry.handlers.size === 0) this.handlers.delete(topic)
      this.refreshTopicList()
    }
  }

  getDiagnostics(): RealtimeDiagnostics {
    return this.diagnostics
  }

  subscribeToDiagnostics(listener: () => void): () => void {
    this.diagnosticsListeners.add(listener)
    return () => {
      this.diagnosticsListeners.delete(listener)
    }
  }

  private updateDiagnostics(patch: Partial<RealtimeDiagnostics>): void {
    this.diagnostics = { ...this.diagnostics, ...patch }
    for (const listener of this.diagnosticsListeners) listener()
  }

  private refreshTopicList(): void {
    // Preserve canonical ordering so the diagnostics display is stable.
    const subscribed = REALTIME_TOPICS.filter((topic) => this.handlers.has(topic))
    this.updateDiagnostics({ topics: subscribed })
  }

  private openSocket(): void {
    this.updateDiagnostics({ state: 'connecting', reconnectScheduled: false })
    const url = realtimeUrl()
    let socket: WebSocket
    try {
      socket = new WebSocket(url)
    } catch (err) {
      console.warn('realtime: failed to construct WebSocket', err)
      this.scheduleReconnect()
      return
    }
    this.socket = socket

    socket.onopen = () => {
      this.updateDiagnostics({
        state: 'open',
        lastConnectedAt: Date.now(),
        reconnectScheduled: false,
      })
    }
    socket.onmessage = (event) => {
      this.handleFrame(event.data)
    }
    socket.onerror = () => {
      // Browsers don't surface a useful error here; just mark closed and let
      // onclose drive the reconnect.
      this.updateDiagnostics({ state: 'closed' })
    }
    socket.onclose = () => {
      this.socket = null
      this.updateDiagnostics({ state: 'closed', lastClosedAt: Date.now() })
      if (!this.explicitlyStopped) this.scheduleReconnect()
    }
  }

  private scheduleReconnect(): void {
    if (this.reconnectTimer) return
    const delay = Math.min(500 * 2 ** this.diagnostics.reconnectAttempts, 15000)
    this.updateDiagnostics({
      reconnectScheduled: true,
      reconnectAttempts: this.diagnostics.reconnectAttempts + 1,
    })
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null
      if (!this.explicitlyStopped && !this.socket) this.openSocket()
    }, delay)
  }

  private handleFrame(raw: unknown): void {
    if (typeof raw !== 'string') return
    let frame: RealtimeFrame
    try {
      frame = JSON.parse(raw) as RealtimeFrame
    } catch {
      return
    }
    if (frame.type === 'ping') return
    const topic = frame.topic
    if (!topic) return
    const entry = this.handlers.get(topic)
    if (!entry) return
    for (const handlers of entry.handlers) {
      if (frame.type === 'snapshot') {
        try {
          handlers.snapshot(frame.data as never)
        } catch (err) {
          console.error(`realtime: snapshot handler for ${topic} threw`, err)
        }
      } else if (frame.type === 'delta') {
        try {
          handlers.delta(frame.data)
        } catch (err) {
          console.error(`realtime: delta handler for ${topic} threw`, err)
        }
      }
    }
  }
}

function realtimeUrl(): string {
  return apiUrl('/api/realtime').replace(/^http/, 'ws')
}

export const realtime = new RealtimeClient()

/**
 * React hook: subscribe to a realtime topic for the lifetime of the
 * component. `enabled=false` unsubscribes; the underlying WebSocket stays
 * open as long as anyone else is subscribed.
 */
export function useRealtimeTopic<T>(
  topic: RealtimeTopic,
  handlers: RealtimeHandlers<T>,
  enabled: boolean = true,
): void {
  const handlersRef = useRef(handlers)
  useEffect(() => {
    handlersRef.current = handlers
  })

  useEffect(() => {
    if (!enabled) return undefined
    return realtime.subscribe<T>(topic, {
      snapshot: (data) => handlersRef.current.snapshot(data),
      delta: (data) => handlersRef.current.delta(data),
    })
  }, [topic, enabled])
}

/**
 * Subscribe to realtime state (connecting / open / closed). Kept for
 * callers that only care about the on/off flag — the diagnostics panel
 * prefers `useRealtimeDiagnostics` for the richer view.
 */
export function useRealtimeConnectionState(): RealtimeConnectionState {
  return useSyncExternalStore(
    (listener) => realtime.subscribeToDiagnostics(listener),
    () => realtime.getDiagnostics().state,
    () => 'closed' as const,
  )
}

/**
 * Diagnostics hook for the status popover: state, URL, subscribed topics,
 * uptime, reconnect count, etc. Re-renders whenever any field changes.
 */
export function useRealtimeDiagnostics(): RealtimeDiagnostics {
  return useSyncExternalStore(
    (listener) => realtime.subscribeToDiagnostics(listener),
    () => realtime.getDiagnostics(),
    () => realtime.getDiagnostics(),
  )
}

/**
 * Imperative hook exposing `forceReconnect` so the diagnostics panel can
 * offer a "Reconnect" button. Returned function is stable across renders.
 */
export function useRealtimeControls(): { forceReconnect: () => void } {
  const forceReconnect = useRef(realtime.forceReconnect.bind(realtime)).current
  return { forceReconnect }
}
