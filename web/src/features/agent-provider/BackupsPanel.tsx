// web/src/features/agent-provider/BackupsPanel.tsx
import { useEffect, useMemo, useState } from 'react'
import { useAgents } from './hooks/useAgents'
import { useBackups, useBackupUsers, useManualBackup, useRestoreBackup } from './hooks/useBackups'
import type { Backup } from './types'
import { BACKUP_PAGE_DEFAULT_LIMIT } from './types'
import { Badge } from '../../components/ui/badge'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Pagination } from '../../components/ui/pagination'
import { useI18n } from '../../i18n'
import { pushToast } from '../../lib/toast'

const ALL_AGENTS = '__all__'
const ALL_USERS = '__all_users__'

/**
 * 把后端返回的 ISO 8601 时间（带纳秒 + 时区，例如
 * `2026-08-31T08:46:02.502506482+00:00`）格式化成 `YYYY-MM-DD HH:mm:ss`。
 * 用本地时区展示，便于用户一眼对应到本地时间。
 * 解析失败时回退原串，避免 UI 崩。
 */
function formatBackupTime(iso: string): string {
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return iso
  const pad = (n: number) => n.toString().padStart(2, '0')
  return (
    `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ` +
    `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
  )
}

/**
 * Agent id → Badge 色调。
 * 与 LLM 提供商 `protocolTone` 复用同一套 protocol-* 调色板，使 agent / provider
 * 两类实体的品牌色在 UI 上保持一致：Claude Code = Anthropic 橙、Codex = OpenAI 绿、
 * Gemini CLI = Gemini 蓝；不在白名单的（hermes / 自定义等）走中性灰。
 * id 不区分大小写以防后端大小写漂移；未匹配走 default 兜底，永不崩。
 */
function agentTone(agentId: string): 'protocol-anthropic' | 'protocol-openai' | 'protocol-gemini' | 'protocol-custom' | 'default' {
  const id = agentId.toLowerCase()
  if (id === 'claude-code' || id.startsWith('claude')) return 'protocol-anthropic'
  if (id === 'codex' || id.startsWith('codex')) return 'protocol-openai'
  if (id === 'gemini-cli' || id.startsWith('gemini')) return 'protocol-gemini'
  if (id === 'hermes') return 'protocol-custom'
  return 'default'
}

/**
 * 把 `backup.target_path` 拆成「目录 + 文件名」，给恢复确认弹窗分行展示。
 * 同时认 `/` 和 `\` 两种分隔符（后端目前只在类 Unix 上跑，Windows 分隔符纯属
 * 防御）；路径里没有分隔符时目录回退成 `.`，位于根下时目录显示 `/`。
 */
function splitTargetPath(path: string): { dir: string; file: string } {
  const idx = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'))
  if (idx < 0) return { dir: '.', file: path }
  const dir = path.slice(0, idx)
  return { dir: dir.length > 0 ? dir : '/', file: path.slice(idx + 1) }
}

export function BackupsPanel() {
  const { t } = useI18n()
  const { data: agents = [] } = useAgents()
  // 默认 "全部"：列出所有 agent 的备份。每行用 backup.agent_id 渲染 tag.
  const [agentId, setAgentId] = useState<string>(ALL_AGENTS)
  // 用户筛选 —— 默认 ALL_USERS (后端解释为"不过滤"). 历史 apply 出的
  // (agent, user) 备份按 user 维度归类时挑这里.
  const [targetUser, setTargetUser] = useState<string>(ALL_USERS)
  // 分页状态 —— 与后端 limit/offset 协商 (默认 50, 见 BACKUP_PAGE_DEFAULT_LIMIT)。
  const [pageIndex, setPageIndex] = useState(0)
  const limit = BACKUP_PAGE_DEFAULT_LIMIT
  const offset = pageIndex * limit
  const effectiveAgentId = agentId === ALL_AGENTS ? null : agentId
  // 当前 agent 范围内历史上出现过的 user 列表, 给 dropdown options 用.
  // 切到 ALL_USERS 后再拉一份"全表 distinct target_user".
  const { data: targetUsers = [] } = useBackupUsers(effectiveAgentId)
  const effectiveTargetUser = targetUser === ALL_USERS ? null : targetUser
  const { data: page, isFetching, isPlaceholderData } = useBackups(effectiveAgentId, {
    limit,
    offset,
    targetUser: effectiveTargetUser,
  })
  const backups = page?.items ?? []
  const total = page?.total ?? 0
  const restoreMut = useRestoreBackup()
  const manualBackupMut = useManualBackup()

  // 当前打开的预览弹窗对应的 backup。null 表示关闭。
  const [previewing, setPreviewing] = useState<Backup | null>(null)

  // agentId → display_name 的小索引；previewing 行要在弹窗里展示 agent 名。
  const agentNameById = useMemo(() => {
    const m = new Map<string, string>()
    for (const a of agents) m.set(a.id, a.display_name)
    return m
  }, [agents])

  // 切换 agent 后把 user filter 重置回 ALL_USERS —— 之前挑的具体 user
  // 在新 agent 下大概率不存在, dropdown 没这个 option 会卡在无值状态.
  useEffect(() => {
    setTargetUser(ALL_USERS)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agentId])

  // 切换 agent / targetUser 后, 当前 pageIndex 可能已经超出新 total 的范围
  // (比如切回"全部"前停在第 5 页, 切到单 agent 后该 agent 只有 30 条).
  // 拉回最后一页避免显示空白 + 永远 enabled 的 prev 按钮.
  useEffect(() => {
    if (total <= 0) {
      if (pageIndex !== 0) setPageIndex(0)
      return
    }
    const maxPage = Math.max(0, Math.ceil(total / limit) - 1)
    if (pageIndex > maxPage) setPageIndex(maxPage)
    // 只在 agentId / targetUser / total 变化时 reconcile, pageIndex 由用户主动改.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agentId, targetUser, total, limit])

  const closePreview = () => setPreviewing(null)

  const handleRestore = (b: Backup) => {
    restoreMut.mutate(
      { id: b.id, agentId: b.agent_id },
      {
        onSuccess: () => {
          pushToast('success', t('agentProvider.backups.restoreSuccess'))
          closePreview()
        },
        onError: (err) => {
          pushToast(
            'error',
            t('agentProvider.backups.restoreFailed', {
              error: err instanceof Error ? err.message : String(err),
            }),
          )
        },
      },
    )
  }

  return (
    <section className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <h2 className="text-lg font-semibold">{t('agentProvider.backups.title')}</h2>
          <Button className="h-8 px-2.5 text-xs"
            type="button"
            variant="secondary"
            onClick={() => manualBackupMut.mutate(undefined, {
              onSuccess: (result) => pushToast('success', t('agentProvider.backups.manualBackupSuccess', {
                saved: result.saved,
                skipped: result.skipped,
              })),
              onError: (error) => pushToast('error', t('agentProvider.backups.manualBackupFailed', {
                error: error instanceof Error ? error.message : String(error),
              })),
            })}
            disabled={manualBackupMut.isPending}
          >
            {manualBackupMut.isPending
              ? t('agentProvider.backups.manualBackupRunning')
              : t('agentProvider.backups.manualBackup')}
          </Button>
        </div>
        <div className="flex items-center gap-2">
          <label className="text-xs text-muted-foreground" htmlFor="backups-agent-select">
            Agent
          </label>
          <select
            id="backups-agent-select"
            value={agentId}
            onChange={(e) => setAgentId(e.target.value || ALL_AGENTS)}
            className="rounded-md border bg-background px-2 py-1 text-xs"
          >
            <option value={ALL_AGENTS}>{t('agentProvider.backups.allAgents')}</option>
            {agents.map((a) => (
              <option key={a.id} value={a.id}>
                {a.display_name}
              </option>
            ))}
          </select>
          {/* 用户筛选 —— dropdown options 来自 useBackupUsers(agent), 按当前
              agent 范围拉. ALL_USERS = 不过滤 (后端解释为 NULL). 永远展示
              这个 dropdown, 即便 options 为空 (后端没编译 / 404 / 没有任何
              备份都属于这一类) —— 只有"全部"一个选项用户也能立刻看到
              "这里有个用户筛选但暂时没数据", 比悄悄消失要好. */}
          <label
            className="text-xs text-muted-foreground"
            htmlFor="backups-user-select"
          >
            {t('agentProvider.backups.userLabel')}
          </label>
          <select
            id="backups-user-select"
            value={targetUser}
            onChange={(e) => setTargetUser(e.target.value || ALL_USERS)}
            className="rounded-md border bg-background px-2 py-1 text-xs"
          >
            <option value={ALL_USERS}>{t('agentProvider.backups.allUsers')}</option>
            {targetUsers.map((u) => (
              <option key={u} value={u}>
                {u}
              </option>
            ))}
          </select>
        </div>
      </div>

      {backups.length === 0 ? (
        <p className="text-xs text-muted-foreground">{t('agentProvider.common.empty')}</p>
      ) : (
        <ul className="space-y-2">
          {backups.map((b) => {
            const agentName = agentNameById.get(b.agent_id) ?? b.agent_id
            return (
              <li
                key={b.id}
                className="flex items-center justify-between rounded-md border p-2"
              >
                <div className="flex min-w-0 flex-col gap-1 text-xs">
                  <div className="flex flex-wrap items-center gap-2">
                    {/* Tag 样式展示该备份属于哪个 agent。"全部" 视图下尤其重要.
                        tone 按 agent id 映射到对应品牌色 (Anthropic/OpenAI/Gemini), 与
                        LLM 提供商协议 Badge 视觉对齐. */}
                    <Badge tone={agentTone(b.agent_id)}>{agentName}</Badge>
                    <span className="font-mono text-xs text-muted-foreground">
                      {b.role} · {b.format} · {formatBackupTime(b.created_at)}
                    </span>
                  </div>
                  <div className="text-xs text-muted-foreground">
                    {/* reason + target_user (多用户 apply 时, 每个用户名一份独立
                        备份) inline 在一行; target_user=null (legacy 单用户) 不显示 */}
                    <span>
                      {b.reason === 'manual'
                        ? t('agentProvider.backups.reasonManual')
                        : b.reason === 'restore'
                          ? t('agentProvider.backups.reasonRestore')
                          : b.reason === 'scheduled'
                            ? t('agentProvider.backups.reasonScheduled')
                            : t('agentProvider.backups.reasonSwitch')}
                    </span>
                    {b.target_user && (
                      <>
                        <span className="mx-1.5">·</span>
                        <span className="font-mono">{t('agentProvider.backups.targetUser', { user: b.target_user })}</span>
                      </>
                    )}
                  </div>
                </div>
                <Button className="h-8 px-2.5 text-xs"
                  type="button"
                  variant="outline"
                  onClick={() => setPreviewing(b)}
                  disabled={restoreMut.isPending}
                >
                  {t('agentProvider.backups.viewFile')}
                </Button>
              </li>
            )
          })}
        </ul>
      )}

      {/*
        分页器 sticky 在 section 滚动视口的底部 —— App.tsx 的 <main h-screen>
        已经把页面高度锁在浏览器视口, <section overflow-auto> 是滚动容器, header
        (sticky top-0) 钉顶 + 分页器 (sticky bottom-0) 钉底 = 视觉上中间滚.
        `bg-background` 防止后面 list 内容从下面"漏出来".
      */}
      <div className="sticky bottom-0 -mx-4 mt-2 border-t bg-background/95 px-4 py-3 backdrop-blur supports-[backdrop-filter]:bg-background/80">
        <Pagination
          page={pageIndex}
          limit={limit}
          total={total}
          onPageChange={setPageIndex}
          loading={isFetching && isPlaceholderData}
        />
      </div>

      <BackupPreviewDialog
        backup={previewing}
        agentName={
          previewing ? agentNameById.get(previewing.agent_id) ?? previewing.agent_id : ''
        }
        restoring={restoreMut.isPending}
        onClose={closePreview}
        onRestore={handleRestore}
      />
    </section>
  )
}

function BackupPreviewDialog({
  backup,
  agentName,
  restoring,
  onClose,
  onRestore,
}: {
  backup: Backup | null
  agentName: string
  restoring: boolean
  onClose: () => void
  onRestore: (b: Backup) => void
}) {
  const { t } = useI18n()
  // 弹窗打开时锁住：Dialog 组件仅靠 open prop 控制渲染，null 时整段不挂载。
  const open = backup !== null
  // 点「恢复此版本」后先进二次确认态：在底部操作按钮正上方展示目标用户 /
  // 目录 / 文件名，让用户在真正落盘前核对一遍。true 时 footer 换成
  // [提示块 + 取消 / 确定恢复]。
  const [confirming, setConfirming] = useState(false)

  // 换一条备份（含关闭时 backup=null）就退回预览态，避免上次留下的确认态
  // 被下一次打开继承 —— 组件本身常驻挂载，local state 不会自动重置。
  useEffect(() => {
    setConfirming(false)
  }, [backup?.id])

  // 恢复目标：新快照带 target_path，拆成目录 + 文件名分行展示；旧备份没有
  // 该字段，走 DB 基线兼容路径，用另一段文案说明。
  const target = backup?.target_path ? splitTargetPath(backup.target_path) : null
  // 快照当时文件不存在 → 后端 restore 会删除目标文件，必须显式警告。
  const willDelete = backup?.file_state === 'absent'

  return (
    <Dialog
      open={open}
      title={
        confirming
          ? t('agentProvider.backups.restoreConfirmTitle')
          : t('agentProvider.backups.viewFileTitle')
      }
      onClose={onClose}
      className="max-w-3xl"
      // 弹窗整体不滚动：body 自己是 flex 列 + overflow-hidden，顶部元信息行
      // 固定，只有下面那块文件内容 (min-h-0 flex-1 overflow-auto) 滚。
      bodyClassName="flex min-h-0 flex-col gap-3 overflow-hidden"
      footer={
        confirming ? (
          // 确认提示浮在操作按钮正上方 —— 和按钮同处 footer 这块固定区域，
          // 视线不用在弹窗顶部和底部之间来回跳。footer 变高时 body 相应缩短，
          // 文件内容照旧滚动，不会被提示压住或遮住。
          <div className="flex w-full flex-col gap-3">
            {backup && (
              <div className="space-y-2 rounded-md border border-amber-400/40 bg-amber-500/10 p-3">
                <p className="text-xs font-medium text-foreground">
                  {t('agentProvider.backups.restoreConfirmIntro')}
                </p>
                <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-xs">
                  <dt className="text-muted-foreground">
                    {t('agentProvider.backups.restoreConfirmUser')}
                  </dt>
                  <dd className="break-all font-mono text-foreground">
                    {backup.target_user ?? t('agentProvider.backups.restoreConfirmUserUnknown')}
                  </dd>
                  {target && (
                    <>
                      <dt className="text-muted-foreground">
                        {t('agentProvider.backups.restoreConfirmDir')}
                      </dt>
                      <dd className="break-all font-mono text-foreground">{target.dir}</dd>
                      <dt className="text-muted-foreground">
                        {t('agentProvider.backups.restoreConfirmFile')}
                      </dt>
                      <dd className="break-all font-mono text-foreground">{target.file}</dd>
                    </>
                  )}
                </dl>
                {!target && (
                  <p className="text-xs text-muted-foreground">
                    {t('agentProvider.backups.restoreConfirmNoPath', {
                      agent: agentName,
                      role: backup.role,
                    })}
                  </p>
                )}
                {willDelete && (
                  <p className="text-xs font-medium text-destructive">
                    {t('agentProvider.backups.restoreConfirmAbsent')}
                  </p>
                )}
                <p className="text-xs font-medium text-foreground">
                  {t('agentProvider.backups.restoreConfirmQuestion')}
                </p>
              </div>
            )}
            <div className="flex items-center justify-end gap-2">
              <Button className="h-8 px-2.5 text-xs"
                type="button"
                variant="outline"
                onClick={() => setConfirming(false)}
                disabled={restoring}
              >
                {t('agentProvider.common.cancel')}
              </Button>
              <Button className="h-8 px-2.5 text-xs"
                type="button"
                onClick={() => backup && onRestore(backup)}
                disabled={restoring}
              >
                {restoring
                  ? t('agentProvider.backups.restoring')
                  : t('agentProvider.backups.restoreConfirmSubmit')}
              </Button>
            </div>
          </div>
        ) : (
          <>
            <Button className="h-8 px-2.5 text-xs"
              type="button"
              variant="outline"
              onClick={onClose}
              disabled={restoring}
            >
              {t('agentProvider.common.cancel')}
            </Button>
            <Button className="h-8 px-2.5 text-xs"
              type="button"
              onClick={() => setConfirming(true)}
              disabled={restoring || !backup}
            >
              {t('agentProvider.backups.restore')}
            </Button>
          </>
        )
      }
    >
      {backup && (
        <>
          <div className="flex flex-none flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <Badge tone={agentTone(backup.agent_id)}>{agentName}</Badge>
            <span className="font-mono">
              {backup.role} · {backup.format} · {formatBackupTime(backup.created_at)}
            </span>
            <span>
              {backup.reason === 'manual'
                ? t('agentProvider.backups.reasonManual')
                : backup.reason === 'restore'
                  ? t('agentProvider.backups.reasonRestore')
                  : backup.reason === 'scheduled'
                    ? t('agentProvider.backups.reasonScheduled')
                    : t('agentProvider.backups.reasonSwitch')}
            </span>
            {backup.target_user && (
              <span className="font-mono">
                · {t('agentProvider.backups.targetUser', { user: backup.target_user })}
              </span>
            )}
          </div>

          {backup.content ? (
            <pre className="min-h-0 flex-1 overflow-auto whitespace-pre-wrap rounded-md border border-border bg-slate-950 p-3 font-mono text-xs text-slate-300">
              {backup.content}
            </pre>
          ) : (
            <p className="flex-none text-xs text-muted-foreground">
              {t('agentProvider.backups.previewEmpty')}
            </p>
          )}
        </>
      )}
    </Dialog>
  )
}