//! Runner 协议结构体：手工镜像 aione-monihub 服务端
//! `apps/server/src/runners/protocol.rs` 的字段定义。
//!
//! 两边各自维护一份一致的 Rust struct（而非共享 crate）是 design.md D3 的
//! 明确决策——字段少且稳定，手工对齐的维护成本低于引入跨仓库发布/版本
//! 同步的复杂度。**修改前务必对照服务端源文件**，保持字段名、类型、
//! `msg_type` 常量值完全一致。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use uuid::Uuid;

pub const REGISTER: &str = "Register";
pub const REGISTER_ACK: &str = "RegisterAck";
pub const REGISTER_NACK: &str = "RegisterNack";
pub const HEARTBEAT: &str = "Heartbeat";
pub const AGENT_SCAN_RESULT: &str = "AgentScanResult";
pub const SCAN_AGENTS_REQUEST: &str = "ScanAgentsRequest";
/// 服务端 → Runner 下行指令：下发一次智能体任务执行。
/// 首次下发与超时重试下发使用完全相同的消息结构与字段。
pub const AGENT_TASK_DISPATCH: &str = "AgentTaskDispatch";
/// 服务端 → Runner 下行指令：下发一次模型可用性测试。
/// Runner 用指定 `cli_provider` + `model_id` 跑一次极简探测 prompt，
/// 完成后通过 HTTP 回传 `/runner/model-tests/{test_id}/result`。
pub const MODEL_TEST_DISPATCH: &str = "ModelTestDispatch";
/// Runner → 服务端：分片上报执行日志。
pub const AGENT_EXECUTION_LOG: &str = "AgentExecutionLog";
/// 服务端 → Runner：日志分片确认（携带已落库的最大连续序号）。
pub const AGENT_EXECUTION_LOG_ACK: &str = "AgentExecutionLogAck";
/// 服务端 → Runner：取消一次执行中或排队中的任务。
/// 会话式执行下为「中断当前轮」，会话进程保持存活。
pub const AGENT_TASK_CANCEL: &str = "AgentTaskCancel";
/// 服务端 → Runner：向执行中的会话追加输入（steer）。
pub const AGENT_TASK_INPUT: &str = "AgentTaskInput";

/// 服务端 → Runner：请求列出某目录的直接子目录。
pub const FS_LIST_REQUEST: &str = "FsListRequest";
/// Runner → 服务端：目录列举结果。
pub const FS_LIST_RESPONSE: &str = "FsListResponse";
/// 服务端 → Runner：读取某个文本文件内容。
pub const FS_READ_REQUEST: &str = "FsReadRequest";
/// Runner → 服务端：文件读取结果。
pub const FS_READ_RESPONSE: &str = "FsReadResponse";

/// 服务端 → Runner：准备/清理流水线应用的代码目录。
pub const PREPARE_CODE_REQUEST: &str = "PrepareCodeRequest";
/// Runner → 服务端：代码目录准备/清理结果。
pub const PREPARE_CODE_RESPONSE: &str = "PrepareCodeResponse";

/// 服务端 → Runner：全量下发需要监控 git 状态的应用目录。
pub const GIT_WATCH_SET: &str = "GitWatchSet";
/// Runner → 服务端：上报有变化的应用 git 状态（仅本地状态，不联网）。
pub const GIT_STATUS_REPORT: &str = "GitStatusReport";
/// 服务端 ↔ Runner：手动刷新（先 fetch 再重算状态）。
pub const GIT_REFRESH_REQUEST: &str = "GitRefreshRequest";
pub const GIT_REFRESH_RESPONSE: &str = "GitRefreshResponse";
/// 服务端 ↔ Runner：git 写操作（pull / push / commit）。
pub const GIT_OP_REQUEST: &str = "GitOpRequest";
pub const GIT_OP_RESPONSE: &str = "GitOpResponse";

