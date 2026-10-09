# Aione CLI 产品说明与使用手册

中文 | [English](README.en.md)

Aione CLI 是一个本地优先的 CLI 会话与任务管理服务。它通过 Rust 后端启动本地 API 与 Web 控制台，帮助用户在浏览器中统一管理常用 Shell 动作、PM2 进程、运行日志、执行历史和本地服务状态。

## 适用场景

- 本地开发环境中，需要频繁启动、停止、重启脚本或服务。
- 团队希望把常用命令沉淀为可复用的动作模板。
- 使用 PM2 管理 Node.js、前端开发服务、后台脚本或其他长驻进程。
- 需要查看命令执行日志、历史记录和最近运行状态。
- 需要在浅色或深色主题下使用同一套控制台。

## 核心功能

### Actions 动作管理

Actions 用于配置和执行可复用的 Shell 命令。每个动作可以设置名称、分组、工作目录、环境变量、环境变量文件和 Shell 命令。

主要能力：

- 新增、编辑、删除动作。
- 按分组和运行状态筛选动作。
- 通过全局搜索匹配名称、命令、工作目录和环境变量。
- 运行、重启、停止动作。
- 查看最近 500 行日志。
- 清空日志、滚动到底部、展开日志窗口。
- 查看执行历史。

#### Actions 列表页

浅色主题：

![light-actions.png](docs/images/light-actions.png)

深色主题：

![dark-action-list.png](docs/images/dark-action-list.png)

#### 新增 Action

浅色主题：

![light-action-add.png](docs/images/light-action-add.png)

深色主题：

![dark-actino-add.png](docs/images/dark-actino-add.png)

说明：`dark-actino-add.png` 按当前文件名引用，文件名中的 `actino` 保持不变。

### PM2 进程管理

PM2 页面用于查看和控制 PM2 管理的进程。用户可以新增 PM2 任务，也可以对已有进程执行启动、停止、重启、重载、删除、保存状态和清理日志等操作。

主要能力：

- 查看 PM2 进程名称、ID、namespace、状态、CPU、内存、重启次数、运行时长、工作目录、脚本和解释器。
- 按 namespace 和进程状态筛选。
- 通过全局搜索匹配进程信息。
- 启动、停止、重启、Reload 进程。
- 删除 PM2 进程。
- 查看最近 500 行 PM2 日志。
- 清空单个进程日志或全部 PM2 日志。
- 保存 PM2 当前进程状态。

#### PM2 列表页

浅色主题：

![light-pm2-list.png](docs/images/light-pm2-list.png)

深色主题：

![dark-pm2-list.png](docs/images/dark-pm2-list.png)

#### 新增 PM2 Task

浅色主题：

![light-pm2-add.png](docs/images/light-pm2-add.png)

深色主题：

![dark-pm2-add.png](docs/images/dark-pm2-add.png)

### 全局搜索与筛选

页面顶部提供全局搜索框，可搜索 Actions 和 PM2 中的名称、命令、工作目录、环境变量等信息。Actions 页面支持按分组和运行状态筛选；PM2 页面支持按 namespace 和进程状态筛选。

### 主题切换

控制台支持浅色和深色主题。主题设置会保存在浏览器本地存储中，下次打开页面时自动恢复。

### 鉴权登录

如果后端启用了鉴权，用户需要在登录页输入 Auth token 后才能访问控制台。登录成功后，页面会加载 Actions、PM2、运行记录和其他可用数据。

通过 `serve` 或 `install` 命令传入 `--auth-token` 可以启用鉴权。该参数支持三种方式：

- `--auth-token <token>`：使用指定 token。
- `--auth-token`：不传值时自动生成一个随机 token，并在终端输出登录地址和 API 鉴权方式。
- `AIONE_AUTH_TOKEN=<token>`：通过环境变量设置 token。

启用后，Web UI 可使用登录页输入 token，也可打开启动日志中输出的 `/?token=<token>` 地址完成登录；API 请求可使用 `Authorization: Bearer <token>` 或 `x-api-key: <token>`。

### TermGrid 项目关联

控制台支持关联 TermGrid 项目。关联后，项目会以独立 Tab 展示，用户可以运行项目中暴露的动作、查看日志和历史记录。TermGrid 动作当前以只读方式展示，主要用于运行和监控。

