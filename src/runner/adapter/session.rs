//! 会话式（stream）集成：让智能体 CLI 以长驻进程 + 双向流的方式运行，
//! 支持执行中追加输入（steer）、中断当前轮（interrupt）、轮间续聊。
//!
//! 各智能体的流协议差异收敛到 [`SessionCodec`]：
//! - claude-code：`--input-format stream-json`，stdin 逐行写 user 消息，`result` 事件标志一轮结束；
//! - codex：`codex app-server`（JSON-RPC），`turn/start` / `turn/steer` / `turn/interrupt`，
//!   `turn/completed` 通知标志一轮结束。
//!
//! codec 只做「文本行 ↔ 事件/待写入行」的纯转换，不碰进程与 IO，便于单测。

use super::AgentEvent;

/// 智能体的集成方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntegrationMode {
    /// 长驻进程 + 双向流（默认）：支持追加、中断、轮间续聊。
    Stream,
    /// 不支持流：每次执行起一个一次性进程，无法追加。
    OneShot,
}

/// 一轮的结束方式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnEnd {
    Completed,
    /// 被 interrupt 打断。
    Interrupted,
    Failed(String),
}

/// 解析一行输出后的结果。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CodecStep {
    /// 要上报的统一事件。
    pub events: Vec<AgentEvent>,
    /// 需要写回 CLI stdin 的行（不含换行符）。
    pub writes: Vec<String>,
    /// 本轮结束时 `Some`。
    pub turn_end: Option<TurnEnd>,
    /// 解析到的 provider 会话 id（用于续接）。
    pub session_id: Option<String>,
}

pub trait SessionCodec: Send {
    /// 进程启动后立刻要写入的行（握手等）。
    fn open(&mut self) -> Vec<String>;
    /// 追加一条用户输入：空闲时开启新一轮，进行中则作为追加（steer）。
    fn send_input(&mut self, text: &str) -> Vec<String>;
    /// 中断当前轮（不结束进程）。
    fn interrupt(&mut self) -> Vec<String>;
    /// 解析 stdout 的一行。
    fn on_line(&mut self, line: &str) -> CodecStep;
}

/// 会话启动方案：命令行参数 + 对应的 codec。
pub struct SessionLaunch {
    pub args: Vec<String>,
    pub codec: Box<dyn SessionCodec>,
}
