## Why

TermGrid 的每个 cell 都绑定一个工作目录，而这些目录几乎都是 git 仓库，但用户目前要查看仓库状态、提交、推拉代码只能切到外部终端。日常「写几行、提交、推送」的高频动作在控制中心里完全缺位。更关键的是：同一个 TermGrid 项目下的多个 cell（如 `dev:server` / `dev:web` / `build:*`）默认指向**同一个 git 仓库**，若按 cell 各自独立地取状态和操作，会出现同一仓库状态重复 N 份、重复刷新、以及「在哪个 cell 提交」的语义混淆。

## What Changes

- **新增「Git 仓库池」作为一等抽象**：以 repo root 绝对路径为 key，把多个 cell 的工作目录去重归并到同一个仓库对象上。cell 从自身 cwd 向上查找第一个 `.git` 解析出 repo root（`git rev-parse --show-toplevel`）。仓库池记录每个仓库的关联者（cell id / 名称 / 类型，如 `action`），为未来独立的「仓库管理列表页」预留字段。
- **仓库状态自动、异步、去重获取**：进入页面 / 切换 link / 打开详情时，对池中**每个唯一仓库**触发一次异步刷新（而非每个 cell 一次），包含自动 `git fetch`。刷新得到当前分支、`ahead/behind`（本地未推送 / 远程未拉取）、未提交文件数。带节流（同一仓库 N 秒内不重复 fetch）与失败静默降级（fetch 失败退回本地可算状态，不打扰、不阻塞 UI）。
- **cell 行内 git 摘要 + 二级按钮**：每个 cell 占一行显示 `分支 ↑ahead ↓behind ●dirty`，提供「查看」入口与「Git 操作」二级下拉（Commit / Push / Pull / Fetch）。
- **git 写操作：同步、按仓库串行**：commit / push / pull / fetch 对同一仓库加 per-repo 串行锁（关联同仓库的所有 cell 按钮同步置灰），执行过程与输出复用既有 `action_runs` 日志流与实时推送，完成后仅刷新该仓库一次并广播给所有关联 cell。**出错时原样透传 git 原始 stderr**（如 non-fast-forward、本地改动冲突），不改写。
- **简版 VSCode 式仓库查看面板**：「查看」打开一个 Dialog，展示当前分支、切换分支（本地 + 远程）、提交日志、以及以「分叉点」可视化的本地·远程差异（↓未拉取 / ↑未推送 / 已同步三段）、未提交文件列表。
- **认证：不做任何凭证管理**，完全委托本地已配置的 git 凭据（credential helper / ssh agent / `~/.git-credentials`）。所有 git 调用强制非交互（`GIT_TERMINAL_PROMPT=0`、ssh `BatchMode=yes`），缺凭据时直接失败而非挂起。
- **代码分层**：后端新增独立 git 模块（`GitRepoRegistry`，沿用现有 manager 的 `Arc<RwLock>` + broadcast 模式）与 `/api/git/*` 路由；前端新增独立 `features/git/`，作为可复用组件嵌入 cell 渲染，不单独占用导航 tab。

### 待定默认值（可在 design/实现阶段调整）
- **Commit 交互**：默认做「简版 VSCode」——在查看面板的变更区选择文件 stage + 填写 message 后提交（而非一刀切 `commit -am`）。
- **Push 确认**：push 属外向、有后果的操作，默认在执行前做一次二次确认。

## Capabilities

### New Capabilities
- `git-repo-pool`: 以 repo root 去重的 git 仓库池抽象 —— repo 解析与归并、cell 关联者追踪、仓库状态的自动/异步/去重获取（含自动 fetch、节流与失败降级）。
- `cell-git-actions`: cell 上的 git 交互 —— 行内状态摘要与二级操作、同步且按仓库串行的写操作（commit/push/pull/fetch，复用 action_runs 日志、原始错误透传）、简版 VSCode 查看面板（分支/切换/日志/本地·远程差异/未提交文件），以及依赖本地凭据的非交互式认证约束。

### Modified Capabilities
<!-- 无既有能力的需求变化（openspec/specs 当前为空）。 -->

## Impact

- **后端（Rust）**：新增 `src/git.rs`（或 `src/tools/git.rs`）—— `GitRepoRegistry`、repo 解析、异步状态刷新任务、per-repo 写串行锁；`src/api.rs` 新增 `/api/git/*` 路由；复用 `action_runs` 日志流承载写操作输出；复用 `realtime` broadcast 推送仓库状态变化。所有 git 调用通过 `tokio::process::Command` 以非交互环境变量执行。
- **前端（React/TS）**：新增 `web/src/features/git/`（`GitStatusLine` / `GitActionsMenu` / `GitDetailDialog`）与对应 api 封装、types；在 `web/src/features/term-grid/` 的 cell 渲染中嵌入 git 行。
- **外部依赖**：依赖宿主机已安装的 `git` 及其已配置的本地凭据；不引入新的 git 库、不自管凭证。
- **风险**：切换分支 / pull 会改动工作区，而同仓库可能有正在运行的 cell —— 需在执行前提示「该仓库有 N 个 cell 正在运行」。
