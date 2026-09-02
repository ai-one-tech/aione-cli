import { useCallback, useEffect, useRef, useState } from 'react'

/** 第二步操作类型，与 ShortcutOperation 的 digit 1-4 一一对应。 */
export type ShortcutOp = 'run' | 'restart' | 'stop' | 'clearLogs'

/**
 * Cell 快捷键两步操作的状态机：
 *   idle  ──双击 1..9──▶  awaitingOp(idx)
 *   awaitingOp  ──1──▶  触发 run
 *                 ──2──▶  触发 restart
 *                 ──3──▶  触发 stop
 *                 ──4──▶  触发 clearLogs
 *                 ──Esc──▶ 回到 idle
 *
 * 第一步用「双击同一个数字键」（间隔 < 500ms）来选中 cell —— 完全不依赖
 * 修饰键，避开所有浏览器 / 扩展 / 系统级 chord 冲突：
 *   - Chrome DevTools Ctrl+1..8 切 panel
 *   - macOS Cmd+1..9 切 tab
 *   - 系统级 Alt+1..N 切 window 等
 *
 * 中间按其他键会重置双击计数（避免「按 1 → 等候 → 任意键 → 再按 1」被误判）。
 *
 * - 最多支持 9 个 cell（编号 1-9），超过的不参与快捷键定位（仍可鼠标操作）。
 * - 焦点在 input / textarea / select / [contenteditable] 时不响应，避免破坏正常输入。
 * - 任何状态下按 Escape 都回到 idle。
 * - `isOperationAvailable` 与卡片按钮的 `disabled` 同步：
 *     当前 cell 的某个 op 返回 false 时，按 1/2/3/4 不会触发对应回调，
 *     也不会消耗双击状态 —— 让弹窗灰显 + 键盘不响应 + 鼠标按钮 disabled 三者始终保持一致。
 */
