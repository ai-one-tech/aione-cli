// web/src/lib/toast.ts
import type { ToastMessage, ToastTone } from '../types'

/**
 * 全局 toast 通道 —— 让任意层(AgentSettingsDialog、AgentConfigEditor 等深
 * 嵌套子组件)都能直接发 toast,不必把 App 内部的 setToasts 一路下传.
 *
 * 工作模式:
 *  - App 调 `subscribeToToasts(cb)` 后,所有通过 `pushToast` / `showToast`
 *    发出的消息都会转给 cb. App 把 cb 写进自己的 `useState`,叠加在原本
 *    的 `<ToastStack toasts={...}/>` 上,这样 UI 渲染路径完全没变.
 *  - push 进来的 toast 维护自己的生命周期;若 cb 没有 ack 移除,定时器
 *    会帮它清掉,避免内存膨胀.
 */
type Listener = (toasts: ToastMessage[]) => void

const DEFAULT_TTL_MS = 3000
const DEFAULT_MAX = 5

let counter = 0
let current: ToastMessage[] = []
let listeners: Listener[] = []
let ttlMs = DEFAULT_TTL_MS

function emit() {
  for (const cb of listeners) cb(current)
}

function remove(id: number) {
  const next = current.filter((t) => t.id !== id)
  if (next.length === current.length) return
  current = next
  emit()
}

/** 推一条 toast(ttl 默认 3 秒,达到上限会从最早的开始剔除). */
export function pushToast(tone: ToastTone, message: string, ttl = ttlMs): void {
  const id = ++counter
  const toast: ToastMessage = { id, tone, message }
  current = [...current, toast].slice(-DEFAULT_MAX)
  emit()
  if (typeof window !== 'undefined') {
    window.setTimeout(() => remove(id), ttl)
  }
}

/** 订阅当前 toast 列表 —— 每次 push/移除后重新 emit 全量. */
export function subscribeToToasts(cb: Listener): () => void {
  listeners.push(cb)
  // 让新订阅者立刻拿到当前快照,避免 UI 初始空.
  cb(current)
  return () => {
    listeners = listeners.filter((l) => l !== cb)
  }
}

/** 仅供测试场景调,生产里没人会重置. */
export function _resetToastBusForTests(): void {
  current = []
  counter = 0
  listeners = []
}

export type { ToastMessage, ToastTone }