/// 能力标识：与服务端 `runners/protocol.rs` 的 `CAP_*` 保持一致。
pub const CAP_LOG_STREAM: &str = "log_stream";
pub const CAP_TASK_CANCEL: &str = "task_cancel";
pub const CAP_WORK_DIR: &str = "work_dir";
pub const CAP_FS_LIST: &str = "fs_list";
/// 支持 `FsReadRequest`，且 `FsListRequest` 支持 `include_files`。
pub const CAP_FS_READ: &str = "fs_read";
pub const CAP_PREPARE_CODE: &str = "prepare_code";
pub const CAP_GIT: &str = "git";
/// 支持把节点任务工具作为 MCP 注入 CLI（服务端据此决定是否下发 `task_tools`）。
pub const CAP_TASK_TOOLS: &str = "task_tools";
/// 支持会话式执行：执行中追加输入、中断当前轮、结束后续聊（`session_id`）。
pub const CAP_TASK_INPUT: &str = "task_input";
/// 支持图片、额外目录与展示文本（`display_text` / `images` / `extra_dirs`）。
pub const CAP_TASK_RICH_INPUT: &str = "task_rich_input";
/// 续聊支持 `fresh_session`（清除记忆：同一执行记录内开新 CLI 会话）。
pub const CAP_TASK_FRESH_SESSION: &str = "task_fresh_session";
/// 单条 `AgentExecutionLog` 消息的最大分片数 / 单分片最大字节数（与服务端一致）。
pub const MAX_LOG_CHUNKS_PER_MESSAGE: usize = 20;
pub const MAX_LOG_CHUNK_BYTES: usize = 16 * 1024;

pub const PING: &str = "Ping";
pub const PONG: &str = "Pong";
pub const ACK: &str = "Ack";
pub const NACK: &str = "Nack";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerEnvelope {
    pub msg_id: String,
    pub msg_type: String,
    pub timestamp: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_msg_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

impl RunnerEnvelope {
    pub fn new(msg_type: &str, payload: Option<JsonValue>) -> Self {
        Self {
            msg_id: Uuid::new_v4().to_string(),
            msg_type: msg_type.to_string(),
            timestamp: Utc::now(),
            payload,
            ref_msg_id: None,
            signature: None,
        }
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentTaskDispatchPayload {
    pub execution_id: String,
    pub cli_provider: String,
    /// 使用时指定的模型；为空表示沿用 CLI 默认模型。
    #[serde(default)]
    pub model_id: Option<String>,
    pub resolved_prompt: String,
    pub idle_timeout_seconds: u64,
    /// 智能体 CLI 的工作目录（绝对路径）；为空时使用 Runner 默认目录。
    #[serde(default)]
    pub work_dir: Option<String>,
    /// 本次执行选中的技能名称；Runner 启动前需确认本机已安装。旧服务端不下发。
    #[serde(default)]
    pub skills: Vec<String>,
    /// MoniHub 节点任务工具的 MCP 入口与令牌；旧服务端不下发。
    #[serde(default)]
    pub task_tools: Option<TaskToolsGrant>,
    /// 续聊：同一执行的后续一轮，值为上一轮回传的 provider 会话 id。
    /// Runner 优先复用存活的会话进程，进程已丢失时按该 id 用 CLI 续接。旧服务端不下发。
    #[serde(default)]
    pub session_id: Option<String>,
    /// 续聊时服务端已落库的最大日志序号；新分片从其后继续编号。
    #[serde(default)]
    pub log_base_seq: i64,
    /// 写入 `user` 日志的展示内容；为空则用 `resolved_prompt`。旧服务端不下发。
    #[serde(default)]
    pub display_text: Option<String>,
    /// 本轮附带的图片（base64 内联）。旧服务端不下发。
    #[serde(default)]
    pub images: Vec<RunnerImage>,
    /// 本轮额外可访问的应用代码目录。旧服务端不下发。
    #[serde(default)]
    pub extra_dirs: Vec<ExtraDir>,
    /// 清除记忆后的续聊：关闭存活的会话进程，以全新 CLI 会话执行本轮（不 resume）。旧服务端不下发。
    #[serde(default)]
    pub fresh_session: bool,
}

/// 内联图片：落到临时文件后以路径形式交给智能体。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RunnerImage {
    pub name: String,
    pub mime: String,
    pub data_base64: String,
}

/// 额外可访问的应用目录；`access` 为 `read` 或 `write`。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtraDir {
    pub app_id: String,
    pub name: String,
    pub dir: String,
    pub access: String,
    /// 服务端对该应用准备代码目录的结果；Runner 据此把「检出 / 更新仓库」步骤记入执行日志。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepare: Option<ExtraDirPrepare>,
}

/// 应用代码目录的准备结果。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtraDirPrepare {
    pub branch: String,
    /// 本次是否首次克隆
    #[serde(default)]
    pub cloned: bool,
    /// `synced` / `skipped_dirty` / `update_failed`
    #[serde(default)]
    pub sync: Option<String>,
    #[serde(default)]
    pub notice: Option<String>,
}

