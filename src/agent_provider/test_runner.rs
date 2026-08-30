//! Provider 连通性测试。
//!
//! - `Transport` 是协议无关的 HTTP 钩子（async trait），`HttpTransport` 是
//!   `reqwest::Client` 的生产实现，`MockTransport` 注入测试。
//! - `list_models_url` / `chat_request` 按 [`Protocol`] 拼端点 + 最小请求体。
//! - `extract_model_ids` 同时兼容 OpenAI `data[]` 与 Gemini `models[].name` 两种
//!   list_models 响应格式；OpenAI 路径会同步提取 `owned_by` 字段（缺省 None）。
//! - `run_test` 跑 list + chat 双检，返回 [`TestReport`]。
//!
//! 本文件公开 API（[`run_test`] / [`list_models_url`] / [`chat_request`] /
//! [`extract_model_ids`] / [`TestReport`] / [`Transport`] / [`HttpTransport`]）
//! 将在后续任务（Provider 配置页、一键切换 Provider）中接入生产路径；当前仅
//! 单元测试引用，每个 free fn 单独标 `#[allow(dead_code)]` 以抑制 rustc 噪声。

use crate::agent_provider::providers::Protocol;
use serde::Serialize;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize)]
pub struct TestReport {
    pub list_ok: bool,
    pub chat_ok: bool,
    pub latency_ms: u64,
    pub error: Option<String>,
}

/// 协议层钩子：在 test_runner 内部使用，便于注入 mock。
#[async_trait::async_trait]
pub trait Transport: Send + Sync {
    async fn get_json(
        &self,
        url: &str,
        headers: Vec<(&str, &str)>,
    ) -> anyhow::Result<serde_json::Value>;
    async fn post_json(
        &self,
        url: &str,
        headers: Vec<(&str, &str)>,
        body: serde_json::Value,
    ) -> anyhow::Result<serde_json::Value>;
}

#[allow(dead_code)]
pub struct HttpTransport {
    pub client: reqwest::Client,
}

impl Default for HttpTransport {
    fn default() -> Self {
        Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .expect("reqwest client"),
        }
    }
}

#[async_trait::async_trait]
impl Transport for HttpTransport {
    async fn get_json(
        &self,
        url: &str,
        headers: Vec<(&str, &str)>,
    ) -> anyhow::Result<serde_json::Value> {
        let mut req = self.client.get(url);
        for (k, v) in headers {
            req = req.header(k, v);
        }
        let resp = req.send().await?;
        if !resp.status().is_success() {
            anyhow::bail!("HTTP {} for GET {url}", resp.status());
        }
        Ok(resp.json().await?)
    }
    async fn post_json(
        &self,
        url: &str,
        headers: Vec<(&str, &str)>,
        body: serde_json::Value,
    ) -> anyhow::Result<serde_json::Value> {
        let mut req = self.client.post(url).json(&body);
        for (k, v) in headers {
            req = req.header(k, v);
        }
        let resp = req.send().await?;
        if !resp.status().is_success() {
            anyhow::bail!("HTTP {} for POST {url}", resp.status());
        }
        Ok(resp.json().await?)
    }
}

// Wired in Task 11: HTTP API layer + Provider 配置页。
#[allow(dead_code)]
pub fn list_models_url(base_url: &str, protocol: &Protocol) -> String {
    let trimmed = base_url.trim_end_matches('/');
    match protocol {
        Protocol::Openai | Protocol::Anthropic => format!("{trimmed}/models"),
        Protocol::Gemini => format!("{trimmed}/models"),
        Protocol::Custom => format!("{trimmed}/models"),
    }
}

// Wired in Task 11: HTTP API layer + Provider 配置页。
#[allow(dead_code)]
pub fn chat_request(
    base_url: &str,
    protocol: &Protocol,
    model_id: &str,
) -> (String, serde_json::Value) {
    let trimmed = base_url.trim_end_matches('/');
    match protocol {
        Protocol::Openai => (
            format!("{trimmed}/chat/completions"),
            serde_json::json!({
                "model": model_id,
                "messages": [{"role": "user", "content": "ping"}],
                "max_tokens": 1,
            }),
        ),
        Protocol::Anthropic => (
            format!("{trimmed}/messages"),
            serde_json::json!({
                "model": model_id,
                "max_tokens": 1,
                "messages": [{"role": "user", "content": "ping"}],
            }),
        ),
        Protocol::Gemini => (
            format!("{trimmed}/models/{model_id}:generateContent"),
            serde_json::json!({
                "contents": [{"parts": [{"text": "ping"}]}],
                "generationConfig": {"maxOutputTokens": 1},
            }),
        ),
        Protocol::Custom => (
            format!("{trimmed}/chat/completions"),
            serde_json::json!({
                "model": model_id,
                "messages": [{"role": "user", "content": "ping"}],
                "max_tokens": 1,
            }),
        ),
    }
}

