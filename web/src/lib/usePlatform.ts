import { useEffect, useState } from 'react'

export type Platform = 'mac' | 'windows' | 'linux' | 'unknown'

/**
 * 同步从 navigator 解析当前操作系统。在 useState 初始值里直接调用，
 * 保证首次渲染就拿到正确结果 —— 否则 useCellShortcuts 等依赖 platform
 * 的 hook 在首帧渲染时拿到 'unknown'，可能导致第一步修饰键判断失败。
 */
function detectSync(): Platform {
  // 优先 navigator.userAgentData.platform（Chrome / Edge 同步可读，无需异步）
  type UADNavigator = Navigator & { userAgentData?: { platform?: string } }
  const nav = navigator as UADNavigator
  const uadPlatform = nav.userAgentData?.platform
  if (typeof uadPlatform === 'string') {
    const v = uadPlatform.toLowerCase()
    if (v.includes('mac')) return 'mac'
    if (v.includes('win')) return 'windows'
    return 'linux'
  }
  // fallback: navigator.userAgent
  const ua = navigator.userAgent.toLowerCase()
  if (ua.includes('mac')) return 'mac'
  if (ua.includes('win')) return 'windows'
  if (ua.includes('linux') || ua.includes('ubuntu')) return 'linux'
  return 'unknown'
}

/**
 * 检测当前用户操作系统，用于决定第一步快捷键修饰键（macOS 用 Ctrl+Shift，其他平台用 Alt+Shift）
 * 以及在 UI 上显示对应的键帽符号。
 *
 * - macOS    → 第一步用 Ctrl+Shift（显示为「⇧ ⌃」），避免 Option+数字触发字符输入，
 *              且 Shift 避开 Chrome DevTools Ctrl+1..8 切 panel 的冲突
 * - Linux    → 第一步用 Alt+Shift（显示为「Shift Alt」）
 * - Windows  → 第一步用 Alt+Shift（显示为「Shift Alt」）
 *
 * 同步初始化：useState 初始值直接调用 detectSync()，避免 useEffect 异步设置前
 * 平台为 'unknown' 导致第一步修饰键判断失效。
 */
export function usePlatform(): Platform {
  const [platform, setPlatform] = useState<Platform>(detectSync)

  useEffect(() => {
    // 异步增强：尝试 navigator.userAgentData.getHighEntropyValues(['platform'])
    // 拿到更准的平台字符串（部分浏览器 userAgent 会骗人，比如 iPad 报 Mac）
    type UAD = { platform?: string }
    type UADNavigator = Navigator & { userAgentData?: { getHighEntropyValues?: (hints: string[]) => Promise<UAD> } }
    const nav = navigator as UADNavigator
    if (nav.userAgentData?.getHighEntropyValues) {
      nav.userAgentData
        .getHighEntropyValues(['platform'])
        .then((info) => {
          if (!info.platform) return
          const v = info.platform.toLowerCase()
          if (v.includes('mac')) setPlatform('mac')
          else if (v.includes('win')) setPlatform('windows')
          else if (v.includes('linux') || v.includes('ubuntu')) setPlatform('linux')
        })
        .catch(() => {
          // 静默失败：同步初始化已经够用
        })
    }
  }, [])

  return platform
}

/**
 * 第一步修饰键的展示形式（键帽里显示用）。
 *  macOS 用「⌃」（Control 的标准符号）
 *  其他平台用「Alt」
 */
export function modifierLabel(platform: Platform): string {
  return platform === 'mac' ? '⌃' : 'Alt'
}

/**
 * 修饰键的完整可读名（用于 tooltip）。
 */
export function modifierFullName(platform: Platform): string {
  return platform === 'mac' ? 'Control' : 'Alt'
}

/**
 * Shift 键在键帽里的展示形式。
 *  macOS 用「⇧」（U+21E7 通用符号）
 *  其他平台用「Shift」
 */
export function shiftLabel(platform: Platform): string {
  return platform === 'mac' ? '⇧' : 'Shift'
}