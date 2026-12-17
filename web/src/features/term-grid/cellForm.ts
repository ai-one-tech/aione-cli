import {
  CELL_COLOR_PATTERN,
  CELL_DELAY_MAX,
  CELL_ORDER_MAX,
  CELL_TITLE_MAX,
  type CellCommand,
  type CellInput,
  type CellPatch,
  type GroupCell,
} from './types'

export type EnvRow = { id: number; key: string; value: string }

/** CellFormDialog 的表单状态；文本字段保持原样，提交时再 trim / 转换。 */
export type CellFormState = {
  title: string
  command: { default: string; win32: string; darwin: string; linux: string }
  cwd: string
  env: EnvRow[]
  envFiles: string[]
  /** '' = 不设置颜色 */
  borderColor: string
  delay: string
  /** '' = 新增时沿用槽位自带顺序 */
  order: string
}

let rowSeq = 0
export function nextRowId() {
  rowSeq += 1
  return rowSeq
}

export function emptyCellForm(): CellFormState {
  return {
    title: '',
    command: { default: '', win32: '', darwin: '', linux: '' },
    cwd: '',
    env: [],
    envFiles: [],
    borderColor: '',
    delay: '0',
    order: '',
  }
}

export function cellToForm(cell: GroupCell): CellFormState {
  return {
    title: cell.title,
    command: {
      default: cell.command?.default ?? '',
      win32: cell.command?.win32 ?? '',
      darwin: cell.command?.darwin ?? '',
      linux: cell.command?.linux ?? '',
    },
    cwd: cell.cwd ?? '',
    env: Object.entries(cell.env).map(([key, value]) => ({ id: nextRowId(), key, value })),
    envFiles: [...cell.env_files],
    borderColor: cell.border_color ?? '',
    delay: String(cell.delay),
    order: String(cell.order),
  }
}

export type CellFormErrorKey =
  | 'termGrid.cell.errTitle'
  | 'termGrid.cell.errCommand'
  | 'termGrid.cell.errColor'
  | 'termGrid.cell.errDelay'
  | 'termGrid.cell.errOrder'
  | 'termGrid.cell.errEnvKey'

/** 与后端约束一致；返回 i18n 键，通过则返回 null。 */
export function validateCellForm(form: CellFormState): CellFormErrorKey | null {
  const title = form.title.trim()
  if (title.length < 1 || Array.from(title).length > CELL_TITLE_MAX) return 'termGrid.cell.errTitle'
  if (!form.command.default.trim()) return 'termGrid.cell.errCommand'
  if (form.borderColor && !CELL_COLOR_PATTERN.test(form.borderColor)) return 'termGrid.cell.errColor'
  const delay = Number(form.delay.trim() === '' ? '0' : form.delay)
  if (!Number.isInteger(delay) || delay < 0 || delay > CELL_DELAY_MAX) return 'termGrid.cell.errDelay'
  if (form.order.trim() !== '') {
    const order = Number(form.order)
    if (!Number.isInteger(order) || order < 1 || order > CELL_ORDER_MAX) return 'termGrid.cell.errOrder'
  }
  for (const row of form.env) {
    const empty = !row.key.trim()
    if (empty && !row.value.trim()) continue
    if (empty || row.key.includes('=')) return 'termGrid.cell.errEnvKey'
  }
  return null
}

function toCommand(form: CellFormState): CellCommand {
  const command: CellCommand = { default: form.command.default }
  if (form.command.win32.trim()) command.win32 = form.command.win32
  if (form.command.darwin.trim()) command.darwin = form.command.darwin
  if (form.command.linux.trim()) command.linux = form.command.linux
  return command
}

function toEnv(rows: EnvRow[]): Record<string, string> {
  const env: Record<string, string> = {}
  for (const row of rows) {
    const key = row.key.trim()
    if (key) env[key] = row.value
  }
  return env
}

function toEnvFiles(files: string[]): string[] {
  return files.map((file) => file.trim()).filter(Boolean)
}

function toDelay(raw: string): number {
  return raw.trim() === '' ? 0 : Number(raw)
}

export function buildCellInput(form: CellFormState): CellInput {
  const input: CellInput = { title: form.title.trim(), command: toCommand(form) }
  if (form.cwd.trim()) input.cwd = form.cwd.trim()
  const env = toEnv(form.env)
  if (Object.keys(env).length > 0) input.env = env
  const envFiles = toEnvFiles(form.envFiles)
  if (envFiles.length > 0) input.env_files = envFiles
  if (form.borderColor) input.border_color = form.borderColor
  const delay = toDelay(form.delay)
  if (delay > 0) input.delay = delay
  if (form.order.trim() !== '') input.order = Number(form.order)
  return input
}

function sameStringRecord(a: Record<string, string>, b: Record<string, string>) {
  const ak = Object.keys(a)
  return ak.length === Object.keys(b).length && ak.every((key) => b[key] === a[key])
}

function sameList(a: string[], b: string[]) {
  return a.length === b.length && a.every((value, index) => value === b[index])
}

/** 只包含相对原 cell 发生变化的字段；没有变化时返回空对象。 */
export function buildCellPatch(form: CellFormState, original: GroupCell): CellPatch {
  const patch: CellPatch = {}
  const title = form.title.trim()
  if (title !== original.title) patch.title = title

  const command = toCommand(form)
  const before = original.command
  if (
    !before ||
    before.default !== command.default ||
    (before.win32 ?? '') !== (command.win32 ?? '') ||
    (before.darwin ?? '') !== (command.darwin ?? '') ||
    (before.linux ?? '') !== (command.linux ?? '')
  ) {
    patch.command = command
  }

  const cwd = form.cwd.trim()
  if (cwd !== (original.cwd ?? '')) patch.cwd = cwd

  const env = toEnv(form.env)
  if (!sameStringRecord(env, original.env)) patch.env = env

  const envFiles = toEnvFiles(form.envFiles)
  if (!sameList(envFiles, original.env_files)) patch.env_files = envFiles

  if (form.borderColor !== (original.border_color ?? '')) {
    patch.border_color = form.borderColor || null
  }

  const delay = toDelay(form.delay)
  if (delay !== original.delay) patch.delay = delay

  const order = form.order.trim() === '' ? original.order : Number(form.order)
  if (order !== original.order) patch.order = order
  return patch
}

function isAbsolutePath(path: string) {
  return path.startsWith('/') || path.startsWith('~') || /^[A-Za-z]:[\\/]/.test(path)
}

/** cwd 的浏览起点：绝对路径直接用；相对路径相对项目根。 */
export function pickerStart(cwd: string, projectPath: string) {
  const value = cwd.trim()
  if (!value || value === '.') return projectPath
  if (isAbsolutePath(value)) return value
  return `${projectPath.replace(/[\\/]$/, '')}/${value.replace(/^\.\//, '')}`
}

/** 选中项目根内的目录时存相对路径（与 .tg 手写习惯一致），否则存绝对路径。 */
export function toStoredCwd(picked: string, projectPath: string) {
  const root = projectPath.replace(/[\\/]+$/, '')
  if (picked === root) return '.'
  if (picked.startsWith(`${root}/`)) return picked.slice(root.length + 1)
  return picked
}
