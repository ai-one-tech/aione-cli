# 安装日志弹窗 + 跨刷新持久化 设计

**Date**: 2026-08-29
**Status**: Approved
**Scope**: agent-provider 模块的 install/upgrade 流程

---

## 目标

让用户能直观地看到安装/升级的实时进度，并把"安装中"这个状态做成服务端权威的、可跨页面刷新恢复的状态。

具体行为：
1. 点击「安装」或「升级」按钮 → 立刻弹出 dialog，dialog 内实时显示后台子进程的 stdout/stderr。
2. 同一 agent 在 install/upgrade 尚未结束时，重复点击按钮不会启动第二个进程。
3. 页面刷新后，按钮仍显示「安装中」（从服务端权威状态恢复）。
4. 安装/升级完成后，按钮自动切回「升级」（安装成功的）/ 显示失败标识（升级失败）；dialog 也自动更新状态徽标。
5. dialog 提供「停止安装」按钮（已存在 `POST /api/action-runs/:id/stop`）。
6. 同一时刻只允许一个安装 dialog。

---

## 设计

### 一、Backend（Rust）

#### 1. `src/agent_provider/installations.rs`

**`trigger_install` 改造**：
- 在执行 `runs.run` 之前，先查 `ap_installations` 是否已有同 `agent_id` + `kind` 且 `status='running'` 的记录
  - 如果有，**直接返回该记录**（同时把已有的 `action_run_id` 带回来），不再调用 `runs.run`，避免多份 `npm install -g` 并行
- spawn 一个 `tokio::spawn` 后台 task `status_watcher`：
  - 每 1s 轮询 `runs.get(action_run_id).await.meta.status`
  - 当 status 进入终态（Exited/Failed/Stopped/Abandoned）时：
    - 调用 `mark_finished(db, installation_id, status_string, finished_at)`
    - 在 `ap_installations` 表写入 `status` 与 `finished_at`
  - 退出 task
- `mark_finished` 是新公开函数，写 `update ap_installations set status=?2, finished_at=?3 where id=?1`

**新增 `list_installations(db, agent_id)`**（已存在但路由未挂），按 `started_at desc` 返回该 agent 全部 installation（含历史）。

#### 2. `src/agent_provider/api.rs`

新增路由：

```rust
.route("/api/agent-provider/agents/:id/installations", get(list_installations))
```

handler：

```rust
async fn list_installations(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<Installation>>, StatusCode> {
    installations::list_installations(&s.inner.db, &id)
        .map(Json)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
```

#### 3. 数据契约

- 后端写入 `ap_installations.status` 的合法值：`running | success | failed | stopped`
- `finished_at` 仅在终态写入（仍可为 null 表示 running）

---

### 二、Frontend（React）

#### 1. `web/src/features/agent-provider/types.ts`

扩展 `Installation.status`：

```ts
status: 'running' | 'success' | 'failed' | 'stopped'
```

（去掉原先的注释 "Rust only writes 'running'"）

#### 2. `web/src/features/agent-provider/api.ts`

新增：

```ts
listInstallations: (agentId: string) =>
  api<Installation[]>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/installations`),
