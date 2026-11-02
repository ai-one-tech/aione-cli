## Purpose

在 TermGrid 的每个 cell 上提供 git 交互入口：行内状态摘要、二级操作按钮、同步且按仓库串行的写操作，以及一个简版 VSCode 式的仓库查看面板，使用户无需离开控制中心即可完成查看、提交、推拉与分支切换。

## ADDED Requirements

### Requirement: cell 行内 git 摘要

每个关联到某个 git 仓库的 cell SHALL 显示一行 git 摘要，至少包含：当前分支名、本地未推送数（ahead）、远程未拉取数（behind）、未提交文件数（dirty）。该行 SHALL 提供「查看」入口与「Git 操作」二级按钮。关联到同一仓库的多个 cell SHALL 展示一致的状态（来自同一数据源）。

#### Scenario: 展示仓库状态摘要

- **WHEN** 某 cell 关联的仓库状态已获取
- **THEN** 该 cell 的 git 行显示当前分支、ahead、behind 与未提交文件数

#### Scenario: 同仓库的多个 cell 状态一致

- **WHEN** 两个 cell 关联到同一仓库
- **THEN** 两行 git 摘要展示相同的分支与 ahead/behind/dirty 数值

### Requirement: 二级操作按钮

cell 的 git 行 SHALL 通过一个二级按钮（下拉/弹出）聚合写操作入口（Commit、Push、Pull、Fetch）与「打开详情」，而非在行内平铺多个按钮。

#### Scenario: 展开二级按钮

- **WHEN** 用户点击某 cell git 行的「Git 操作」按钮
- **THEN** 系统展示 Commit / Push / Pull / Fetch 以及「打开详情」等操作项

### Requirement: 同步且按仓库串行的写操作

commit / push / pull / fetch 等写操作 SHALL 同步执行，并对同一仓库串行化：当某仓库有写操作进行中时，系统 MUST 阻止对该同一仓库发起并发写操作，且关联该仓库的所有 cell 的写操作入口 SHALL 同步进入禁用状态。写操作完成后，系统 SHALL 对该仓库刷新一次状态并同步到所有关联 cell。

#### Scenario: 写操作期间同仓库入口置灰

- **WHEN** 用户从某 cell 对一个仓库发起 push，且该操作尚未完成
- **THEN** 关联该仓库的所有 cell 的 git 写操作入口均处于禁用状态，直到该操作结束

#### Scenario: 写操作完成后统一刷新

- **WHEN** 一个仓库的写操作成功完成
- **THEN** 系统仅对该仓库刷新一次状态，并将新状态同步反映到其全部关联 cell

### Requirement: 写操作输出与原始错误透传

写操作的执行过程与输出 SHALL 通过既有的运行日志流呈现，用户可追踪其进度。当 git 写操作失败时，系统 SHALL 原样呈现 git 的原始错误输出（stderr），MUST NOT 将其改写或替换为泛化的失败提示。

#### Scenario: push 被拒绝时透传原始错误

- **WHEN** push 因 non-fast-forward 被远程拒绝
- **THEN** 系统将 git 返回的原始错误信息原样呈现给用户

#### Scenario: 本地改动导致切换/拉取失败

- **WHEN** 因存在未提交改动导致 pull 或切换分支失败
- **THEN** 系统原样呈现 git 的原始错误信息，而非笼统的「操作失败」

### Requirement: 简版仓库查看面板

「查看」SHALL 打开一个仓库详情面板，至少支持：展示当前分支；列出并切换分支（本地与远程）；查看提交日志；以本地与远程当前分支的差异视图区分「远程未拉取」「本地未推送」「已同步」三类提交；查看未提交文件列表。

#### Scenario: 打开详情面板查看差异

- **WHEN** 用户点击某 cell 的「查看」
- **THEN** 系统打开仓库详情面板，展示当前分支、提交日志，并将本地与远程的差异按未拉取/未推送/已同步分段呈现

#### Scenario: 切换分支

- **WHEN** 用户在详情面板选择切换到另一个分支且工作区无阻塞改动
- **THEN** 系统切换该仓库的当前分支，并刷新其状态

### Requirement: 写操作影响运行中 cell 的提示

当对某仓库执行会改动工作区的操作（切换分支、pull）时，若该仓库存在正在运行的关联 cell，系统 SHALL 在执行前提示存在正在运行的 cell 及其数量。

#### Scenario: 切换分支前提示运行中的 cell

- **WHEN** 用户对一个存在 N 个运行中关联 cell 的仓库发起切换分支或 pull
- **THEN** 系统在执行前提示该仓库有 N 个 cell 正在运行，由用户确认后再继续

### Requirement: 非交互式认证且不管理凭证

系统 SHALL NOT 存储或管理任何 git 凭证，所有远程操作（fetch/push/pull）完全依赖宿主机本地已配置的 git 凭据。所有 git 调用 MUST 以非交互方式执行（禁止 git 与 ssh 弹出交互式凭据提示），使得缺少凭据时操作直接失败返回而非挂起。

#### Scenario: 缺少凭据时操作直接失败

- **WHEN** 对一个本地未配置可用凭据的远程发起 push
- **THEN** 操作不弹出任何凭据输入提示，直接以 git 的原始认证错误失败返回
