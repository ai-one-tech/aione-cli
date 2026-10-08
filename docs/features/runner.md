# Runner 客户端模块

## 概述

把 aione-cli 改造成 aione-monihub 的 Runner 客户端：长驻连接服务端
`/runner_ws` WebSocket 协议，完成 Register → Heartbeat → AgentScanResult
握手与周期上报，并响应服务端按需下发的"立即扫描"指令。

模块入口：`src/runner/mod.rs`；CLI 子命令：`aione-cli runner <subcommand>`。

与 aione-cli 其它既有功能（`serve`/`agent_provider`）完全独立——不同的
WebSocket 协议、不同的鉴权模型、不同的触发方式，彼此没有共享代码路径。

## 子命令

| 命令 | 说明 |
|---|---|
| `aione-cli runner start --workspace-id <id> --server-url <url> [--token <token>]` | 前台常驻运行 Runner 客户端（阻塞，直到进程被终止）。正常使用中更常见的是通过 `runner install` 把它安装为系统服务。 |
| `aione-cli runner install --workspace-id <id> --server-url <url> [--token <token>] [--start]` | 把 Runner 注册为本机常驻系统服务（Linux `systemctl --user`，Windows Service Control Manager）。`--start` 可选，安装完立即启动。 |
| `aione-cli runner upgrade [--github-token <token>]` | 检测 GitHub Releases 是否有新版本，若有则下载对应平台二进制、停止服务、原子替换、重新启动。`~/.aione-cli/config.yaml` 全程不动。 |
| `aione-cli runner precheck --workspace-id <id>` | 只读预检：本地没有身份记录，或已有记录但 `workspace_id` 一致 → 退出码 0；不一致 → 打印错误、退出码 1。不发起任何网络请求。主要供 `install.sh`/`install.ps1` 在升级/重装前调用。 |

`--token` 只在**全新机器首次安装**时需要（一次性安装令牌，由
aione-monihub 后台生成，用一次即失效）；已经成功注册过的机器重连/重启不
需要、也不应该再传 token。

## 本地身份文件语义

Runner 的持久身份存在 `~/.aione-cli/config.yaml` 的 `runner` 字段下（与
`serve` 子命令使用的其它配置项同一个文件，不同字段）：

```yaml
runner:
  machine_id: <uuid v4，首次启动生成，此后永不改变>
  runner_id: <服务端分配的 Runner ID，Register 成功后写入>
  runner_secret: <服务端一次性下发的明文密钥，Register 成功后写入>
  workspace_id: <本机绑定的 aione-monihub workspace>
  server_url: <aione-monihub 服务端地址>
```

- **`machine_id`**：只在从未安装过 Runner 的机器上生成一次。进程重启、
  版本升级（`runner upgrade` 只替换二进制，不碰这个文件）都复用同一个值，
  从而让服务端分配的 `runner_id`（前端 Runner 列表里的那一行）保持不变。
- **一机一 workspace**：本地已持久化的 `workspace_id` 与本次操作传入的
  不一致时，所有入口（`runner start`/`runner install`/`runner precheck`）
  都会在发起任何网络请求之前直接报错退出。服务端 `register_or_update_runner`
  的跨 workspace 校验是最终防线，客户端这层是用户体验优化（快速失败）。
- **`runner_secret` 是明文**：用于后续每条消息的 HMAC-SHA256 签名。写入
  时 `config.yaml` 会被设为仅当前用户可读写（POSIX `chmod 0600`；Windows
  通过 `icacls` 收紧 ACL 为仅当前用户完全控制）。**不要**把这个文件复制到
  别的机器，也不要手工编辑它——迁移/删除该文件等价于让服务端认为这是一台
  全新机器（会产生一条新的、状态独立的 Runner 记录）。

## 触发方式（Agent / Skills / MCP 发现）

扫描本机已安装的 AI Agent（claude-code/codex/gemini-cli/hermes）及其
Skills、MCP 配置，只有两种触发方式：

1. **主动一次**：Register 握手成功后立即异步执行一次，不阻塞心跳建立。
2. **被动按需**：管理员在 aione-monihub 后台对某个 Runner 点击"立即扫描"
   时，服务端通过 `/runner_ws` 下发 `ScanAgentsRequest` 消息，Runner 收到
   后立即执行一次。

**没有**本地定时循环扫描——如果没人点击"立即扫描"，上报的信息只在 Runner
每次启动时更新一次。

## 心跳与重连

客户端心跳间隔固定 15 秒（服务端超时判定是 60 秒，留足网络抖动余量）。
断线后指数退避重连（1s → 2s → 4s → … → 上限 30s），每次重连都重新走
Register 握手——服务端不维护跨连接的会话状态，`machine_id` 不变即可拿回
同一个 `runner_id`。
