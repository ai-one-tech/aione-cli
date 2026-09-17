import { useState } from 'react'

/**
 * 列表展示方式。以后新增展示方式（如 table）只需在这里扩展联合类型，
 * 并在调用方（ViewModeSwitcher 的 options）补一项即可。
 */
export type ViewMode = 'grid' | 'list'

const VIEW_MODE_STORAGE_KEY = 'aione:list-view-mode'
const DEFAULT_VIEW_MODE: ViewMode = 'grid'

function isViewMode(value: string | null): value is ViewMode {
  return value === 'grid' || value === 'list'
}

/**
 * 全局共享的列表展示方式 —— 快捷指令 / TermGrid / PM2 三个面板各自调用本
 * hook，但读写同一个 localStorage key，切换 Tab 时面板会整体卸载重挂载，
 * 因此不需要额外的跨组件实时同步（如 storage 事件监听）。
 */
export function useViewMode() {
  const [viewMode, setViewModeState] = useState<ViewMode>(() => {
    if (typeof window === 'undefined') return DEFAULT_VIEW_MODE
    const stored = localStorage.getItem(VIEW_MODE_STORAGE_KEY)
    return isViewMode(stored) ? stored : DEFAULT_VIEW_MODE
  })

  function setViewMode(next: ViewMode) {
    setViewModeState(next)
    localStorage.setItem(VIEW_MODE_STORAGE_KEY, next)
  }

  return { viewMode, setViewMode }
}
