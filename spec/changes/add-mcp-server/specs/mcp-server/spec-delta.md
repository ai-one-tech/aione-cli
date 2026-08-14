# Spec Delta: mcp-server

## ADDED Requirements

### Requirement: MCP 协议入口
系统 SHALL 在**公开**路由组下暴露 `POST /mcp` 端点，接受 JSON-RPC 2.0 请求；**不**走 `require_auth` 中间件，**不**检查任何 token / cookie / API key，任何能到达该端点的客户端均可以直接调用。MCP 端点面向本地 AI agent 接入，按设计保持开放，不新增任何鉴权机制。

#### Scenario: 无凭据请求被接受
GIVEN 客户端未提供任何凭据
WHEN 客户端向 `POST /mcp` 发送合法的 JSON-RPC 请求
THEN 系统**不**返回 401
AND 正常分发到对应 method（`initialize` / `ping` / `tools/list` / `tools/call`）并返回 JSON-RPC 响应

#### Scenario: 鉴权相关请求头被忽略
GIVEN 客户端未提供任何凭据（或提供了错误的凭据）
WHEN 客户端向 `POST /mcp` 发送 JSON-RPC 请求
THEN 系统**不**校验 `Authorization` / `x-api-key` / cookie / `?token=` 任何一种凭据
AND 凭据是否存在 / 是否正确都不影响响应结果

#### Scenario: initialize 方法返回协议信息
GIVEN 任意客户端
WHEN 客户端调用 `initialize` method
THEN 系统返回包含 `protocolVersion`、`serverInfo`、`capabilities` 字段的 JSON-RPC 成功响应

#### Scenario: 未知 method 返回标准错误
GIVEN 任意客户端
WHEN 客户端调用一个系统未实现的 method 名称
THEN 系统返回 JSON-RPC 错误响应，错误码为 -32601（Method not found）
AND HTTP 状态码仍为 200

### Requirement: 工具发现
系统 SHALL 支持 `tools/list` method（公开、无鉴权），返回全部已注册 MCP 工具的名称、描述与 JSON Schema 格式的入参定义，覆盖 action、pm2、term-grid、Coding Tools 四个能力域。说明：面向用户/AI 接入方统一称 **Coding Tools**；底层 HTTP 路径沿用历史 `probe` 命名（`/api/probe/*`），对应 MCP tool id 因此保留 `probe_*` 前缀。工具描述文本 SHALL 使用 "Coding Tools" 措辞，不使用"探针"。

#### Scenario: 列出全部工具
WHEN 任意客户端调用 `tools/list`
THEN 系统返回一个工具数组，其中包含 `action_list`、`action_create`、`action_run`、`action_run_list`、`action_run_stop`、`action_run_restart`、`pm2_list`、`pm2_create`、`pm2_start`、`pm2_stop`、`pm2_restart`、`term_grid_list_links`、`term_grid_list_grids`、`term_grid_run_grid`、`probe_event_query`、`probe_app_list`、`probe_session_list`
AND 每个工具都包含非空的 `input_schema`
AND 3 个 probe_* 工具的 description 字段使用 "Coding Tools" 措辞（"查询 Coding Tools 上报的事件" / "列出所有出现过的 Coding Tools 应用标识" / "列出 Coding Tools 调试会话"），不使用"探针"

### Requirement: Action 远程管理
系统 SHALL 支持通过 `tools/call` 调用 action 相关工具，创建、发现、启动、停止、重启 action，且行为与既有 REST API（`/api/actions`、`/api/action-runs`）保持一致。

#### Scenario: 创建新 action
GIVEN 请求参数包含合法的 `name` 与 `command`
WHEN 客户端调用 `tools/call`，工具名为 `action_create`
THEN 系统创建一个新的 `CommandDefinition` 并持久化到配置
AND 返回新 action 的 id

#### Scenario: 创建 action 时缺少必填字段
GIVEN 请求参数缺少 `command` 字段
WHEN 客户端调用 `action_create`
THEN 系统返回工具调用错误，说明 `command` 不能为空
AND 不修改配置

