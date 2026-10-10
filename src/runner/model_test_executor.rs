//! 模型可用性测试执行器（对应 aione-monihub `runner_provider_models`
//! 模块）。
//!
//! 职责：
//! - 接收 `/runner_ws` 下行的 `ModelTestDispatch`，调用 [`super::cli_invoker`]
//!   统一执行层按 `cli_provider` + `model_id` 跑一句极简探测 prompt。
//! - 子进程成功退出（非超时）→ `available`；失败或超时 → `unavailable`。
//! - 通过 HTTP `POST /runner/model-tests/{test_id}/result` 回传结果。
//!
//! 与 [`super::task_executor::TaskExecutor`] 的差异：模型测试相互独立、无需
//! 串行队列（并发上限由 `cli_invoker` 统一兜底），也不需要本地去重/断线重发
//! 缓存——测试失败时服务端侧直接呈现 `unavailable`，用户可重新点击批量测试。

use anyhow::{anyhow, bail, Context};
use chrono::Utc;
use serde::Serialize;
use tokio::sync::Mutex;

use super::cli_invoker::{
    CliInvoker, InvocationPurpose, InvocationRequest, InvocationStatus, PROBE_PROMPT,
};
use super::protocol::ModelTestDispatchPayload;
use super::signature;

#[derive(Debug, Clone, Serialize)]
struct ModelTestResultPayload {
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[derive(Debug, Clone)]
struct ExecutorIdentity {
    runner_id: String,
    runner_secret: String,
}

#[derive(Clone)]
pub struct ModelTestExecutor {
    http_client: reqwest::Client,
    server_url: String,
    identity: std::sync::Arc<Mutex<Option<ExecutorIdentity>>>,
    cli_invoker: CliInvoker,
}

impl ModelTestExecutor {
    pub fn new(http_client: reqwest::Client, server_url: &str, cli_invoker: CliInvoker) -> Self {
        Self {
            http_client,
            server_url: server_url.trim().trim_end_matches('/').to_string(),
            identity: std::sync::Arc::new(Mutex::new(None)),
            cli_invoker,
        }
    }

    pub async fn set_identity(&self, runner_id: &str, runner_secret: &str) {
        *self.identity.lock().await = Some(ExecutorIdentity {
            runner_id: runner_id.to_string(),
            runner_secret: runner_secret.to_string(),
        });
    }

    /// WS 主循环收到 ModelTestDispatch 时调用；内部 spawn 异步处理，
    /// 不阻塞 WS 读循环。
    pub fn handle_dispatch(&self, payload: ModelTestDispatchPayload) {
        let executor = self.clone();
        // payload 会被 move 进下面的 async 闭包；先 clone 出 test_id 给
        // catch-all 错误日志用，否则这条最外层兜底日志会丢失关联 ID。
        let test_id = payload.test_id.clone();
        tokio::spawn(async move {
            if let Err(error) = executor.handle_dispatch_inner(payload).await {
                tracing::warn!(test_id = %test_id, %error, "model test dispatch handling failed");
            }
        });
    }

    async fn handle_dispatch_inner(&self, payload: ModelTestDispatchPayload) -> anyhow::Result<()> {
        tracing::info!(
            test_id = %payload.test_id,
            cli_provider = %payload.cli_provider,
            model_id = %payload.model_id,
            "starting model test execution"
        );
        let outcome = self
            .cli_invoker
            .invoke(InvocationRequest {
                correlation_id: payload.test_id.clone(),
                purpose: InvocationPurpose::ModelTest,
                provider: payload.cli_provider.clone(),
                model: Some(payload.model_id.clone()),
                prompt: PROBE_PROMPT.to_string(),
                idle_timeout_seconds: payload.idle_timeout_seconds,
                extra_env: Vec::new(),
            })
            .await;
        let invocation_id = outcome.invocation_id.clone();

        let (status, message) = match outcome.status {
            InvocationStatus::Success => ("available", Some(outcome.stdout)),
            _ => (
                "unavailable",
                outcome.error_message.or(Some(outcome.stdout)),
            ),
        };
        tracing::info!(
            test_id = %payload.test_id,
            model_id = %payload.model_id,
            status,
            "model test execution finished"
        );
        self.report_result(&payload.test_id, &invocation_id, status, message)
            .await
    }

    async fn report_result(
        &self,
        test_id: &str,
        invocation_id: &str,
        status: &'static str,
        message: Option<String>,
    ) -> anyhow::Result<()> {
        let identity = self.identity.lock().await.clone();
        let Some(identity) = identity else {
            self.cli_invoker
                .mark_report_failed(invocation_id, "runner identity not ready");
            bail!("runner identity not ready; cannot report model test result");
        };

        let secret_hash = signature::hash_secret(&identity.runner_secret);
        let timestamp = Utc::now();
        // 与服务端 runners/http_auth.rs 完全一致的签名串：
        // HMAC-SHA256(secret_hash, "{test_id}|{timestamp}")
        let signature_value = signature::sign(&secret_hash, test_id, &timestamp)
            .ok_or_else(|| anyhow!("failed to sign runner http request"))?;
        let url = format!("{}/runner/model-tests/{}/result", self.server_url, test_id);

        // 构造 payload 会 move 掉 message；先 clone 一份给成功日志用，这样
        // 即使判定为 unavailable，日志里也能直接看到原因，不用再翻 HTTP body。
        let message_for_log = message.clone();
        let response = self
            .http_client
            .post(&url)
            .header("X-Runner-Id", identity.runner_id)
            .header("X-Timestamp", timestamp.to_rfc3339())
            .header("X-Signature", signature_value)
            .json(&ModelTestResultPayload { status, message })
            .send()
            .await
            .with_context(|| format!("posting model test result to {url}"))?;

        let response_status = response.status();
        if !response_status.is_success() {
            let body = response.text().await.unwrap_or_default();
            self.cli_invoker.mark_report_failed(
                invocation_id,
                &format!("HTTP {response_status}, body={body}"),
            );
            bail!("model test result rejected by server: HTTP {response_status}, body={body}");
        }
        self.cli_invoker.mark_report_accepted(invocation_id);
        tracing::info!(
            test_id,
            status,
            message = ?message_for_log,
            "model test result accepted by server"
        );
        Ok(())
    }
}
