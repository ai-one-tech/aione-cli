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
aione-cli restart
aione-cli stop
aione-cli uninstall
```

安装服务时也可以启用鉴权：

```bash
aione-cli install --host 127.0.0.1 --port 37891 --auth-token your-token
```

`install` 会保存所选 `serve` 参数并为当前用户启用自启动。可选参数还包括 `--config` 和 `--database`。

后台创建的交互式 Terminal 会优先使用当前用户的登录 Shell，并以 login + interactive 模式启动。macOS 常见的 zsh 配置会因此加载 `.zprofile` 和 `.zshrc` 中的初始化脚本、函数与 alias。一次性 Action 命令和 PM2 调用会通过登录 Shell 执行，使通过 nvm、npm 或其他用户级工具链安装的工具可以从 Shell 初始化脚本中解析；如果使用的是不兼容脚本语法的 Shell，则脚本命令回退到普通 `sh` 模式。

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

## 常见问题

### PM2 页面提示不可用怎么办？

请确认当前用户的登录 Shell 初始化脚本中可以找到 `pm2`，例如手动打开终端后执行 `pm2 --version` 能正常输出。服务模式运行时，修改 Shell 初始化脚本或更新二进制后需要重启服务：

```bash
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
