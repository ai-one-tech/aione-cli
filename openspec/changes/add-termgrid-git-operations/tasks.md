## 1. 后端：仓库池模型与 repo 解析

- [ ] 1.1 新增 git 模块（`src/git.rs` 或 `src/tools/git.rs`），定义 `RepoState`（branch/upstream/ahead/behind/dirty_count/last_fetch_at/refreshing/last_error）与关联者 `{ id, name, kind }` 数据结构；验证：`cargo` 能编译通过该模块的类型定义（由实现者在本地确认，不纳入自动化）。
- [ ] 1.2 实现 repo root 解析：对给定工作目录调用 `git rev-parse --show-toplevel` 得到 repo root；非 git 目录返回「无仓库」；验证：对一个仓库子目录与一个非 git 目录分别调用，前者返回根路径、后者返回无仓库。
- [ ] 1.3 实现 `GitRepoRegistry`（`Arc<RwLock>` 持有 key=repo_root → RepoState + associators），提供「根据当前 cell 列表重算关联者并去重归并」的方法；验证：构造多个指向同一 repo 的 cell，注册表中仅出现一个仓库条目且关联者包含全部 cell。

## 2. 后端：读路径（自动 fetch + 异步 + 去重 + 节流 + 降级）

- [ ] 2.1 实现单仓库状态获取：`git status`（dirty 数）、当前分支、upstream、`rev-list --count` 计算 ahead/behind；所有 git 调用注入非交互环境（`GIT_TERMINAL_PROMPT=0`、`GIT_SSH_COMMAND="ssh -o BatchMode=yes -o ConnectTimeout=..."`）；验证：对本地一个有未推送提交的仓库调用，返回正确的分支与 ahead 值。
- [ ] 2.2 在状态获取前执行自动 `git fetch`，并实现节流（`last_fetch_at` + 时间窗口常量，窗口内复用结果不再 fetch）；验证：连续两次在窗口内触发刷新，仅观察到一次 fetch 行为（通过日志或 last_fetch_at 不变确认）。
- [ ] 2.3 实现 fetch 失败降级：fetch 报错时保留本地可算字段、将 behind 标为不可用、记录 last_error，不中断流程、不弹交互提示；验证：对一个指向不可达远程的仓库刷新，返回本地状态且 behind=不可用、无挂起。
- [ ] 2.4 实现按 repo 去重的异步刷新调度（`refreshing` 防重入，同一轮每个唯一 repo 仅一个刷新任务），并通过 realtime broadcast 推送状态变化；验证：六个 cell 共享一个 repo 时，一次刷新仅触发一次 git 调用序列，且前端能收到一次状态更新事件。

## 3. 后端：写路径与 API

- [ ] 3.1 为每个 repo 实现写操作串行锁，暴露 commit / push / pull / fetch 执行入口，执行期间标记 writing 状态；验证：对同一 repo 并发发起两次 push，第二次被串行化等待而非并发执行。
- [ ] 3.2 将 git 写操作接入既有 `action_runs` 日志流（进度/输出实时推送），失败时原始 stderr 原样进日志；验证：触发一次会失败的 push（non-fast-forward），在日志流中看到 git 原始错误文本。
- [ ] 3.3 写操作成功后对该 repo 刷新一次并广播；验证：push 成功后观察到该 repo 的 ahead 归零且所有关联 cell 状态同步更新。
- [ ] 3.4 新增 `/api/git/*` 路由：列出仓库池（含状态与关联者）、触发刷新、执行 commit/push/pull/fetch、获取详情（分支列表/日志/本地远程差异/未提交文件）、切换分支；验证：用 `curl` 调用「列出仓库池」返回去重后的仓库数组及其关联者。

## 4. 后端：详情面板数据与分支切换

- [ ] 4.1 实现详情数据获取：分支列表（本地+远程）、当前分支、提交日志、按 `@{u}...HEAD` 划分的未拉取/未推送/已同步三段、未提交文件列表；验证：`curl` 详情接口返回三段差异与文件列表结构正确。
- [ ] 4.2 实现切换分支（写操作，走串行锁），工作区有阻塞改动时原样透传 git 错误；验证：在有未提交改动时切换分支，接口返回 git 的原始错误信息。
- [ ] 4.3 切换分支/pull 前返回「运行中关联 cell 数」供前端提示；验证：对存在运行中 cell 的 repo 请求该信息，返回正确计数。

## 5. 前端：git feature 模块与数据接入

- [ ] 5.1 新增 `web/src/features/git/` 的 api 封装与 types（仓库状态、详情、操作请求）；验证：类型与 `/api/git/*` 响应字段对齐，开发环境请求能拿到数据。
- [ ] 5.2 实现 `GitStatusLine`：展示 `分支 ↑ahead ↓behind ●dirty`，behind 不可用时显示占位；加载中显示 loading；验证：在一个有未推送提交的仓库 cell 上看到正确摘要，离线时 behind 显示为不可用。
- [ ] 5.3 实现 `GitActionsMenu` 二级下拉（Commit/Push/Pull/Fetch/打开详情），写操作进行中时同仓库所有 cell 的入口统一置灰；验证：对某 cell 发起 push，同 repo 另一 cell 的菜单项同时置灰。

## 6. 前端：cell 嵌入与详情面板

- [ ] 6.1 在 `web/src/features/term-grid/` 的 cell 渲染中嵌入 git 行（非 git 目录不渲染该行）；验证：同一 link 下多个共享仓库的 cell 各自显示一致的 git 行，非 git 项目的 cell 不显示。
- [ ] 6.2 实现 `GitDetailDialog`（简版 VSCode）：当前分支、分支切换下拉（本地+远程）、提交日志、分叉点差异视图（↓/↑/已同步三段）、未提交文件列表；验证：点击「查看」打开面板并正确展示三段差异与文件列表。
- [ ] 6.3 实现 push 前二次确认，以及切换分支/pull 前「有 N 个 cell 运行中」提示；验证：对运行中 repo 切换分支时弹出带数量的确认，push 时弹出二次确认。
- [ ] 6.4 实现 commit 交互（变更区选文件 stage + 填 message 提交）；验证：选中部分文件并填写 message 提交后，仅选中文件进入该次提交、仓库状态刷新。

## 7. 边界态与整体验证

- [ ] 7.1 覆盖边界态：无 upstream（ahead/behind 不可算、push 走 `--set-upstream`）、detached HEAD / rebase·merge 进行中（置只读、禁用相应写操作）；验证：在无 upstream 分支与 detached HEAD 下，UI 分别显示未跟踪/只读且不报错。
- [ ] 7.2 端到端走查：在一个真实仓库项目下，依次完成「查看状态 → commit → push（触发一次失败再成功）→ pull → 切换分支」，确认日志流、原始错误透传、per-repo 串行与统一刷新均符合 specs；验证：全流程在控制中心内可完成，行为与两份 spec 的场景一致。
