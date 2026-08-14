---
name: manage-dev-services-via-mcp
description: >
  通过 aione-cli 的 MCP 端点（`POST /mcp`）远程控制开发服务的全生命周期——创建、
  运行、停止、重启、编辑（pm2 进程 / aione-cli action / term-grid grid）。覆盖：
  MCP 客户端配置、从项目约定文件（`claude.md` / `agent.md` / `AGENTS.md`）解析
  `mode` + `target`、按需选用 `pm2_*` / `action_*` / `term_grid_*` 工具、
  任何带写副作用或启动新进程/进程的调用都先 print 一段计划再经 user-confirm gate
  才执行。当用户说「启动 / 重启 / 停掉 / 创建个 action / pm2 起一个」时使用。
  本 skill **不接触配置文件与 `.tg` 文件的写入**：action 定义与 term-grid 链接的
  写动作一律引导用户去 aione-cli Web 控制台完成；agent 只调 MCP 上暴露的 tool。
---

# 通过 MCP 远程控制开发服务（创建 / 编辑 / 运行 / 停止 / 重启）

> AI Agent 改完代码的最后一步：读「运行方式」约定 → 确认目标与命令 → 通过 `/mcp` 重启 → 校验状态

## 适用与不适用

**适用**：

- 当前正在改的项目，最终是用 aione-cli 三种运行机制之一跑起来的：pm2 托管的进程、aione-cli 配的 action、或者已经 link 进 term-grid 的某个 grid（cell）。
- 改完一轮代码（新增 / 修改 / 删除文件）后，希望避免再手动跑 `pm2 restart` / 重新点 Web 「Restart」 / 手动执行 `npm run dev`。
- MCP 客户端（Codex / Claude Code / 其它兼容 MCP 的工具）已经能访问到 aione-cli 的本地端口（默认 `127.0.0.1:37891`）。

**不适用**：

- 项目根本就没接 aione-cli 的任何运行机制。这种情况 skill 应该明示用户「本项目还没接 aione-cli，建议先建一个 action / pm2 task / term-grid 链接」，而不是去 shell 直接跑 `npm run dev` 之类的命令。
- 用户只要看日志、调查问题，没有要重启的意图 —— 那是另一个 skill 的活。
- 已经在 CI / 自动化流水线里跑的服务，重启应该用流水线脚本而不是 AI 手动调 MCP。

## 重要前置：必须先把 MCP 配进客户端

**这一步要在 skill 第一次使用前完成**。后续每次 aione-cli 服务地址（端口）变了也要重做。

### 客户端配置（Codex / Claude Code / 其他 MCP-compatible 客户端）

把下面这段写到客户端的 `mcpServers` 配置里（具体位置看你用的客户端）：

```json
{
  "mcpServers": {
    "aione-cli": {
      "url": "<AIONE_CLI_BASE_URL>/mcp"
    }
  }
}
```

`<AIONE_CLI_BASE_URL>` 从 aione-cli 控制中心「设置 → MCP 接入 → MCP 地址」里复制 —— 服务重启或端口变更后它会变，**不要硬编码**到客户端配置里；同步更新客户端即可。

### 校验连通性

让 agent 发一次最小调用，确认 MCP 是通的：

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "tools/list",
  "params": null
}
```

期望：返回 `result.tools` 是包含 `pm2_list`、`action_list`、`term_grid_list_links`、`action_run_restart`、`pm2_restart`、`term_grid_run_grid` 在内的工具数组。**拿到任意一个非 `probe_*` 工具即视为连上**；拿不到就停下来，引导用户检查服务是否启动 / URL 是否复制正确，再继续。

> MCP 设计就是公开、无鉴权（见 `spec/changes/add-mcp-server`），不需要带 `Authorization` / token。

## 总流程（五步）

```
┌──────────────────────────────────────────────────────────────┐
│ 0. 触发点：会话末尾 OR 用户说「重启 / 改完 / done / 帮我重启」  │
└──────────────────────────────────────────────────────────────┘
                              │
                              ▼
┌──────────────────────────────────────────────────────────────┐
│ 1. 解析约定：找 AGENTS.md / CLAUDE.md / agent.md / claude.md │
│    → 拿 mode + target；若缺失，fallback 推断                 │
└──────────────────────────────────────────────────────────────┘
                              │
                              ▼