项目引用：[TermGrid](https://github.com/ai-one-tech/term-grid)

### MCP 接口

控制台内置一个最小化的 MCP（Model Context Protocol）JSON-RPC 2.0 server，供 AI agent 以标准协议远程发现并调用 action、pm2、term-grid grid 相关能力，无需理解具体的 REST API 形状。

- **端点**：`POST /mcp`，**公开端点，不鉴权**。MCP 是面向本地 AI agent 接入的远程控制协议，按设计保持开放（与 `/api/probe/ingest` 同层），任何能访问到该端点的客户端都可以直接调用，无需 `Authorization` / `x-api-key` / cookie / `?token=`。
- **协议方法**：`initialize`、`ping`、`tools/list`、`tools/call`。工具调用失败（如缺少必填参数、id 不存在）会以 `isError: true` 的成功响应返回，而不是 JSON-RPC 协议层错误；只有请求本身格式非法或调用了未知 method 才会返回标准 JSON-RPC 错误对象。
- **可用工具（17 个）**：
  - Action：`action_list`、`action_create`、`action_run`、`action_run_list`、`action_run_stop`、`action_run_restart`
  - PM2：`pm2_list`、`pm2_create`、`pm2_start`、`pm2_stop`、`pm2_restart`
  - TermGrid：`term_grid_list_links`、`term_grid_list_grids`、`term_grid_run_grid`
  - Coding Tools（对外模块名；底层 HTTP 路径沿用历史 `probe` 命名，对应 tool id 保留 `probe_*` 前缀）：`probe_event_query`、`probe_app_list`、`probe_session_list`
- TermGrid grid 没有独立的停止/重启工具：grid 底层会被解析为普通 action 并通过同一个执行器启动 run，因此 `term_grid_run_grid` 返回的 run id 可以直接传给 `action_run_stop` / `action_run_restart` 来停止或重启该 grid。

### AI Debug Coding Tools

控制台内置一个通用的 **Coding Tools**（对外模块名；底层 HTTP 接口与历史 `probe` 命名保持一致，路径均为 `/api/probe/*`）上报与查询能力，供 AI 在调试时把日志实时上报到 aione-cli，再通过 MCP 或 Web 页面快速定位问题。数据模型使用统一的 `type` 字段区分事件种类，当前只使用 `type=log`（未来会扩展 `network`/`storage`/`env` 等浏览器 Coding Tools 事件，复用同一套接口，无需升级客户端协议）。

- **上报端点**：`POST /api/probe/ingest`（单条）、`POST /api/probe/ingest/batch`（数组批量），**不需要鉴权**，方便没有 token 的调试脚本直接调用。
- **必填字段**：`app_id`（应用/项目标识，自定义字符串）、`session_id`（调试会话 id，客户端自生成，如 uuid，用于区分同一应用的不同调试会话）、`message`（当 `type=log` 时必填）。
- **可选字段**：`level`（如 `info`/`warn`/`error`/`debug`）、`location`（如 `file.ts:42`）、`payload`（任意 JSON，附加上下文数据）。

上报示例：

```bash
curl -X POST http://127.0.0.1:37891/api/probe/ingest \
  -H "Content-Type: application/json" \
  -d '{
    "app_id": "my-project",
    "session_id": "debug-8f3c",
    "level": "info",
    "message": "checkout handler received empty cart",
    "location": "src/checkout.ts:88",
    "payload": { "cartId": "c_123" }
  }'
```

- **查询方式**：
  - MCP（公开、无鉴权）：`probe_event_query`（按 `app_id`/`session_id`/`type`/`level`/`since`/`until`/关键词 `q` 过滤）、`probe_app_list`、`probe_session_list`，工具描述统一以 "Coding Tools" 措辞。
  - REST（需鉴权，与其余 `/api/*` 一致）：`GET /api/probe/events`、`GET /api/probe/events/:id`、`GET /api/probe/apps`、`GET /api/probe/sessions`。实时推送通过统一的 WebSocket 端点 `/api/realtime` 提供（订阅 topic `probe_events`），见下方 API 概览。
  - Web 控制台的"Coding Tools" Tab 提供按应用/会话/级别筛选的可视化列表与详情查看。
- **保留策略**：Coding Tools 事件按天数自动清理，默认保留 14 天，可在 Web 控制台的"设置"中调整（对应配置文件 `settings.probe_retention_days`）。

## 快速开始

### 启动本地服务

在项目根目录运行：

```bash
cargo run -- serve --host 127.0.0.1 --port 37891
```

启用鉴权：

```bash
cargo run -- serve --host 127.0.0.1 --port 37891 --auth-token your-token
```

如果只传 `--auth-token` 不传具体值，程序会自动生成随机 token：

```bash
cargo run -- serve --host 127.0.0.1 --port 37891 --auth-token
```

然后打开：

```text
http://127.0.0.1:37891
```

### Runner 本地调试

`serve` 子命令已经把 Web/API 服务和 Runner 客户端合并为同一个进程：只要额外传入 `--runner-workspace-id` / `--runner-server-url`，这一个进程就会同时提供 API/Web 服务，并在后台跑一份 Runner 客户端连接 aione-monihub 上报本机信息；不传这两个参数时 `serve` 行为和以前完全一样（纯 API/Web 服务）。

```bash
npm run dev:runner
```

该脚本已内置 `--runner-workspace-id 870968332413911040` 和 `--runner-server-url https://aione-monihub.d.cloudfame.com`。首次注册时追加一次性安装令牌；已注册机器重连不要传 `--runner-token`：

```bash
npm run dev:runner -- --runner-token <install-token>
```

### 本地联合调试

`npm run dev:local` 同样只起一个进程，默认连的是本地 aione-monihub（`http://127.0.0.1:20001`）：

```bash
npm run dev:local
```

首次注册时通过环境变量传入一次性安装令牌；已注册机器重连不要设置该变量：

```bash
MONIHUB_RUNNER_TOKEN=<install-token> npm run dev:local
```

### 前端开发模式

如需单独运行 Web 开发服务器：

```bash
cd web
npm run dev
```

默认情况下，Vite 前端会访问：

```text
http://127.0.0.1:37891
```

如需指定 API 地址：

```bash
VITE_API_BASE_URL=http://127.0.0.1:37891 npm run dev
```

### 本地服务模式

Aione CLI 支持安装为当前用户的自启动服务：

```bash
aione-cli install --host 127.0.0.1 --port 37891
aione-cli start
aione-cli status
aione-cli env sync
aione-cli restart
aione-cli stop
aione-cli uninstall
```

安装服务时也可以启用鉴权：

```bash
aione-cli install --host 127.0.0.1 --port 37891 --auth-token your-token
```

`install` 会保存所选 `serve` 参数并为当前用户启用自启动。可选参数还包括 `--config` 和 `--database`。

`install` 也会把当前 `PATH` 和可选 `PM2_HOME` 写入 `~/.aione-cli/service.env`。服务启动时会加载该文件，使 PM2 和已配置动作能够找到通过 nvm、npm 或其他用户级工具链安装的工具。终端环境变化后，请运行：

```bash
aione-cli env sync
aione-cli restart
```

平台服务后端：

- Linux：用户级 systemd unit，路径为 `~/.config/systemd/user/aione-cli.service`。
- macOS：LaunchAgent，路径为 `~/Library/LaunchAgents/com.aione-cli.plist`。
- Windows：当前用户计划任务，任务名为 `Aione CLI`，登录时触发。

查看本地路径：

```bash
cargo run -- paths
```

## Actions 使用说明

### 新增 Action

1. 进入 `Actions` Tab。
2. 点击 `Add Action`。
3. 填写字段：
   - `Name`：动作显示名称。
   - `Group`：动作分组，未填写时可使用默认分组。
   - `Working Directory`：命令执行目录，例如 `/path/to/project`。
   - `Environment Variables`：逐行填写环境变量，例如 `KEY=value`。
   - `Environment File`：环境变量文件路径，例如 `.env.local`。
   - `Operation Type`：当前固定为 `shell`。
   - `Shell Command`：实际执行的 Shell 命令。
   - `Run as user`（POSIX only，可选）：从设置页维护的凭据中挑一个。设置后子进程在 spawn 前会切换到该 OS 用户身份，要求 aione 服务以 root 启动，详见 `docs/agents/user-credentials.md`。Windows 下不显示。
4. 点击 `Save` 保存。

### 运行与停止

- `Run`：启动一次新的动作运行。
- `Restart`：重启最近一次运行；如果没有运行记录，则会启动一次运行。
- `Stop`：停止正在运行的动作。

### 日志与历史

- 卡片底部展示最近 500 行日志。
- 向下箭头按钮可滚动到日志底部。
- 橡皮擦按钮可清空当前运行日志。
- 放大按钮可打开日志详情弹窗。
- 历史按钮可查看该动作的历史执行记录。

## PM2 使用说明

### 前置条件

使用 PM2 功能前，系统需要安装 PM2：

```bash
npm install -g pm2
pm2 -v
```

### 新增 PM2 Task

1. 进入 `PM2` Tab。
2. 点击 `Add PM2 Task`。
3. 填写字段：
   - `Name`：PM2 进程名称。
   - `Namespace`：PM2 namespace，未填写时使用默认 namespace。
   - `Working Directory`：命令执行目录。
   - `Shell Command`：PM2 要启动的命令，例如 `npm run dev`。
4. 点击 `Add` 创建任务。

### 进程操作

- `Start`：启动离线进程。
- `Stop`：停止在线进程。
- `Restart`：重启进程。
- `Reload`：重载进程。
- 删除按钮：删除 PM2 进程。
- `Flush Logs`：清空全部 PM2 日志。
- `Save`：保存当前 PM2 进程列表状态。

### 日志操作

每个 PM2 进程卡片展示最近 500 行日志。用户可以滚动到底部、清空当前进程日志，或展开日志详情。

## 配置与数据存储

首次启动时，Aione CLI 会创建默认配置文件：

```text
~/.aione-cli/config.yaml
```

本地历史和会话元数据保存在 SQLite 数据库中：

```text
~/.aione-cli/aione.sqlite
```

默认配置包含 `pm2`、`codex`、`claude` 等 starter templates。命令定义示例：

```yaml
commands:
  - id: pm2-logs
    name: PM2 Logs
    group: pm2
    description: Show PM2 logs for an app.
    command: pm2 logs {{app}}
    params:
      app:
        type: string
        required: true
        description: PM2 app name or id.
    parser:
      type: raw
```

## API 概览

常用 API 包括：

- `GET /api/health`
- `GET /api/commands`
- `POST /api/commands/{id}/run`
- `GET /api/runs`
- `GET /api/sessions`
- `POST /api/sessions`
- `POST /api/sessions/{id}/send`
- `GET /api/sessions/{id}/events`
- `DELETE /api/sessions/{id}`
- `GET /api/actions`
- `POST /api/actions`
- `PUT /api/actions/{id}`
- `DELETE /api/actions/{id}`
- `GET /api/action-runs`
- `POST /api/action-runs/{id}/stop`
- `POST /api/action-runs/{id}/restart`
- `POST /api/action-runs/{id}/clear-logs`
- `GET /api/pm2/processes`
- `POST /api/pm2/processes`
- `POST /api/pm2/processes/{id}/start`
- `POST /api/pm2/processes/{id}/stop`
- `POST /api/pm2/processes/{id}/restart`
- `POST /api/pm2/processes/{id}/reload`
- `DELETE /api/pm2/processes/{id}`
- `POST /api/pm2/logs/flush`
- `POST /api/pm2/processes/{id}/logs/flush`
- `POST /api/pm2/save`
- `GET /api/term-grid/links`
- `POST /api/term-grid/links`
- `DELETE /api/term-grid/links/{id}`
- `GET /api/term-grid/actions`
- `POST /api/term-grid/actions/{id}/run`
- `POST /api/probe/ingest` — 免鉴权，Coding Tools 事件上报，详见 [AI Debug Coding Tools](#ai-debug-coding-tools)
- `POST /api/probe/ingest/batch` — 免鉴权，Coding Tools 事件批量上报
- `GET /api/probe/events`
- `GET /api/probe/events/{id}`
- `GET /api/probe/apps`
- `GET /api/probe/sessions`
- `GET /api/realtime` — WebSocket 实时推送端点，统一承载各模块（action_runs / pm2_processes / term_grid_actions / runs / probe_events）topic 的 snapshot 与 delta
- `POST /mcp` — MCP JSON-RPC 2.0 接口，详见 [MCP 接口](#mcp-接口)

## 常见问题

### PM2 页面提示不可用怎么办？

请确认当前系统已安装 PM2，并且 Aione CLI 服务进程能够在 `PATH` 中找到 `pm2`。如果是服务模式运行，更新终端环境后需要执行：

```bash
aione-cli env sync
aione-cli restart
```

### 为什么看不到新创建或修改的进程？

PM2 页面会定时刷新。如果状态没有更新，可检查后端服务是否正常、PM2 是否可用、命令是否启动成功，以及筛选条件或搜索关键字是否隐藏了目标进程。

### Actions 运行失败如何排查？

优先检查：

- `Shell Command` 是否能在终端直接运行。
- `Working Directory` 是否存在。
- 环境变量和环境文件路径是否正确。
- 日志中的 `stderr` 输出。
- 执行历史中的退出状态和输出内容。

## 截图索引

以下截图已按当前文件名插入本文档：

- `dark-actino-add.png`
- `dark-action-list.png`
- `dark-pm2-add.png`
- `dark-pm2-list.png`
- `light-action-add.png`
- `light-actions.png`
- `light-pm2-add.png`
- `light-pm2-list.png`