impl ExtraDirPrepare {
    /// 转成执行日志里的「检出 / 更新仓库」步骤：复用 `tool_call` 日志，
    /// 内容 `{name, input}` 之外带 `step_kind`（checkout / update）与 `status`（done / failed）。
    pub fn to_step_log(&self, app_name: &str) -> (&'static str, String) {
        let branch = &self.branch;
        let notice = self.notice.clone().unwrap_or_default();
        let (step_kind, status, title, detail) = match self.sync.as_deref() {
            Some("update_failed") => (
                "update",
                "failed",
                format!("更新仓库失败：{app_name}（分支 {branch}）"),
                notice,
            ),
            Some("skipped_dirty") => (
                "update",
                "done",
                format!("更新仓库：{app_name}（分支 {branch}）"),
                notice,
            ),
            _ if self.cloned => (
                "checkout",
                "done",
                format!("检出仓库：{app_name}（分支 {branch}）"),
                "首次检出".to_string(),
            ),
            _ => (
                "update",
                "done",
                format!("更新仓库：{app_name}（分支 {branch}）"),
                "已更新到最新".to_string(),
            ),
        };
        (
            "tool_call",
            serde_json::json!({
                "name": title,
                "input": detail,
                "step_kind": step_kind,
                "status": status,
            })
            .to_string(),
        )
    }
}

/// 追加输入载荷：只在轮进行中有效。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentTaskInputPayload {
    pub execution_id: String,
    pub text: String,
    /// 本条输入选中的技能名称（按适配器规则作为前缀并入文本）。
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub display_text: Option<String>,
    #[serde(default)]
    pub images: Vec<RunnerImage>,
    #[serde(default)]
    pub extra_dirs: Vec<ExtraDir>,
}

/// 节点任务工具授权：拉起 CLI 时据此配置 MCP；令牌只经环境变量传递，不得写入命令行或日志。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskToolsGrant {
    pub mcp_url: String,
    pub token: String,
}

