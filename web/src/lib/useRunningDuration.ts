import { useEffect, useState } from 'react'

/**
 * 服务端在 running 状态下会随 snapshot / heartbeat / log / status 帧推送最新
 * 的 uptime_secs；这里用 setInterval 在服务端推送间隔之间继续走秒，避免
 * 「卡在首帧秒数不动」。baseUptime 变化时把本地累加起点归零，确保
 * `baseUptime + tickSecs` 始终等于真实时长。
 *
 * 供 ActionCard / ActionListRow 共用。
 */
export function useRunningDuration(baseUptime: number | undefined, isRunning: boolean): number | null {
  const [tickSecs, setTickSecs] = useState(0)

  useEffect(() => {
    setTickSecs(0)
  }, [baseUptime])

  useEffect(() => {
    if (!isRunning) return
    const id = window.setInterval(() => setTickSecs((s) => s + 1), 1000)
    return () => window.clearInterval(id)
  }, [isRunning])

  return typeof baseUptime === 'number' ? baseUptime + tickSecs : null
}