#### Scenario: 启动 action
GIVEN 一个已存在的 action id
WHEN 客户端调用 `action_run` 并传入该 action id
THEN 系统启动一次新的 action run
AND 返回该 run 的 id 与初始状态

#### Scenario: 停止正在运行的 action run
GIVEN 一个状态为 Running 的 run id
WHEN 客户端调用 `action_run_stop` 并传入该 run id
THEN 系统终止对应进程组
AND 返回的 run 状态不再是 Running

#### Scenario: 重启 action run
GIVEN 一个已存在的 run id（无论其 action 是普通 action 还是 term-grid grid）
WHEN 客户端调用 `action_run_restart` 并传入该 run id
THEN 系统先停止该 run 并等待其离开 Running 状态
AND 重新解析该 run 对应的 action 定义（从常规 action 列表或 term-grid grid 列表中查找）
AND 使用该定义启动一次新的 run
AND 返回新 run 的信息

### Requirement: PM2 进程远程管理
系统 SHALL 支持通过 `tools/call` 调用 pm2 相关工具，创建、发现、启动、停止、重启 pm2 管理的进程，底层复用 `crate::pm2` 模块（实际 shell 调用真实 `pm2` 二进制）。

#### Scenario: 列出 pm2 进程
WHEN 客户端调用 `pm2_list`
THEN 系统返回当前 `pm2 jlist` 解析出的全部进程列表

#### Scenario: 创建新 pm2 进程
GIVEN 请求参数包含合法的 `name` 与 `command`
WHEN 客户端调用 `pm2_create`
THEN 系统以 `sh -lc <command>` 的形式启动一个新的 pm2 进程
AND 返回该次 pm2 命令的执行结果（ok/stdout/stderr）

#### Scenario: 停止 pm2 进程
GIVEN 一个已存在的 pm2 进程 id
WHEN 客户端调用 `pm2_stop` 并传入该 id
THEN 系统执行 `pm2 stop <id>`
AND 返回执行结果

#### Scenario: 重启 pm2 进程
GIVEN 一个已存在的 pm2 进程 id
WHEN 客户端调用 `pm2_restart` 并传入该 id
THEN 系统执行 `pm2 restart <id>`
AND 返回执行结果

### Requirement: Term-Grid Grid 远程操作
系统 SHALL 支持通过 `tools/call` 发现某个已关联的 term-grid 项目下、某个 `.tg` 文件中的全部 grid（cell），并启动指定 grid；grid 的停止与重启 SHALL 复用 action 的停止/重启工具，而不提供独立实现。

#### Scenario: 列出已关联的 term-grid 项目
WHEN 客户端调用 `term_grid_list_links`
THEN 系统返回全部已关联项目的 id、名称、路径与 grid 数量

#### Scenario: 列出某个 term-grid 项目下全部 grid
GIVEN 一个已关联的 term-grid link id
WHEN 客户端调用 `term_grid_list_grids` 并传入该 link id
THEN 系统返回该项目下全部 `.tg` 文件中已解析出的 grid 列表，每个 grid 包含 `term-grid:{link}:{file}:{cell}` 格式的 id、名称与所属文件分组
AND grid 顺序与 `.tg` 文件中声明的顺序一致

#### Scenario: 启动指定文件下的指定 grid
GIVEN 一个合法的 `term-grid:{link}:{file}:{cell}` 格式的 grid id
WHEN 客户端调用 `term_grid_run_grid` 并传入该 grid id
THEN 系统解析出对应的 grid 命令定义
AND 通过与普通 action 相同的执行器启动一次新的 run
AND 返回该 run 的 id

#### Scenario: 使用不存在的 grid id 启动
GIVEN 一个不存在于任何已关联项目中的 grid id
WHEN 客户端调用 `term_grid_run_grid`
THEN 系统返回工具调用错误，说明该 grid 未找到
AND 不启动任何进程

#### Scenario: 停止或重启一个 grid 产生的 run
GIVEN 一个由 `term_grid_run_grid` 启动、状态为 Running 的 run id
WHEN 客户端调用 `action_run_stop` 或 `action_run_restart` 并传入该 run id
THEN 系统按与普通 action run 完全相同的逻辑处理该请求
AND 无需调用任何 term-grid 专属的停止/重启工具