/// 单个日志分片：`seq` 在同一执行内从 1 起单调递增。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentLogChunk {
    pub seq: i64,
    /// text / tool_call / error / raw / done
    pub kind: String,
    pub content: String,
    pub ts: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentExecutionLogPayload {
    pub execution_id: String,
    pub chunks: Vec<AgentLogChunk>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentExecutionLogAckPayload {
    pub execution_id: String,
    pub acked_seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentTaskCancelPayload {
    pub execution_id: String,
}

/// `FsListRequest` 载荷；`path` 为空表示 Runner 默认工作目录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsListRequestPayload {
    pub request_id: String,
    #[serde(default)]
    pub path: Option<String>,
    /// 同时返回文件（名称、大小）。
    #[serde(default)]
    pub include_files: bool,
    /// 访问范围根目录：规范化后的路径须位于其内（含符号链接）。
    #[serde(default)]
    pub root: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FsDirEntry {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FsFileEntry {
    pub name: String,
    pub size: u64,
    #[serde(default)]
    pub symlink: bool,
}

/// `FsReadRequest` 载荷。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsReadRequestPayload {
    pub request_id: String,
    pub path: String,
    pub root: String,
    pub max_bytes: u64,
}

/// `FsReadResponse` 载荷：`error` 非空为失败；`reason`（`binary` / `too_large`）表示不可预览。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FsReadResponsePayload {
    pub request_id: String,
    pub path: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// `FsListResponse` 载荷：出错时 `error` 非空（含绝对路径）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsListResponsePayload {
    pub request_id: String,
    pub path: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub dirs: Vec<FsDirEntry>,
    #[serde(default)]
    pub files: Vec<FsFileEntry>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub error: Option<String>,
}

/// `PrepareCodeRequest` 中的单个应用（与服务端字段一致）。凭证不下发，使用本机已有的 git 访问方式。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrepareCodeApp {
    pub app_id: String,
    pub app_name: String,
    pub base_dir: String,
    pub repository_url: String,
    pub branch: String,
    #[serde(default)]
    pub worktree_dir: Option<String>,
}

/// `PrepareCodeRequest` 载荷：`action` 为 `prepare` 或 `cleanup`，`mode` 为 `shared` 或 `worktree`。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrepareCodeRequestPayload {
    pub request_id: String,
    pub action: String,
    pub mode: String,
    pub node_id: String,
    pub apps: Vec<PrepareCodeApp>,
}

/// 单个应用的准备结果；失败时 `error` 非空（含仓库、分支、目录与环节）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct PrepareCodeAppResult {
    pub app_id: String,
    pub dir: Option<String>,
    /// `synced` / `skipped_dirty` / `update_failed`（已有目录更新失败，沿用上次更新成功的代码）
    pub sync: Option<String>,
    pub notice: Option<String>,
    /// 本次是否首次克隆（首次检出失败整体报错，不会走到「更新失败」）
    #[serde(default)]
    pub cloned: bool,
    pub temp_branch: Option<String>,
    pub error: Option<String>,
}