// Wired in Task 11: HTTP API layer + Provider 配置页。
///
/// 返回 `(model_id, owned_by)` 元组列表：
/// - `model_id`：上游 `/v1/models` 返回的模型 id。
/// - `owned_by`：上游 `owned_by` 字段（OpenAI 风格 `data[]` 路径会读取；
///   缺省 / 非字符串 / 不存在则为 `None`）。Gemini 路径无 `owned_by`，统一为
///   `None`。
///
/// 调用方把元组列表直接交给
/// `provider_models::upsert_models_from_list` 落库。
#[allow(dead_code)]
pub fn extract_model_ids(payload: &serde_json::Value) -> Vec<(String, Option<String>)> {
    if let Some(arr) = payload.get("data").and_then(|v| v.as_array()) {
        return arr
            .iter()
            .filter_map(|m| {
                let id = m.get("id").and_then(|v| v.as_str()).map(String::from)?;
                let owned_by = m
                    .get("owned_by")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                Some((id, owned_by))
            })
            .collect();
    }
    if let Some(arr) = payload.get("models").and_then(|v| v.as_array()) {
        return arr
            .iter()
            .filter_map(|m| {
                let id = m
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(String::from)
                    .or_else(|| m.get("id").and_then(|v| v.as_str()).map(String::from))?;
                Some((id, None))
            })
            .collect();
    }
    Vec::new()
}

// Wired in Task 11: HTTP API layer + Provider 配置页。
#[allow(dead_code)]
pub async fn run_test(
    transport: &dyn Transport,
    base_url: &str,
    api_key: &str,
    protocol: &Protocol,
    model_id: &str,
) -> TestReport {
    let started = Instant::now();
    let bearer = format!("Bearer {api_key}");
    let auth = vec![("Authorization", bearer.as_str())];

    let list_url = list_models_url(base_url, protocol);
    let list_ok = match transport.get_json(&list_url, auth.clone()).await {
        Ok(_) => true,
        Err(_) => false,
    };

    let (chat_url, chat_body) = chat_request(base_url, protocol, model_id);
    let chat_ok = match transport.post_json(&chat_url, auth, chat_body).await {
        Ok(_) => true,
        Err(_) => false,
    };

    let latency_ms = started.elapsed().as_millis() as u64;
    let error = if !list_ok && !chat_ok {
        Some("list_models 与 chat 端点均不可达".to_string())
    } else if !list_ok {
        Some("list_models 不可达".to_string())
    } else if !chat_ok {
        Some("chat 端点不可达".to_string())
    } else {
        None
    };

    TestReport {
        list_ok,
        chat_ok,
        latency_ms,
        error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_model_ids_openai_shape() {
        let v = serde_json::json!({"data": [{"id": "a"}, {"id": "b"}]});
        assert_eq!(
            extract_model_ids(&v),
            vec![("a".to_string(), None), ("b".to_string(), None)]
        );
    }

    #[test]
    fn extract_model_ids_openai_owned_by() {
        let v = serde_json::json!({
            "data": [
                {"id": "gpt-4o", "owned_by": "openai"},
                {"id": "deepseek-v3"},
            ]
        });
        assert_eq!(
            extract_model_ids(&v),
            vec![
                ("gpt-4o".to_string(), Some("openai".to_string())),
                ("deepseek-v3".to_string(), None),
            ]
        );
    }

    #[test]
    fn extract_model_ids_gemini_shape() {
        let v = serde_json::json!({"models": [{"name": "gemini-1.5-pro"}]});
        assert_eq!(
            extract_model_ids(&v),
            vec![("gemini-1.5-pro".to_string(), None)]
        );
    }

}