┌──────────────────────────────────────────────────────────────┐
│ 2. 列出当前状态（仅 MCP，不走 shell）：                       │
│    pm2 → pm2_list / action → action_run_list + action_list  │
│    term-grid → term_grid_list_links + term_grid_list_grids   │
└──────────────────────────────────────────────────────────────┘
                              │
                              ▼
┌──────────────────────────────────────────────────────────────┐
│ 3. ★ 用户确认 gate（必走，宽松关键字：go / 好 / 确认 / 重启） │
│    ⇒ 拿到肯定答复后才进入第 4 步                             │
└──────────────────────────────────────────────────────────────┘
                              │
                              ▼
┌──────────────────────────────────────────────────────────────┐
│ 4. 按 mode 选 family：                                       │
│    pm2 → pm2_restart                                         │
│    action → action_run_list → action_run_restart（最近 run） │
│             或 action_run（无 run 时启动新 run）             │
│    term-grid → term_grid_run_grid（开新 grid run）           │
│           + action_run_stop（旧 grid run 的 id）              │
└──────────────────────────────────────────────────────────────┘
                              │
                              ▼
┌──────────────────────────────────────────────────────────────┐
│ 5. 重读状态校验：pm2_list / action_run_list /                │
│    term_grid_list_grids，确认「状态 / run 已变」             │
└──────────────────────────────────────────────────────────────┘
```

## 第一步：解析约定文件

### 约定文件扫描顺序（找到第一个就停）

1. `<project_root>/AGENTS.md`
2. `<project_root>/CLAUDE.md`
3. `<project_root>/agent.md`
4. `<project_root>/claude.md`
5. `<project_root>/.claude.md`
6. `<project_root>/.aione-cli.md`

注意大小写。其它命名（如 `CONTEXT.md` / `INSTRUCTIONS.md`）**不算**这条 skill 的约定文件 —— 那些是给 AI 描述项目背景用的，不会登记「运行方式」。

### 约定的固定 section 格式

skill 只识别下面这种固定格式（写在约定文件里）：

```markdown
## Run（aione-cli 接管）

> 本节由 manage-dev-services-via-mcp skill 解析，请保持稳定。
> 不要随意改名、不要拆成多段、不要换成 yaml 代码块。

- mode: pm2 | action | term-grid
- target: <pm2 进程名 | action id | term-grid:{link_id}:{file_stem}:{cell_id}>
- description: <一行话描述这个服务，跳过空描述>
```

例 1（项目通过 pm2 跑）：

```markdown
## Run（aione-cli 接管）

- mode: pm2
- target: aione-cli-dev
- description: aione-cli 后端本地 dev server
```

例 2（项目通过 action 跑）：

```markdown
## Run（aione-cli 接管）

- mode: action
- target: web-dev
- description: 前端 vite dev server
```

例 3（项目通过 term-grid 跑）：

```markdown
## Run（aione-cli 接管）

- mode: term-grid
- target: term-grid:abc12345:dev:cell-1
- description: 项目根下的 dev server
```

约束：

- `target` 在三种 mode 下有**不同形态**，不要把它们混着写：
  - pm2：`target` 写 pm2 进程的 `name`（不是 `id`，因为 id 会在每次重启时变）。
  - action：`target` 写 `CommandDefinition.id`。
  - term-grid：`target` 必须是 `term-grid:{link_id}:{file_stem}:{cell_id}`（注意 file_stem 是 `.tg` 文件去掉 `.tg` 后缀，如 `dev.tg` → `dev`） 完整四段格式。这个 id 可以通过 `term_grid_list_grids` 工具拿到。
- `description` 是给人类看的，agent 不强依赖它，只在用户反复要求「这个服务是干嘛的」时复读一次。

### fallback：约定文件里没这一节

如果扫完所有约定文件都没找到 `## Run（aione-cli 接管）` 这节：

1. 不要立刻重启。先告诉用户：「没在本项目找到 `## Run（aione-cli 接管）` 这节，麻烦二选一：
   - (a) 手动告诉我本项目是用 pm2 / action / term-grid 跑的，以及对应的 target；
   - (b) 把这段加到 `<约定文件>` 里再让我跑一次。」
2. 收到 (a) 后按用户手动指定的 `mode` + `target` 继续走，但**仍在第 3 步用户确认 gate**上停一下（因为不是文件里写的，意图更值得二次确认）。

### fallback：约定文件里写了 mode / target 但 value 不合法

