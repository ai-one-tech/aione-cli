import { useCallback, useEffect, useRef, useState } from 'react'
import Play from 'lucide-react/dist/esm/icons/play'
import Square from 'lucide-react/dist/esm/icons/square'
import { Button } from '../../components/ui/button'
import { Textarea } from '../../components/ui/textarea'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '../../components/ui/table'
import { useI18n } from '../../i18n'
import { type SqlQueryResult, runSqlQuery } from '../../lib/api'

const EXAMPLE_SQL =
  "SELECT id, command_id, pid, state\nFROM runs\nWHERE state = 'abandoned'\nORDER BY started_at DESC\nLIMIT 50"

const MAX_CELL_CHARS = 200

/**
 * 后端的结果行数上限，仅用于渲染「结果已截断」提示里的数字。
 * 必须与 `src/db.rs::SQL_MAX_ROWS` 保持一致；是否截断由后端的
 * `truncated` 标记决定，这里不参与任何判断逻辑。
 */
const SQL_MAX_ROWS = 1000

const LAST_SQL_STORAGE_KEY = 'aione-cli.local-tools.last-sql'

function loadLastSql(): string {
  if (typeof window === 'undefined') return ''
  try {
    return window.localStorage.getItem(LAST_SQL_STORAGE_KEY) ?? ''
  } catch {
    return ''
  }
}

function saveLastSql(value: string): void {
  if (typeof window === 'undefined') return
  try {
    window.localStorage.setItem(LAST_SQL_STORAGE_KEY, value)
  } catch {
    // 忽略存储失败（隐私模式、配额超限等），不影响执行流程。
  }
}

/**
 * 本地工具 → SQL 执行：只读 SELECT/WITH 查询 aione 数据库，
 * 结果用 Table 组件渲染。SQL 校验由后端完成（双层：正则白名单 +
 * PRAGMA query_only），前端只负责 UI 状态。
 */
export function SqlQueryTool() {
  const { t } = useI18n()
  const [sql, setSql] = useState<string>(() => loadLastSql())
  const [running, setRunning] = useState(false)
  const [result, setResult] = useState<SqlQueryResult | null>(null)
  const [error, setError] = useState<string | null>(null)
  const abortRef = useRef<AbortController | null>(null)

  useEffect(() => () => abortRef.current?.abort(), [])

  // 任何对 SQL 输入框的编辑都实时同步到本地存储，
  // 下次打开 SQL 执行工具时会自动回填最后一次输入的内容。
  useEffect(() => {
    saveLastSql(sql)
  }, [sql])

  const execute = useCallback(async () => {
    const trimmed = sql.trim()
    if (!trimmed) {
      setError(t('localTools.sql.empty'))
      return
    }
    abortRef.current?.abort()
    const ctrl = new AbortController()
    abortRef.current = ctrl

    setRunning(true)
    setError(null)
    setResult(null)
    try {
      const data = await runSqlQuery(trimmed, ctrl.signal)
      setResult(data)
    } catch (err) {
      if ((err as { name?: string }).name === 'AbortError') return
      setResult(null)
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      if (abortRef.current === ctrl) abortRef.current = null
      setRunning(false)
    }
  }, [sql, t])

  const cancel = useCallback(() => {
    const ctrl = abortRef.current
    if (!ctrl) return
    ctrl.abort()
    // 立刻恢复 UI 状态，不等异步 fetch 解析；请求回来时 name === 'AbortError'
    // 的分支会直接 return，不会污染 result / error。
    setRunning(false)
  }, [])

  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
      if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
        e.preventDefault()
        void execute()
      }
    },
    [execute],
  )

  return (
    <div className="space-y-3">
      <header className="space-y-1">
        <h3 className="text-xs font-medium">{t('localTools.sql.title')}</h3>
        <p className="text-xs text-muted-foreground">
          {t('localTools.sql.description')}
        </p>
      </header>

      <Textarea
        value={sql}
        onChange={(e) => setSql(e.target.value)}
        onKeyDown={handleKeyDown}
        placeholder={EXAMPLE_SQL}
        className="min-h-[140px] font-mono text-xs"
        spellCheck={false}
      />

      <div className="flex items-center gap-2">
        {running ? (
          <Button className="h-8 px-2.5 text-xs" onClick={cancel} variant="destructive">
            <Square className="mr-1.5 h-3.5 w-3.5" />
            {t('localTools.sql.stop')}
          </Button>
        ) : (
          <Button className="h-8 px-2.5 text-xs" onClick={execute} disabled={!sql.trim()}>
            <Play className="mr-1.5 h-3.5 w-3.5" />
            {t('localTools.sql.run')}
          </Button>
        )}
        <span className="text-xs text-muted-foreground">Ctrl+Enter</span>
      </div>

      {error && (
        <div className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">
          {error}
        </div>
      )}

      {result && (
        <ResultPanel result={result} />
      )}
    </div>
  )
}

function ResultPanel({ result }: { result: SqlQueryResult }) {
  const { t } = useI18n()
  const { columns, rows, row_count, truncated, elapsed_ms } = result
  return (
    <div className="space-y-2">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
        <span>{t('localTools.sql.elapsed', { ms: elapsed_ms })}</span>
        <span>·</span>
        <span>{t('localTools.sql.rowCount', { count: row_count })}</span>
        <span>·</span>
        <span>{t('localTools.sql.columnCount', { count: columns.length })}</span>
        {truncated && (
          <>
            <span>·</span>
            <span className="text-amber-600">
              {t('localTools.sql.truncated', { limit: SQL_MAX_ROWS })}
            </span>
          </>
        )}
      </div>

      <div className="rounded-md border">
        <Table>
          <TableHeader>
            <TableRow>
              {columns.map((col, i) => (
                <TableHead key={`${col}-${i}`}>
                  {col || t('localTools.sql.unnamedColumn', { index: i + 1 })}
                </TableHead>
              ))}
            </TableRow>
          </TableHeader>
          <TableBody>
            {rows.length === 0 ? (
              <TableRow>
                <TableCell
                  colSpan={Math.max(columns.length, 1)}
                  className="text-center text-xs text-muted-foreground"
                >
                  {t('localTools.sql.noRows')}
                </TableCell>
              </TableRow>
            ) : (
              rows.map((row, rowIdx) => (
                <TableRow key={rowIdx}>
                  {columns.map((_, colIdx) => (
                    <TableCell
                      key={colIdx}
                      className="font-mono text-xs whitespace-nowrap"
                    >
                      {renderCell(row[colIdx])}
                    </TableCell>
                  ))}
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>
      </div>
    </div>
  )
}

function renderCell(value: string | number | boolean | null | undefined) {
  if (value === null || value === undefined) {
    return <span className="text-muted-foreground">NULL</span>
  }
  if (typeof value === 'boolean') return value ? 'true' : 'false'
  if (typeof value === 'number') return String(value)
  const text = String(value)
  if (text.length > MAX_CELL_CHARS) {
    return (
      <span title={text}>
        {text.slice(0, MAX_CELL_CHARS)}
        <span className="text-muted-foreground">…</span>
      </span>
    )
  }
  return text
}
