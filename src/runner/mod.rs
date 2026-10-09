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
//! - [`task_executor`]：智能体任务执行（AgentTaskDispatch → 子进程 → HTTP 结果回传）。
//! - [`client`]：WebSocket 客户端本体（连接、握手、心跳、下行指令分发）。
//! - [`upgrade`]：`aione-cli runner upgrade` 子命令的自更新流程。

pub mod agent_scan;
pub mod client;
pub mod identity;
pub mod protocol;
pub mod signature;
pub mod sysinfo_collector;
pub mod task_executor;
pub mod upgrade;

/// 客户端心跳间隔。design.md D4：远小于服务端 `RUNNER_HEARTBEAT_TIMEOUT`
/// (60s)，留出网络抖动/服务端处理延迟余量。
pub const HEARTBEAT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);