| 情况 | skill 处理 |
| --- | --- |
| `mode` 不在 `pm2 / action / term-grid` 之中 | 拒绝重启，要求改约定文件 |
| `mode=pm2` 但 pm2 里查不到这个 name | 「pm2 上找不到这个 name，进程是否还在？要我去 `pm2_create` 起一个吗？」—— 要用户确认才走 create |
| `mode=action` 但 aione-cli `action_list` 里没这个 id | 「aione-cli 没这个 action id，是否要我先 `action_create`？」—— 同样要求用户确认 |
| `mode=term-grid` 但 `term_grid_list_links` 里没有对应 path | 引导去 aione-cli Web 控制台先 link 项目（**MCP 当前没暴露 add_link tool，这是设计内行为，不要硬跑 shell 替代**） |
| `mode=term-grid` 但 target 的四段 id 格式不对 | 拒绝，按上面手动路径让用户重输 |

## 第二步：用 MCP 列出现状（不调 shell）

按 mode 二选一 / 三选一列出当前状态。**只用 MCP tool，绝不调 shell**。

### 通用：发现可用工具

每次进入 skill 都先发一次 `tools/list`，验证客户端仍连得上，且拿到本 skill 用到的 family：

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "tools/list",
  "params": null
}
```

agent 要做的：取 `result.tools[*].name` 并过滤出 `^pm2_` / `^action_` / `^term_grid_` 三族，确认存在。

### mode = pm2 时

```json
{ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
  "params": { "name": "pm2_list", "arguments": {} } }
```

返回的 `result.content[0].text` 是 JSON 数组，每项含 `name` / `id` / `status` / `pid` 等。把约定文件里 `target` 对应的 `id` 和 `status` 拿出来备用。

### mode = action 时

```json
{ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
  "params": { "name": "action_list", "arguments": {} } }
{ "jsonrpc": "2.0", "id": 4, "method": "tools/call",
  "params": { "name": "action_run_list", "arguments": { "action_id": "<action id>" } } }
```

`action_run_list` 用来找「最近一次 run」—— 重启走 run id 比走 action id 更安全（详见 `src/mcp.rs::call_tool` 与 `src/api.rs::restart_action_run` 的实现，`action_run_restart` 内部就是按 run id 找 action 定义后 stop + re-run）。

### mode = term-grid 时

```json
{ "jsonrpc": "2.0", "id": 5, "method": "tools/call",
  "params": { "name": "term_grid_list_links", "arguments": {} } }
{ "jsonrpc": "2.0", "id": 6, "method": "tools/call",
  "params": { "name": "term_grid_list_grids", "arguments": { "link_id": "<link id>" } } }
```

如果 target 是 `term-grid:abc12345:dev:cell-1`，先确认 `abc12345` 这个 link 还在，再确认 `dev` / `cell-1` 这两个段都在 `term_grid_list_grids` 返回里。

## 第三步：★ 用户确认 gate（必走，不能省）

按下表组装一段 summary，然后停下来等用户回复。**只要用户的回话里包含下面的「放行」关键字中的任一个**，即可放行进第 4 步；只要包含下面的「取消」关键字中的任一个就停下；其它情况默认继续等。

放行关键字（宽松，措辞不锁死）：

- `go` / `确认` / `好的` / `好` / `好的，继续` / `重启吧` / `来吧` / `yes` / `y` / `ok` / `👍` / `继续`
- 含语义的肯定：「帮我重启」「可以」「就这么干」「按这个来」

取消关键字：

- `取消` / `no` / `n` / `不要` / `跳过` / `先不` / `我自己来` / `等下` / `先别` / `✋`

打印样例（pm2 模式）：

```
将通过 MCP 重启目标服务：

- mode:          pm2
- 目标进程名:    aione-cli-dev
- 当前状态:      online（pid 31240，已运行 2h）
- 等价命令:      pm2_restart({ "id": 7 })

继续吗？（回 go / 确认 / 好的 / 重启吧 / 👍 才执行；其它默认等）
```

打印样例（action 模式）：

```
将通过 MCP 重启目标 action 的最近一次 run：

- mode:          action
- 目标 action:   web-dev（"Web Vite Dev"）
- 最近一次 run:  run-2026-08-14T19:55:31Z（status: running，已运行 8m）
- 等价命令:      action_run_restart({ "run_id": "run-2026-08-14T19:55:31Z" })

继续吗？（回 go / 确认 / 好的 / 重启吧 / 👍 才执行；其它默认等）
```

打印样例（term-grid 模式）：

```
将通过 MCP 重启目标 term-grid grid：

