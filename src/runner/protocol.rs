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
    pub resolved_prompt: String,
    pub idle_timeout_seconds: u64,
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
            resolved_prompt: "请完成任务".to_string(),
            idle_timeout_seconds: 300,
        };
        let value = serde_json::to_value(&payload).expect("serialize");
        let parsed: AgentTaskDispatchPayload = serde_json::from_value(value).expect("deserialize");
        assert_eq!(parsed.execution_id, "exec-1");
        assert_eq!(parsed.cli_provider, "codex");
        assert_eq!(parsed.resolved_prompt, "请完成任务");
        assert_eq!(parsed.idle_timeout_seconds, 300);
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
