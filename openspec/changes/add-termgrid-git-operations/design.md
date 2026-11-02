## Context

动机与范围参见 proposal.md - Why / What Changes。本节仅记录影响方案选择的现状约束：

- 后端已有成熟的「manager + 广播」范式：`TermGridManager`、action 运行管理等普遍采用 `Arc<RwLock<...>>` 持有共享状态，配合 `broadcast` 向实时层推送事件（见 `src/term_grid.rs`、`src/realtime.rs`）。git 仓库池应沿用同一范式，而非另造一套。
- 写操作的「执行 + 日志 + 实时推送」基础设施已存在于 `action_runs`（日志流、实时事件、历史）。git 写操作应作为其消费者接入，而非新建日志通道。
- cell 的工作目录由 `resolve_cell_cwd` 决定：默认即 link 的项目根，仅显式配置 `cwd` 时才指向子目录（见 `src/term_grid.rs`）。因此「同一 link 下多数 cell 共享同一仓库」是常态，这正是仓库池去重的直接动因。
- 现有 `src/credentials.rs` 存的是**操作系统用户名/密码**（用于以某 OS 用户身份运行 Action，底层走 `su`/`dscl`），与 git 远程认证无关，不可复用。
- 项目当前后端无任何 git 调用（全新能力）。

## Goals / Non-Goals

**Goals:**
- 仓库作为一等抽象（repo root 为 key），cell 只是关联者；读/写都以仓库为单位去重与串行。
- 读路径：自动、异步、去重、带节流与失败降级，永不阻塞 UI、永不挂起。
- 写路径：同步、per-repo 串行、复用既有日志流、原始错误透传。
- 后端/前端各自独立成模块，git 作为可复用组件嵌入 cell，不占导航 tab。
- 为未来「仓库管理列表页」预留数据结构（关联者含类型字段），但本次不实现该页面。

**Non-Goals:**
- 不做任何凭证管理/存储（完全依赖本地 git 凭据）。
- 不实现 merge 冲突的图形化解决、不做 rebase/cherry-pick 等高级操作、不做逐行 diff 编辑器（第一版「简版」）。
- 不实现独立的仓库管理导航页（仅预留字段）。
- 不做定时轮询刷新（见 Decisions）。

## Decisions

### D1. 以 repo root 绝对路径为池 key，用 `git rev-parse --show-toplevel` 解析
- **为什么**：git 自身能正确处理 worktree、submodule、`GIT_DIR`、符号链接等边界；手写向上遍历 `.git` 容易在这些场景出错。
- **备选**：手写从 cwd 逐级向上找 `.git` 目录 —— 被否，边界场景脆弱。

### D2. 仓库池为后端内存注册表 `GitRepoRegistry`，沿用 `Arc<RwLock>` + broadcast
- **结构**：`key = repo_root(PathBuf)` → `RepoState { branch, upstream, ahead, behind, dirty_count, last_fetch_at, refreshing, last_error }` + `associators: Vec<{ id, name, kind }>`。
- **为什么**：与 `TermGridManager` 一致，实时推送直接走现有 `realtime` 广播；关联者随 cell 列表变化而重算。
- **备选**：持久化到 DB —— 本次不需要（状态是易失的运行时视图，重算成本低），仅为未来管理页预留结构而非落库。

### D3. 读路径：异步任务按 repo 去重排队，自动 fetch + 节流 + 降级
- 刷新触发点：进入 TermGrid 页 / 切换 link / 打开详情面板 / 写操作完成后。
- 去重：同一轮次对每个唯一 repo 只排一个刷新任务；`refreshing` 标志防重入。
- 节流：`last_fetch_at` + 时间窗口（建议默认 60s，实现为常量/可配置），窗口内复用结果不再 fetch。
- 非交互 fetch：`GIT_TERMINAL_PROMPT=0` + `GIT_SSH_COMMAND="ssh -o BatchMode=yes -o ConnectTimeout=<n>"`，确保缺凭据/网络不可达时快速失败而非挂起。
- 降级：fetch 失败时保留本地可算字段，`behind` 置为「不可用」，记录 `last_error` 供 UI 提示，但不阻断。
- **为什么不定时轮询**：频繁 `git fetch` 的网络与认证开销高、噪音大；「进场 + 写后 + 手动」三类触发已覆盖日常。

### D4. 写路径：per-repo 串行锁，复用 `action_runs` 承载输出
- 每个 repo 一把异步串行锁（如 `Mutex`/信号量），保证同仓库写操作不并发；关联 cell 的按钮据 `refreshing`/`writing` 标志统一置灰。
- commit/push/pull/fetch 作为一次「运行」接入 `action_runs` 日志流，进度与输出走现有实时推送；失败时原始 stderr 原样进日志并回传前端。
- 写完统一对该 repo 刷新一次并广播。
- **备选**：为 git 新建独立日志通道 —— 被否，重复造轮子且前端要再接一套实时订阅。

### D5. 本地·远程差异用「分叉点」单一视图呈现
- 以 `@{u}...HEAD` 的对称差集划分三段：↓ 远程未拉取（`HEAD..@{u}`）、↑ 本地未推送（`@{u}..HEAD`）、已同步（共同祖先之前）。
- **为什么**：比「本地 log + 远程 log 两个独立列表」更直观，一眼看清谁领先谁落后。
- **备选**：并排双 log —— 被否，用户需自行心算差异。

### D6. 认证：零管理，全部委托本地 git 凭据
- 不存 token、不做认证 UI；读写一律非交互执行（见 D3 的环境变量）。
- **为什么**（Linus 第二问「有没有更简单的做法」）：用户命令行能 push 的仓库这里就能 push，不能的报一模一样的原始错误；自管凭证是独立的大坑，第一版不碰。

### D7. 待定默认值（可在实现期调整，不影响 specs 边界）
- **Commit 交互**：默认「简版 VSCode」——详情面板变更区选文件 stage + 填 message 后提交；而非 `commit -am` 一刀切。
- **Push 前二次确认**：默认开启（push 为外向、有后果的操作）。

## Risks / Trade-offs

- [切换分支/pull 改动工作区，而同仓库可能有运行中的 cell（如 `dev:server` 热重载）] → 执行前用仓库池已知的关联者信息提示「有 N 个 cell 正在运行」，由用户确认（见 cell-git-actions spec）。
- [自动 fetch 带来网络开销与潜在认证延迟] → 节流 + 非交互快速失败 + 失败降级，三者共同兜底；不做定时轮询。
- [`behind` 依赖 fetch 成功，离线时不准] → 明确将 `behind` 标为「不可用」而非显示 0，避免误导用户以为已是最新。
- [无 upstream / detached HEAD / rebase·merge 进行中 等边界态] → 这些是纯技术边界：无 upstream 时 ahead/behind 不可算、push 走 `--set-upstream`；detached/进行中状态置为只读并禁用相应写操作。实现必须覆盖，行为在 spec 的「非 git/不可用」语义内。
- [`git rev-parse` 等调用的进程开销随仓库数增长] → 池去重已将调用数从「按 cell」降到「按 repo」；刷新按 repo 排队，天然限并发。

## Migration Plan

- 纯新增能力，无数据迁移、无破坏性变更。
- 后端：新增 git 模块与 `/api/git/*` 路由，不改动既有路由行为。
- 前端：新增 `features/git/` 并在 term-grid cell 渲染处嵌入；旧行为不受影响，可灰度（无仓库/非 git 目录自然不显示 git 行）。
- 回滚：移除 cell 中的 git 行嵌入点即可停用，后端模块独立无侵入。