- mode:           term-grid
- grid:           term-grid:abc12345:dev:cell-1（"run dev"）
- link:           my-frontend-project（path: ~/work/frontend）
- 旧 run:         run-2026-08-14T19:11:02Z（status: running）
- 执行计划:       ① action_run_stop({ run_id })  ② term_grid_run_grid({ id })

继续吗？（回 go / 确认 / 好的 / 重启吧 / 👍 才执行；其它默认等）
```

如果用户回复歧义（如「?」、「干啥的」、「再说」等），不要擅自放行，反问一句「我没看清，要继续吗？」。

## 第四步：按 mode 执行重启

**约束**：以下调用全部用 MCP（`POST /mcp`），不要 fallback 到 shell、PATH 命令、或者直接撸 REST API。具体原因见「反模式」一节。

### mode = pm2

```json
{ "jsonrpc": "2.0", "id": 7, "method": "tools/call",
  "params": { "name": "pm2_restart",
             "arguments": { "id": <从 pm2_list 拿到的进程 id> } } }
```

期望：`result.content[0].text` 是 JSON，`isError=false`。

### mode = action

优先走「按 run id 重启」：

```json
{ "jsonrpc": "2.0", "id": 8, "method": "tools/call",
  "params": { "name": "action_run_restart",
             "arguments": { "run_id": <最近一次 run 的 id> } } }
```

这个 tool 内部会先停旧 run，再从 `action_run_list` / `term_grid::find_action` 重新解析 action 定义，再 run 一次（实现见 `src/mcp.rs::tool_action_run_restart`），与 Web 控制台的 Restart 行为一致。

如果 `action_run_list` 返回 `[]`（从来没跑过），则改为启动一次新 run：

```json
{ "jsonrpc": "2.0", "id": 9, "method": "tools/call",
  "params": { "name": "action_run",
             "arguments": { "id": <action id> } } }
```

**不要**先 `action_run_stop` 再 `action_run` —— `action_run_restart` 就是为这个用例写的，原子完成 stop + re-run。

### mode = term-grid

term-grid 的 grid 停止 / 重启**不**有独立 tool（见 `spec/changes/add-mcp-server` 的 design），必须复用 `action_run_*`。grid 在底层被解析为普通 `CommandDefinition` 并通过同一个 `ActionRunManager` 执行。

正常情况 —— 旧 grid run 还活着，要「重启 grid」：

```json
{ "jsonrpc": "2.0", "id": 10, "method": "tools/call",
  "params": { "name": "term_grid_run_grid",
             "arguments": { "id": "term-grid:<link_id>:<file_stem>:<cell_id>" } } }
{ "jsonrpc": "2.0", "id": 11, "method": "tools/call",
  "params": { "name": "action_run_list",
             "arguments": { "action_id": "term-grid:<link_id>:<file_stem>:<cell_id>" } } }
```

如果发现上一次 run 还活着，先 `action_run_stop` 停它再跑新的（顺序：先 stop，再 run grid）：

```json
{ "jsonrpc": "2.0", "id": 12, "method": "tools/call",
  "params": { "name": "action_run_stop",
             "arguments": { "run_id": <上次 run 的 id> } } }
{ "jsonrpc": "2.0", "id": 13, "method": "tools/call",
  "params": { "name": "term_grid_run_grid",
             "arguments": { "id": "term-grid:<link_id>:<file_stem>:<cell_id>" } } }
```

从未跑过的 grid（直接跑新一次）：

```json
{ "jsonrpc": "2.0", "id": 14, "method": "tools/call",
  "params": { "name": "term_grid_run_grid",
             "arguments": { "id": "term-grid:<link_id>:<file_stem>:<cell_id>" } } }
