/** TermGrid 分组 / cell 编辑相关类型，与后端 src/term_grid/view.rs、edit.rs 的 snake_case JSON 对齐。 */
export type CellCommand = { default: string; win32?: string; darwin?: string; linux?: string }

export type GroupCell = {
  /** 槽位下标 */
  index: number
  id: string
  title: string
  /** 空占位（无命令）；empty 的 cell 不会出现在 action 列表里 */
  empty: boolean
  command: CellCommand | null
  /** 原样存储值，可能是相对路径（相对项目根） */
  cwd: string | null
  env: Record<string, string>
  env_files: string[]
  /** '#rrggbb' */
  border_color: string | null
  /** 毫秒 0..60000 */
  delay: number
  /** 启动 / 显示顺序（≥1，小的在前）；action 列表按它排序 */
  order: number
  /** 非 empty 时才有，对应 action 列表里的 id（term-grid:{link}:{file}:{cell}） */
  action_id: string | null
}

export type Group = {
  file: string
  name: string
  rows: number
  cols: number
  /** 非空表示该 .tg 文件解析失败：cells 为空，写操作会 409 */
  error: string | null
  cells: GroupCell[]
}

export type CellInput = {
  title: string
  command: CellCommand
  cwd?: string
  env?: Record<string, string>
  env_files?: string[]
  border_color?: string
  delay?: number
  order?: number
}

export type CellPatch = {
  title?: string
  command?: CellCommand | null
  cwd?: string
  env?: Record<string, string>
  env_files?: string[]
  border_color?: string | null
  delay?: number
  order?: number
}

/** 分组文件名（stem）：与后端一致。 */
export const GROUP_FILE_PATTERN = /^[a-z0-9][a-z0-9_-]*$/
export const CELL_TITLE_MAX = 50
export const CELL_DELAY_MAX = 60000
export const CELL_ORDER_MAX = 9999
/** 与 aione-termgrid 插件 BORDER_COLORS 一致的内置边框色。 */
export const CELL_BORDER_COLORS = [
  '#22c55e', // green
  '#3b82f6', // blue
  '#f59e0b', // amber
  '#ef4444', // red
  '#8b5cf6', // violet
  '#06b6d4', // cyan
  '#ec4899', // pink
  '#6366f1', // indigo
] as const
export const CELL_COLOR_PATTERN = /^#[0-9a-fA-F]{6}$/

export type CellFormTarget =
  | { mode: 'create'; group: Group }
  | { mode: 'edit'; group: Group; cell: GroupCell }