```

#### 3. `web/src/features/agent-provider/hooks/useAgents.ts`

新增 `useInstallations(agentId)`：
- `queryKey: agentKeys.installations(agentId)`
- `queryFn: () => agentProviderApi.listInstallations(agentId)`
- `refetchInterval` 动态：
  - 当 data 中任意 `status === 'running'` 时，每 2000ms 重拉
  - 全部进入终态后，停止轮询（react-query 的 `refetchInterval` 可以从回调返回 `false` 暂停）

派生 `useActiveInstallation(agentId)`：
- 返回 `{ installation: Installation | null }`，即 `installations.find(i => i.status === 'running')` 的最新值

`agentKeys` 增加 `installations: (id) => [...agentKeys.all, id, 'installations']`

#### 4. `web/src/features/agent-provider/AgentsPanel.tsx`

新增单例 state：

```ts
const [openInstall, setOpenInstall] = useState<{ agent: Agent; installation: Installation } | null>(null)
```

按钮三态（针对 builtin agent 且 `installed_version` 不存在时）：

| 状态条件 | 按钮文案 | 点击行为 |
|---|---|---|
| 无 `installed_version` 且无 active installation | "安装" | `installMut.mutate(a.id)`，`onSuccess(data)` 拿到后端返回的 installation 后 `setOpenInstall({ agent: a, installation: data })` |
| 无 `installed_version` 但 active installation 存在 | "安装中" | **不 mutate**，直接 `setOpenInstall({ agent: a, installation: activeInstallation })` |
| 有 `installed_version` | "升级" | `upgradeMut.mutate(a.id)`，`onSuccess` 同上打开弹窗（用 upgrade installation） |

`installMut` 与 `upgradeMut` 共用 `onSuccess` 钩子：

```ts
onSuccess: (data) => {
  // data = Installation
  qc.invalidateQueries({ queryKey: agentKeys.all })
  qc.invalidateQueries({ queryKey: agentKeys.installations(agent.id) })
  setOpenInstall({ agent, installation: data })
}
```

弹窗渲染（始终渲染，靠 `openInstall` 控制显示）：

```tsx
<InstallationDialog
  agent={openInstall?.agent}
  installation={openInstall?.installation}
  open={openInstall !== null}
  onClose={() => setOpenInstall(null)}
