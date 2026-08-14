# 提案：新增 MCP Server，支持远程管理 Action / PM2 / Term-Grid Grid

## Why

aione-cli 目前只通过 REST API + Web UI 暴露 action、pm2 进程、term-grid 的管理能力，客户端只能是浏览器或手写 HTTP 调用方。AI agent 生态里事实上的远程能力协议是 MCP（Model Context Protocol），目前项目没有任何 MCP 接口，AI agent 无法以标准化、可发现（tool schema 自描述）的方式远程创建/启动/停止/重启 action 和 pm2 进程，也无法操作 term-grid 中某个 `.tg` 文件下某个 grid（cell）。

## What Changes

- 新增 `src/mcp.rs` 模块，实现一个最小化的 MCP JSON-RPC 2.0 server（`initialize` / `tools/list` / `tools/call` / `ping`），不引入外部 MCP SDK crate，手写协议处理，风格与现有手写 SSE 端点（`action-runs/:id/events` 等）保持一致。
- 挂载新路由 `POST /mcp` 到 `api::router()` 的**公开**子路由组（与 `/api/auth/status`、`/api/probe/ingest` 等同层），**不**走 `require_auth` 中间件，**不**检查 token / cookie / API key，**不**新增任何鉴权机制。MCP 是面向本地 AI agent 接入的远程控制协议，按设计保持开放。说明：`/api/probe/ingest` 是 **Coding Tools** 模块（对外统一称为 Coding Tools；底层 HTTP 路径沿用历史 `probe` 命名，后端代码与 Rust 标识符仍使用 `probe`）的事件上报端点。
- `GET /api/mcp/info`（仅供前端 SettingsDialog 展示连接信息用）同样移到公开路由组，响应中 `token` 字段固定为 `null`（因为已经不再需要）。
- 新增以下 MCP tools，全部直接调用既有的 `ActionRunManager` / `crate::pm2` / `crate::term_grid` / `ProbeEventManager` 能力，不重新实现业务逻辑：
  - **Action**：`action_list`、`action_create`、`action_run`、`action_run_list`、`action_run_stop`、`action_run_restart`
  - **PM2**：`pm2_list`、`pm2_create`、`pm2_start`、`pm2_stop`、`pm2_restart`
  - **Term-Grid**：`term_grid_list_links`、`term_grid_list_grids`、`term_grid_run_grid`
  - **Coding Tools**（对外模块名；底层 HTTP 路径沿用历史 `probe` 命名，tool id 保留 `probe_*` 前缀以维持与现有 REST API 的语义一致性）：`probe_event_query`、`probe_app_list`、`probe_session_list`
- Term-Grid 的 grid 停止/重启**不新增独立 tool**：grid 在底层通过 `term_grid::find_action` 被解析为普通 `CommandDefinition` 并交给同一个 `ActionRunManager` 执行，产生与普通 action 相同结构的 run（`term-grid:{link}:{file}:{cell}` 只是 action id 的命名空间前缀）。因此 grid 的停止/重启直接复用 `action_run_stop` / `action_run_restart`（这两个 tool 按 **run id** 寻址，而不是按 action id），与 `src/api.rs` 中 `restart_action_run` 处理器"stop by run id → 轮询状态离开 Running → 从 `config.commands` 或 `term_grid::find_action` 重新解析 action → 重新 run"的既有模式完全一致。
- `main.rs` 新增 `mod mcp;` 模块声明。

## Impact

- **受影响代码**：`src/main.rs`（新增模块声明）、`src/api.rs`（把 `/mcp` 与 `/api/mcp/info` 两条路由从受保护组中移出，挂载到公开组，复用现有 `AppState`）、新增 `src/mcp.rs`。
- **受影响规范**：新增 capability `mcp-server`（本提案的 spec delta）。
- **不受影响**：现有受保护 REST API 路由、Web UI、`require_auth` 中间件、`AppState`、action/pm2/term-grid 的既有业务逻辑均不改变行为。MCP 只是新增的一个公开协议入口，复用同一套 `AppState`。
- **用户影响**：任何能访问到该端点的客户端（包括本地 AI agent、调试脚本、未登录浏览器等）都可以通过标准 MCP 协议（`POST /mcp`）发现并调用上述工具，实现对 action、pm2、term-grid grid 的远程创建/启动/停止/重启。考虑到 MCP 端点通常仅暴露在 `127.0.0.1` 的本地端口上，这种"无鉴权"是设计选择而非疏漏。
