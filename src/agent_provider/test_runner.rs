//! Provider 连通性测试报告。
//!
//! 早期这里有 `Transport` / `HttpTransport` / `list_models_url` /
//! `chat_request` / `chat_headers` / `extract_model_ids` / `run_test`
//! 一整套手写 LLM HTTP 传输层。迁到 rig-core（见
//! `src/agent_provider/rig_provider.rs`）之后这些都被取代，本文件只剩
//! 一个 `TestReport` 结构体作为对外契约 —— `api::test_provider` 返回
//! 它的 JSON 给前端 `useTestProvider` 钩子使用。

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct TestReport {
    pub list_ok: bool,
    pub chat_ok: bool,
    pub latency_ms: u64,
    pub error: Option<String>,
}