```

## 第五步：校验重启是否生效

调一次 `pm2_list` / `action_run_list` / `term_grid_list_grids`，对比前后状态：

| mode | 校验要点 |
| --- | --- |
| pm2 | `status` 从 `online` → `restarting` → 几秒后变 `online` 且 `pid` 变了 或 `restart count` 增 1 |
| action | 出现一条新的 run，`status=running`，`start_at` 是刚才时间 |
| term-grid | 新 grid run 已出现在控制台，状态 running |

如果工具返回 `isError=true`：把 `result.content[0].text` 整段贴回用户，请求下一步指示。

如果前后状态看起来「没变」：

- pm2：`pid` 和 `restart count` 都没动 —— 说明要么没起来新进程、要么目标进程名写错。再发一次 `pm2_list`，核对你拿到的 id 是不是约定里的 target 对应的那个。
- action：没看到新 run —— 检查 `action_run_restart` 返回的 content；如果报错，按错误码走。
- term-grid：新 grid 跑不起来 —— 看 `term_grid_run_grid` 返回的 stderr，`cwd` / `env` 是否对得上 `.tg` 里的定义。

把观察到的事实告诉用户，不要替他猜。

## 反模式 / 不要做

- ✘ **永远不要 fork 一个 shell 子进程去跑 `pm2 restart` / `npm run dev` 之类**。如果这么干，aione-cli 完全感知不到，pm2 进程归它的接管 / action 走 ActionRunManager / grid 走统一执行器 都会被绕开，状态变两套。
- ✘ 不要硬编码 aione-cli 的 base URL。每次发送 MCP 请求前都要从「设置 → MCP 接入」拿当前 URL（或由客户端自动注入环境变量）。
- ✘ 不要跨工具家族混用。比如 mode=pm2 时别去调 `action_run_restart`。
- ✘ 不要擅自 create / delete 任何 action、pm2 进程、grid。如果约定文件指的目标在 aione-cli 里不存在，必须停下来让用户显式确认。
- ✘ 不要让 agent 在没有用户确认 gate 的情况下「自顾自」调 `*_restart` / `*_stop` / `*_run`。重启是副作用行为，必须有 gate。
- ✘ 不要把 `description` 当作可执行信息使用 —— 它只是给人看的。
- ✘ term-grid 暂时没有 MCP 暴露的「add link」tool，**不要**通过 shell `mkdir ~/.term-grid && cp xxx.tg` 来替代。请直接引导用户去 aione-cli Web 控制台添加 link（这是设计内行为，不是越权）。

## 触发后的小对话样例

> **用户**：这一轮我把 src/server/dev.rs 修好了，应该能从新端口起来。改完了，帮我把 aione-cli 后端 dev 重启一下吧。
>
> **Agent**：（走 skill）扫到 `<项目>/AGENTS.md`，命中 `## Run（aione-cli 接管）` → `mode: pm2 / target: aione-cli-dev`。`pm2_list` 后台当前状态是 online，pid 31240。打印 summary，列出等价命令 `pm2_restart({ id: 7 })`。等用户回。
>
> **用户**：好的
>
> **Agent**：发 `pm2_restart`。再发一次 `pm2_list` 校验 pid / restart count 已变。结果告诉用户：「已重启 aione-cli-dev，新 pid 31299，restart count 3 → 4。」

## 与其它 skill 的关系

- 与 `coding-tools-integration` skill 完全正交：那个 skill 讲的是「AI / 后端如何把调试日志上报到 Coding Tools」，本 skill 讲的是「AI 改完代码后如何通过 MCP 把相关服务重启起来」。两个 skill 使用的 MCP 端点都是 `POST /mcp`，但工具族不同。
- 不引入任何 Rust / 前端代码改动 —— 本 skill 只是一个 agent 行为契约，配合 aione-cli 现有 MCP 实现即可工作。
- 如果将来 aione-cli MCP 增加了 `pm2_create` / `action_create` / `term_grid_add_link` 类工具，本 skill 可以平滑地扩展「自动 create 用户显式确认的目标」一节，不需要改整体流程。

## 出错速查

| 现象 | 最可能原因 | 处理 |
| --- | --- | --- |
| `tools/list` 返回空数组 | aione-cli 服务没启动 / URL 错 / 跨域 | 让用户去 `设置` 复制正确 URL；检查 aione-cli 服务是否在跑 |
| `tools/list` 返回但缺 `pm2_list` 等 | 客户端连接到的不是 aione-cli MCP | 重新检查 client 端 mcpServers 配置 |
| `pm2_list` 里查不到 target | target 是 id（不是 name），或者 pm2 重启后进程换了 | 在约定文件改回用 name；或者重新按 name 找 |
| `action_run_restart` 报「run id not found」 | 旧 run 已经死掉 | 退回 `action_run` 跑新一次 |
| `term_grid_run_grid` 报「grid not found」 | link 被用户从控制台删了 | 引导用户去控制台重新 link |
| 工具调用 `isError=true` 且 content 是 JSON 字符串 | 真实业务错误（如命令找不到） | 把 content 整段贴回用户 |
| 约定文件里有 `## Run...` 但字段缺失或拼错 | 用户手写遗漏 | 让用户修约定文件，skill 拒绝重启 |