/// `PrepareCodeResponse` 载荷。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct PrepareCodeResponsePayload {
    pub request_id: String,
    pub apps: Vec<PrepareCodeAppResult>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelTestDispatchPayload {
    pub test_id: String,
    pub cli_provider: String,
    /// 待测试的模型标识，Runner 据此覆盖 CLI 默认模型。
    pub model_id: String,
    pub idle_timeout_seconds: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunnerRegisterPayload {
    pub machine_id: String,
    pub workspace_id: String,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub runner_version: Option<String>,
    #[serde(default)]
    pub computer_name: Option<String>,
    #[serde(default)]
    pub ip: Option<String>,
    #[serde(default)]
    pub os_name: Option<String>,
    #[serde(default)]
    pub os_version: Option<String>,
    #[serde(default)]
    pub mac_addresses: Option<String>,
    #[serde(default)]
    pub internal_ips: Option<String>,
    #[serde(default)]
    pub public_ip: Option<String>,
    #[serde(default)]
    pub cpu: Option<String>,
    #[serde(default)]
    pub memory: Option<String>,
    /// 声明本 Runner 支持的新协议能力，服务端据此决定是否下发新消息/字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<String>>,
    /// 代码根目录（绝对路径）：服务端在其下按「工作空间/项目/流水线/应用编码@分支」生成各应用目录。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_root: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunnerHeartbeatPayload {
    pub runner_id: String,
    pub timestamp: DateTime<Utc>,
    #[serde(default)]
    pub runner_version: Option<String>,
    #[serde(default)]
    pub computer_name: Option<String>,
    #[serde(default)]
    pub ip: Option<String>,
    #[serde(default)]
    pub os_name: Option<String>,
    #[serde(default)]
    pub os_version: Option<String>,
    #[serde(default)]
    pub mac_addresses: Option<String>,
    #[serde(default)]
    pub internal_ips: Option<String>,
    #[serde(default)]
    pub public_ip: Option<String>,
    #[serde(default)]
    pub cpu: Option<String>,
    #[serde(default)]
    pub memory: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerAgentScanPayload {
    pub runner_id: String,
    pub machine_id: String,
    pub agents: Vec<RunnerAgentInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerAgentInfo {
    pub agent_type: String,
    pub installed: bool,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub plugins: Option<Vec<String>>,
    #[serde(default)]
    pub skills: Option<Vec<SkillInfo>>,
    #[serde(default)]
    pub mcps: Option<Vec<McpsServerInfo>>,
    /// 本机可确定的模型（向后兼容的可选字段，旧服务端忽略）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillScope {
    Global,
    Project,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillInfo {
    pub name: String,
    pub scope: SkillScope,
    /// `SKILL.md` frontmatter 的 description；旧版本不上报，服务端按可选处理。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 技能目录的绝对路径。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpsServerInfo {
    pub name: String,
    pub config: JsonValue,
}

/// 与服务端 `envelope_hmac_signing_string` 完全一致：`"{msg_id}|{rfc3339时间戳}"`。
pub fn envelope_hmac_signing_string(msg_id: &str, timestamp: &DateTime<Utc>) -> String {
    format!("{}|{}", msg_id, timestamp.to_rfc3339())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_hmac_signing_string_matching_server_format() {
        let timestamp = DateTime::parse_from_rfc3339("2026-10-08T10:00:00Z")
            .expect("timestamp")
            .with_timezone(&Utc);
        assert_eq!(
            envelope_hmac_signing_string("msg-1", &timestamp),
            "msg-1|2026-10-08T10:00:00+00:00"
        );
    }

    #[test]
    fn agent_task_dispatch_payload_round_trips() {
        let payload = AgentTaskDispatchPayload {
            execution_id: "exec-1".to_string(),
            cli_provider: "codex".to_string(),
            model_id: None,
            resolved_prompt: "请完成任务".to_string(),
            idle_timeout_seconds: 300,
            work_dir: None,
            skills: vec![],
            task_tools: None,
            session_id: None,
            log_base_seq: 0,
            display_text: None,
            images: vec![],
            extra_dirs: vec![],
            fresh_session: false,
        };
        let value = serde_json::to_value(&payload).expect("serialize");
        let parsed: AgentTaskDispatchPayload = serde_json::from_value(value).expect("deserialize");
        assert_eq!(parsed.execution_id, "exec-1");
        assert_eq!(parsed.cli_provider, "codex");
        assert_eq!(parsed.resolved_prompt, "请完成任务");
        assert_eq!(parsed.idle_timeout_seconds, 300);
    }

    #[test]
    fn old_dispatch_json_without_new_fields_still_parses() {
        let json = r#"{"execution_id":"e","cli_provider":"codex","resolved_prompt":"p","idle_timeout_seconds":5}"#;
        let parsed: AgentTaskDispatchPayload = serde_json::from_str(json).expect("parse");
        assert!(parsed.work_dir.is_none() && parsed.model_id.is_none());
        let json = r#"{"execution_id":"e","cli_provider":"codex","resolved_prompt":"p","idle_timeout_seconds":5,"work_dir":"/w"}"#;
        let parsed: AgentTaskDispatchPayload = serde_json::from_str(json).expect("parse");
        assert_eq!(parsed.work_dir.as_deref(), Some("/w"));
    }

    #[test]
    fn fs_list_payloads_match_server_shape() {
        let json = r#"{"request_id":"q1","path":"/data"}"#;
        let req: FsListRequestPayload = serde_json::from_str(json).expect("parse");
        assert_eq!(req.path.as_deref(), Some("/data"));
        let req: FsListRequestPayload =
            serde_json::from_str(r#"{"request_id":"q2"}"#).expect("parse");
        assert!(req.path.is_none());
        let resp = FsListResponsePayload {
            request_id: "q1".into(),
            path: "/data".into(),
            parent: Some("/".into()),
            dirs: vec![FsDirEntry { name: "a".into() }],
            files: Vec::new(),
            truncated: false,
            error: None,
        };
        let value = serde_json::to_value(&resp).expect("ser");
        assert_eq!(value["dirs"][0]["name"], "a");
        assert_eq!(value["request_id"], "q1");
    }

    #[test]
    fn envelope_round_trips_through_json() {
        let envelope =
            RunnerEnvelope::new(REGISTER, Some(serde_json::json!({ "machine_id": "m-1" })));
        let json = envelope.to_json().expect("serialize");
        let parsed = RunnerEnvelope::from_json(&json).expect("deserialize");
        assert_eq!(parsed.msg_type, REGISTER);
        assert_eq!(parsed.payload.unwrap()["machine_id"], "m-1");
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitWatchItem {
    pub app_id: String,
    pub dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GitWatchSetPayload {
    #[serde(default)]
    pub items: Vec<GitWatchItem>,
}

/// 未提交文件：`status` 为 porcelain 的两位状态码（如 ` M`、`??`），`path` 相对仓库根。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct GitDirtyFile {
    pub status: String,
    pub path: String,
}

/// 单个应用目录的 git 状态；`ok=false` 时 `error` 含完整目录与原因。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct GitAppStatus {
    pub app_id: String,
    pub ok: bool,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub detached: bool,
    #[serde(default)]
    pub upstream: Option<String>,
    #[serde(default)]
    pub ahead: Option<u32>,
    #[serde(default)]
    pub behind: Option<u32>,
    #[serde(default)]
    pub dirty_count: u32,
    #[serde(default)]
    pub operation: Option<String>,
    #[serde(default)]
    pub fetched_at: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    /// 未提交文件（仅「检查」请求返回，最多 200 条；总数见 `dirty_count`）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dirty_files: Vec<GitDirtyFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GitStatusReportPayload {
    pub items: Vec<GitAppStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitRefreshRequestPayload {
    pub request_id: String,
    #[serde(default)]
    pub items: Vec<GitWatchItem>,
    /// 检查模式：只读本地状态（不 fetch、不改变监控清单），并返回未提交文件列表。
    #[serde(default)]
    pub inspect: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitRefreshResponsePayload {
    pub request_id: String,
    #[serde(default)]
    pub items: Vec<GitAppStatus>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitAuthor {
    pub name: String,
    pub email: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitOpRequestPayload {
    pub request_id: String,
    pub app_id: String,
    pub dir: String,
    /// `pull` / `push` / `commit`
    pub op: String,
    #[serde(default)]
    pub author: Option<GitAuthor>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitOpResponsePayload {
    pub request_id: String,
    pub app_id: String,
    pub ok: bool,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub status: Option<GitAppStatus>,
}

#[cfg(test)]
mod task_tools_tests {
    use super::*;

    #[test]
    fn payload_without_task_tools_still_parses() {
        let json = r#"{"execution_id":"e1","cli_provider":"codex","resolved_prompt":"x","idle_timeout_seconds":1}"#;
        let p: AgentTaskDispatchPayload = serde_json::from_str(json).expect("旧服务端载荷");
        assert!(p.task_tools.is_none());
    }

    #[test]
    fn payload_with_task_tools_parses() {
        let json = r#"{"execution_id":"e1","cli_provider":"codex","resolved_prompt":"x","idle_timeout_seconds":1,
            "task_tools":{"mcp_url":"http://h/mcp-node","token":"mhnt_x"}}"#;
        let p: AgentTaskDispatchPayload = serde_json::from_str(json).expect("新服务端载荷");
        let g = p.task_tools.expect("task_tools");
        assert_eq!(g.mcp_url, "http://h/mcp-node");
        assert_eq!(g.token, "mhnt_x");
    }
}
