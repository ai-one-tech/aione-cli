//! Runner 客户端：把 aione-cli 改造成 aione-monihub `/runner_ws` 协议的
//! 长驻客户端（见 openspec `runner-client-aione-cli` 变更）。
//!
//! 子模块职责：
//! - [`identity`]：持久身份（`machine_id` 跨重启/跨升级不变）+ 一机一
//!   workspace 的本地预检。
//! - [`protocol`]：手工镜像服务端 `RunnerEnvelope` 等协议结构体。
//! - [`signature`]：与服务端一致的 HMAC-SHA256 签名实现。
//! - [`sysinfo_collector`]：硬件/软件信息采集，填充 Register/Heartbeat payload。
//! - [`agent_scan`]：Agent / Skills / MCP 只读发现，产出 `AgentScanResult`。
//! - [`cli_invoker`]：统一 CLI 调用层（注册表 + 预检 + 并发上限 + 双重超时 +
//!   结构化日志/历史落库），供 `task_executor` / `model_test_executor` 共用。
//!   设计见 `docs/superpowers/specs/2026-10-09-cli-invoker-design.md`。
//! - [`task_executor`]：智能体任务执行（AgentTaskDispatch → cli_invoker → HTTP 结果回传）。
//! - [`model_test_executor`]：模型可用性测试（ModelTestDispatch → cli_invoker → HTTP 结果回传）。
//! - [`fs_list`]：目录浏览（FsListRequest → FsListResponse，只读；可选返回文件）。
//! - [`fs_read`]：文本文件读取（FsReadRequest → FsReadResponse，只读、限定查看目录内）。
//! - [`prepare_code`]：流水线代码目录准备（PrepareCodeRequest → PrepareCodeResponse，切分支、拉取、worktree）。
//! - [`control`]：控制面（状态快照 / 事件日志 / restart·pause·resume 命令，经 sqlite 跨进程桥接）。
//! - [`api`]：Runner 管理页面的 HTTP 接口（`/api/runner/*`）。
//! - [`client`]：WebSocket 客户端本体（连接、握手、心跳、下行指令分发）。
//! - [`upgrade`]：`aione-cli runner upgrade` 子命令的自更新流程。

pub mod adapter;
pub mod agent_scan;
pub mod api;
pub mod cli_invoker;
pub mod client;
pub mod commit_message;
pub mod control;
pub mod exec_log;
pub mod fs_list;
pub mod fs_read;
pub mod git_report;
pub mod identity;
pub mod model_test_executor;
pub mod prepare_code;
pub mod process_runner;
pub mod protocol;
pub mod rich_input;
pub mod session_runner;
pub mod signature;
pub mod sysinfo_collector;
pub mod task_executor;
pub mod upgrade;

/// 客户端心跳间隔。design.md D4：远小于服务端 `RUNNER_HEARTBEAT_TIMEOUT`
/// (60s)，留出网络抖动/服务端处理延迟余量。
pub const HEARTBEAT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);