export function useCellShortcuts({
  enabled,
  cellCount,
  onRun,
  onRestart,
  onStop,
  onClearLogs,
  isOperationAvailable,
}: {
  enabled: boolean
  cellCount: number
  onRun: (index: number) => void
  onRestart: (index: number) => void
  onStop: (index: number) => void
  onClearLogs: (index: number) => void
  /**
   * 返回当前 cell + 当前 op 是否允许触发。一般由调用方按各 Card 按钮的
   * `disabled` 逻辑同步给出：未传入则视为全部可用（保留旧行为）。
   */
  isOperationAvailable?: (op: ShortcutOp, index: number) => boolean
}) {
  const [selectedIndex, setSelectedIndex] = useState<number | null>(null)
  // 双击命中后会先选中 cell，但 500ms 后才把 `isReady` 置 true。
  // 这段「冷却期」期间：
  //   - 浮窗显示「加载中...」占位，避免用户立刻看到操作键帽后冲动按下
  //   - keydown 不响应第二步（1/2/3/4），避免「连续按数字键」误触发运行 / 重运行等
  const [isReady, setIsReady] = useState(false)
  // 用 ref 持有最新回调，避免 useEffect 频繁重注册监听（callback 变化时也会拿到最新版本）
  const handlersRef = useRef({ onRun, onRestart, onStop, onClearLogs })
  handlersRef.current = { onRun, onRestart, onStop, onClearLogs }
  const availabilityRef = useRef(isOperationAvailable)
  availabilityRef.current = isOperationAvailable
  // 单独 ref 跟踪 selectedIndex 给 keydown handler 用（避免 effect 频繁重注册）
  const selectedIndexRef = useRef<number | null>(null)
  selectedIndexRef.current = selectedIndex
  const isReadyRef = useRef<boolean>(false)
  isReadyRef.current = isReady
  // 双击状态：上次按下的数字键 + 时间戳。任何时候被替换或超过窗口期都会被清掉。
  const lastDigitPressRef = useRef<{ digit: string; timestamp: number } | null>(null)
  // 选中冷却定时器 —— 500ms 后才把 isReady 置 true
  const readyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const READY_DELAY_MS = 500

  function clearReadyTimer(): void {
    if (readyTimerRef.current !== null) {
      clearTimeout(readyTimerRef.current)
      readyTimerRef.current = null
    }
  }

  function resetSelection(): void {
    setSelectedIndex(null)
    setIsReady(false)
    clearReadyTimer()
    isReadyRef.current = false
  }

  const reset = useCallback(resetSelection, [])

  useEffect(() => {
    if (!enabled) {
      resetSelection()
      return
    }

    function isEditableTarget(target: EventTarget | null): boolean {
      if (!(target instanceof HTMLElement)) return false
      const tag = target.tagName
      if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return true
      if (target.isContentEditable) return true
      return false
    }

    function handleKeyDown(event: KeyboardEvent) {
      if (isEditableTarget(event.target)) return

      const key = event.key

      // Escape 回到 idle 并清掉双击状态
      if (key === 'Escape') {
        if (selectedIndexRef.current !== null) {
          resetSelection()
          event.preventDefault()
        }
        lastDigitPressRef.current = null
        return
      }

      // 第二步（先检查，避免被第一步双击逻辑抢走 1/2/3/4 的纯净按键）
      // 必须 selectedIndex !== null 且已经度过 500ms 冷却期才触发
      if (selectedIndexRef.current !== null && isReadyRef.current && /^[1-4]$/.test(key)) {
        if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return
        const idx = selectedIndexRef.current
        const op: ShortcutOp =
          key === '1' ? 'run' : key === '2' ? 'restart' : key === '3' ? 'stop' : 'clearLogs'
        // 与卡片按钮的 `disabled` 同步：当前 cell + 当前 op 不可用时直接吞掉按键，
        // 不 reset 选中也不调用回调 —— 让用户在弹窗里看到「灰显 = 不可触发」。
        if (availabilityRef.current && !availabilityRef.current(op, idx)) return
        const { onRun: run, onRestart: restart, onStop: stop, onClearLogs: clear } = handlersRef.current
        event.preventDefault()
        // 立即回到 idle，并把双击状态清掉 —— 避免「刚触发操作后立刻再按一次相同数字」被识别为双击
        resetSelection()
        lastDigitPressRef.current = null
        if (key === '1') run(idx)
        else if (key === '2') restart(idx)
        else if (key === '3') stop(idx)
        else if (key === '4') clear(idx)
        return
      }

      // 第一步：双击 1..9（无任何修饰键）
      if (/^[1-9]$/.test(key)) {
        // 任何修饰键都会破坏双击 —— 直接忽略（不记录），避免被 modifier 组合污染
        if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) {
          lastDigitPressRef.current = null
          return
        }
        const last = lastDigitPressRef.current
        const now = Date.now()
        if (
          last &&
          last.digit === key &&
          now - last.timestamp < 500
        ) {
          // 双击命中
          const idx = Number(key) - 1
          // 双击状态下都要清掉 lastDigit，避免连击误触
          lastDigitPressRef.current = null
          if (idx >= cellCount) return // 超出可见 cell 数的不响应
          event.preventDefault()
          // 立即设置 selectedIndex，但不立即 ready —— 进入 500ms 冷却期
          clearReadyTimer()
          setSelectedIndex(idx)
          setIsReady(false)
          isReadyRef.current = false
          readyTimerRef.current = setTimeout(() => {
            setIsReady(true)
            isReadyRef.current = true
            readyTimerRef.current = null
          }, READY_DELAY_MS)
          return
        }
        // 第一次按下，记录
        lastDigitPressRef.current = { digit: key, timestamp: now }
        return
      }

      // 其他任何键都重置双击计数 —— 防止「按 1 → 任意键 → 再按 1」被误判为双击
      lastDigitPressRef.current = null
    }

    window.addEventListener('keydown', handleKeyDown)
    return () => {
      window.removeEventListener('keydown', handleKeyDown)
      clearReadyTimer()
    }
  }, [enabled, cellCount, reset])

  // 组件卸载时清理 timer
  useEffect(() => {
    return () => clearReadyTimer()
  }, [])

  // cell 列表变化时清掉可能已经无效的选中（例如筛选变化后 index 指向了别的 cell）
  useEffect(() => {
    setSelectedIndex((prev) => (prev !== null && prev >= cellCount ? null : prev))
  }, [cellCount])

  return { selectedIndex, isReady, reset }
}