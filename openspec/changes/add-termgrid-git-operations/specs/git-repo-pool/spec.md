## Purpose

提供一个以 repo root 去重的 git 仓库池抽象，把多个 cell 工作目录归并到同一个仓库对象上，并以自动、异步、去重的方式获取每个仓库的状态，作为 cell git 交互的统一数据源。

## ADDED Requirements

### Requirement: Repo root 解析与入池

系统 SHALL 从每个 cell 的工作目录向上查找其所属 git 仓库的根目录，并以该根目录的绝对路径作为仓库池的唯一标识（key）。解析 MUST 使用 git 自身的仓库边界判定（等价于 `git rev-parse --show-toplevel`），而非手写的目录遍历。

#### Scenario: cell 工作目录位于仓库子目录

- **WHEN** 某 cell 的工作目录是一个 git 仓库的子目录
- **THEN** 系统解析出该仓库的根目录，并将此 cell 关联到以该根目录为 key 的仓库对象

#### Scenario: 多个 cell 指向同一仓库被归并

- **WHEN** 同一 TermGrid 项目下的多个 cell 解析出相同的 repo root
- **THEN** 仓库池中只存在一个该仓库对象，所有这些 cell 被记录为它的关联者，而不会产生重复的仓库条目

#### Scenario: 工作目录不属于任何 git 仓库

- **WHEN** 某 cell 的工作目录向上查找不到 `.git`
- **THEN** 该 cell 不关联任何仓库对象，其 git 状态标记为「非 git 仓库」而非报错

### Requirement: 仓库关联者追踪

仓库池 SHALL 为每个仓库对象记录其关联者集合，每个关联者至少包含标识、名称与类型（例如 `action`），以支持未来独立的仓库管理视图按仓库列出被哪些 cell 关联。

#### Scenario: 查询某仓库的关联者

- **WHEN** 调用方请求某仓库对象的信息
- **THEN** 系统返回该仓库的 key、当前状态以及其全部关联者（含各关联者的标识、名称、类型）

### Requirement: 仓库状态的异步去重获取

系统 SHALL 以异步方式获取仓库状态，且对每个唯一仓库在一次刷新轮次中只执行一次状态获取，无论该仓库被多少个 cell 关联。状态获取过程 MUST NOT 阻塞 UI 或请求响应。获取到的状态 SHALL 至少包含：当前分支、相对上游的 ahead/behind 计数、未提交文件数。

#### Scenario: 六个 cell 共享一个仓库只刷新一次

- **WHEN** 一次刷新轮次中有六个 cell 关联到同一个仓库
- **THEN** 系统对该仓库只执行一次状态获取，并将结果同步反映到全部六个 cell 的展示上

#### Scenario: 刷新进行中不阻塞界面

- **WHEN** 仓库状态正在后台获取
- **THEN** 相关 cell 显示加载中状态，界面其余部分保持可交互，获取完成后状态自动更新

### Requirement: 自动 fetch 与节流

状态获取 SHALL 自动执行 `git fetch` 以使 behind（远程未拉取）计数反映远程最新情况。系统 MUST 对同一仓库的自动 fetch 施加节流：在一个可配置的时间窗口内，重复的刷新触发复用已有结果而不再次 fetch。

#### Scenario: 进入页面触发自动 fetch

- **WHEN** 用户进入 TermGrid 页面或切换到某个关联 link
- **THEN** 系统对涉及的每个唯一仓库自动执行一次 fetch 并据此计算 ahead/behind

#### Scenario: 节流窗口内不重复 fetch

- **WHEN** 对同一仓库的刷新在上次成功 fetch 后的节流窗口内再次被触发
- **THEN** 系统复用上一次的状态结果，不再发起新的 fetch

### Requirement: fetch 失败静默降级

当自动 fetch 失败（例如离线、缺少凭据、远程不可达）时，系统 SHALL 退回到仅凭本地信息可计算的状态（当前分支、未提交文件数、相对已知上游的 ahead），MUST NOT 阻塞或中断刷新流程，且 MUST NOT 弹出交互式凭据提示。远程相关的 behind 计数在此情况下标记为不可用。

#### Scenario: 离线或缺凭据时的降级展示

- **WHEN** 某仓库的自动 fetch 失败
- **THEN** 系统仍展示该仓库的本地状态，将 behind（远程未拉取）标记为不可用，并且不弹出任何凭据输入提示、不挂起刷新流程