/>
```

#### 5. `web/src/features/agent-provider/InstallationDialog.tsx`（新文件）

Props：`{ agent: Agent; installation: Installation; open: boolean; onClose: () => void }`

**初始日志加载**：
- dialog 打开 + installation.status === 'running' 时：
  - 调 `actionRunsApi.getActionRunLogs(runId, { limit: 2000 })` 拿历史
  - 合并成 `LogLine[]`（带 `seq`, `created_at`, `stream`, `data`）
- 如果 installation 已经处于终态，直接展示后端给的 logs（不再实时）

**Realtime 订阅**（仅 status === 'running' 时启用）：
- `useRealtimeTopic<ActionRunSnapshot[]>('action_runs', handlers, enabled)`
- handlers.delta：从 delta 中找 `meta.action_id === 'ap-install-' + agent.id` 且 `meta.id === installation.action_run_id` 的 run
- 解析其 `logs[]` 追加到本地 `lines`
- 解析 `meta.status`：进入终态时把 `installation.status` 切换，并触发一次 `qc.invalidateQueries(['action-runs'])` 让 react-query 重拉 status（防止状态在 dialog 外不同步）

**渲染**：
- 用 `web/src/components/ui/dialog.tsx` 的 `Dialog` 组件
- `title` = `${agent.display_name} · ${t(statusLabel)}`
- body：scrollable `<div ref={logRef}>`，逐行渲染 `lines`：
  - stdout 用 `text-foreground`
  - stderr 用 `text-destructive`
  - 用 `stripAnsi` 去掉 ANSI 控制符
- 自动滚到底：参考 `web/src/features/actions/ActionLogsDialog.tsx` 的 `stickToBottomRef` 模式
- footer：
  - 左侧 status 徽标（running 显示 spinner，终态显示文字 + 颜色）
  - 右侧：`停止` 按钮（仅 `installation.status === 'running'` 可见，调用 `actionRunsApi.stopActionRun(runId)`）+ `关闭` 按钮

**dialog 关闭语义**：
- 仅 `onClose()` 把 `openInstall` 置 null；安装仍在后台跑，下次点按钮还能再打开 dialog

#### 6. `web/src/features/agent-provider/api.ts` 复用

- 日志：`actionRunsApi.getActionRunLogs`（已存在）
- 停止：`actionRunsApi.stopActionRun`（已存在）

#### 7. i18n

`web/src/i18n/locales/zh-CN/agent-provider.json` 新增：

```json
{
  "agentProvider": {
    "agents": {
      "installing": "安装中"
    },
    "installations": {
      "title": "安装日志",
      "status": {
        "running": "正在安装",
        "success": "安装成功",
        "failed": "安装失败",
        "stopped": "已停止"
      },
      "stop": "停止安装",
      "close": "关闭",
      "empty": "暂无日志"
    }
  }
}
```

---

## 关键设计决策

- **幂等性靠后端守护**：用户在 button 上做了"已 running 不重复启动"的兜底，但后端 `trigger_install` 也做同样的检查，防前端被绕过（curl、MCP、外部脚本）
- **status worker 用 tokio::spawn 而非 broadcast 订阅**：保持 installations 模块不依赖 action_runs 内部事件总线；轮询 1s 在「罕见长任务」场景完全可接受（npm install -g 也就几秒到几分钟），代码简单
- **轮询而非 SSE 全量推送**：installation 是低频事件（一次安装最多一条记录），2s 轮询开销忽略；用现有 realtime WS 反而要订阅全量 action_runs 主题过滤，复杂度更高
- **单例弹窗**：用户已确认接受
- **首屏历史 + 实时 tail**：复用现有 `useLogPagination` hook（`web/src/lib/useLogPagination.ts`），参照 `ActionLogsDialog` 的混合模式
- **Realtime 通道说明**：项目里"实时推送"是 WebSocket（`/api/realtime`，单一端点替换旧的 5 条 SSE，见 `src/realtime.rs:494` 注释）。前端通过 `useRealtime` / `useRealtimeTopic` 抽象使用，本文档后续写"SSE"都指这套机制。

---

## 关键 API 函数引用（spec 实现阶段须沿用）

后端已有，前端通过 `web/src/lib/api.ts` 的 `actionRunsApi`（或类似聚合对象）暴露：
- `getActionRunLogs(runId, { limit, beforeCreatedAt })` → `GET /api/action-runs/:id/logs` → `RunLogSlice { stdout_lines, stderr_lines, total_lines, has_more }`
- `stopActionRun(runId)` → `POST /api/action-runs/:id/stop`

实现阶段以 `web/src/lib/api.ts` 实际导出名为准。如不存在聚合对象，则按现有调用模式新增 `agentProviderApi.getActionRunLogs` / `stopActionRun`。

---

## 触及的文件清单

**Rust（2 文件）**：
- `src/agent_provider/installations.rs`
- `src/agent_provider/api.rs`

**Web（5 文件 + 1 i18n）**：
- `web/src/features/agent-provider/api.ts`
- `web/src/features/agent-provider/types.ts`
- `web/src/features/agent-provider/hooks/useAgents.ts`
- `web/src/features/agent-provider/AgentsPanel.tsx`
- `web/src/features/agent-provider/InstallationDialog.tsx`（新）
- `web/src/i18n/locales/zh-CN/agent-provider.json`

---

## 测试计划

### 后端
1. 单元测试 `trigger_install_idempotent_when_already_running`：连续两次 `trigger_install` 同一个 agent_id+kind，只产生 1 个 action run
2. 单元测试 `mark_finished_writes_status_and_finished_at`：模拟 worker 调 `mark_finished`，验证 `ap_installations.status` 写入
3. 集成测试（手测）：手动触发 install，等终态后 `sqlite3 ... 'select status, finished_at from ap_installations order by started_at desc limit 1'`

### 前端
1. UI 手测：
   - 首次点击安装 → 弹窗立即出现，看到日志流入
   - 弹窗打开时再点同一按钮 → 不重新 mutate，dialog 状态保持
   - 刷新页面 → 按钮显示「安装中」，再次点击 → 重新打开弹窗，看到完整日志
   - 弹窗内点「停止」→ 状态变 stopped，按钮恢复「安装」（无 installed_version 时）
2. 安装完成 → dialog 自动更新 status badge；下次刷新后按钮恢复原状

---

## 不在范围内

- 删除安装历史记录
- 并发安装不同 agent 的并行弹窗
- 安装失败时的自动重试
- 把 `ap_installations` 状态变化也通过 realtime 推送给其它面板（只在本模块内通过轮询恢复）
