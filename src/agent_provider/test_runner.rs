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
        let status = resp.status();
        if !status.is_success() {
            // 带上响应体前 200 字节, 让上游 401/400/HTML 错误页能透传到 UI,
            // 而不是被吞成泛化的 "xxx 端点不可达".
            let preview = resp.text().await.unwrap_or_default();
            let preview = preview.trim();
            let head: String = preview.chars().take(200).collect();
            anyhow::bail!("GET {url} → HTTP {status}: {head}");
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
        let status = resp.status();
        if !status.is_success() {
            let preview = resp.text().await.unwrap_or_default();
            let preview = preview.trim();
            let head: String = preview.chars().take(200).collect();
            anyhow::bail!("POST {url} → HTTP {status}: {head}");
        }
        Ok(resp.json().await?)
    }
}

// Wired in Task 11: HTTP API layer + Provider 配置页。

/// 在 anthropic 协议下统一补 `/v1` 前缀。`base` 已是 trim 过末尾 `/` 的版本：
/// - 末尾不含 `/v1` → 追加 `/v1`
/// - 末尾已是 `/v1` → 原样返回
/// - 末尾含 `/v1/`（调用方未 trim 干净的情况，防御性兜底）→ 也视为已含
///
/// 抽成独立 fn 是为了让 `list_models_url` 与 `chat_request` 共用同一份
/// 防重逻辑，避免单边补 `/v1` 另一边漏补造成 endpoint 风格不一致。
fn anthropic_v1_prefix(base: &str) -> String {
    if base.ends_with("/v1") {
        base.to_string()
    } else if base.ends_with("/v1/") {
        // 末尾多一个 `/`，去掉它与"已含 /v1"等价
        base.trim_end_matches('/').to_string()
    } else {
        format!("{base}/v1")
    }
}


// `/v1/messages`），但用户在 UI 配置 base_url 时通常只填 host（不带
// `/v1`），与 OpenAI / Gemini 直接挂 host 根下的风格不同 —— 这里在
// anthropic 分支统一补 `/v1`，并在 base_url 末尾已经含 `/v1` 或 `/v1/`
// 时跳过，避免出现 `/v1/v1/models`。OpenAI / Gemini / Custom 行为不变。
#[allow(dead_code)]
pub fn list_models_url(base_url: &str, protocol: &Protocol) -> String {
    let trimmed = base_url.trim_end_matches('/');
    match protocol {
        Protocol::Anthropic => {
            let prefix = anthropic_v1_prefix(trimmed);
            format!("{prefix}/models")
        }
        Protocol::Openai | Protocol::Gemini | Protocol::Custom => {
            format!("{trimmed}/models")
        }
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
            // 与 list_models_url 对齐：anthropic 协议下补 `/v1`，避免
            // 用户填的 base_url 没带 `/v1` 时连不上 `/v1/messages`。
            {
                let prefix = anthropic_v1_prefix(trimmed);
                format!("{prefix}/messages")
            },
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

/// chat 端点鉴权头。Anthropic Messages API 要求 `x-api-key` +
/// `anthropic-version`, 而不是 `Authorization: Bearer`; 其它协议
/// (OpenAI / Gemini / Custom) 沿用 Bearer, 保持行为不变.
///
/// 值用 `String` 而非 `&str`, 是因为 `format!` 出来的 owned 内容需要
/// 在外层 `Vec` 里生命周期独立, 不必让 caller 再 `String::from` 一遍。
#[allow(dead_code)]
pub fn chat_headers(api_key: &str, protocol: &Protocol) -> Vec<(&'static str, String)> {
    match protocol {
        Protocol::Anthropic => vec![
            ("x-api-key", api_key.to_string()),
            ("anthropic-version", "2023-06-01".to_string()),
        ],
        Protocol::Openai | Protocol::Gemini | Protocol::Custom => {
            vec![("Authorization", format!("Bearer {api_key}"))]
        }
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
    // list_models 端点各家代理 (含直接连 Anthropic 的 /v1/models) 都接受
    // Bearer, 不论协议; 这里固定走 Bearer 保持向后兼容. chat 端点才需要
    // 按协议挑头 (Anthropic → x-api-key + anthropic-version).
    let list_auth: Vec<(&str, String)> = vec![(
        "Authorization",
        format!("Bearer {api_key}"),
    )];

    let list_url = list_models_url(base_url, protocol);
    let list_err = match transport
        .get_json(
            &list_url,
            list_auth.iter().map(|(k, v)| (*k, v.as_str())).collect(),
        )
        .await
    {
        Ok(_) => None,
        Err(e) => Some(format!("list_models: {e}")),
    };

    let (chat_url, chat_body) = chat_request(base_url, protocol, model_id);
    let chat_auth = chat_headers(api_key, protocol);
    let chat_auth_ref: Vec<(&str, &str)> = chat_auth
        .iter()
        .map(|(k, v)| (*k, v.as_str()))
        .collect();
    let chat_err = match transport
        .post_json(&chat_url, chat_auth_ref, chat_body)
        .await
    {
        Ok(_) => None,
        Err(e) => Some(format!("chat: {e}")),
    };

    let latency_ms = started.elapsed().as_millis() as u64;
    // 优先展示更具体的那条错误, 方便前端排查 (例如 "chat: POST .../messages
    // → HTTP 401: ..."). list 与 chat 都失败时拼起来.
    let error = match (&list_err, &chat_err) {
        (None, None) => None,
        (Some(le), None) => Some(le.clone()),
        (None, Some(ce)) => Some(ce.clone()),
        (Some(le), Some(ce)) => Some(format!("{le}; {ce}")),
    };

    TestReport {
        list_ok: list_err.is_none(),
        chat_ok: chat_err.is_none(),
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

    #[test]
    fn chat_headers_anthropic_uses_x_api_key_and_version() {
        let h = chat_headers("sk-test", &Protocol::Anthropic);
        assert_eq!(h.len(), 2, "Anthropic 必须带两个头");
        let map: std::collections::HashMap<&str, &str> = h.iter().map(|(k, v)| (*k, v.as_str())).collect();
        assert_eq!(map.get("x-api-key"), Some(&"sk-test"));
        assert_eq!(map.get("anthropic-version"), Some(&"2023-06-01"));
        assert!(
            !map.contains_key("Authorization"),
            "Anthropic 不应再带 Authorization Bearer"
        );
    }

    #[test]
    fn chat_headers_openai_uses_bearer() {
        let h = chat_headers("k", &Protocol::Openai);
        assert_eq!(h, vec![("Authorization", "Bearer k".to_string())]);
    }

    #[test]
    fn chat_headers_gemini_and_custom_use_bearer() {
        let g = chat_headers("k", &Protocol::Gemini);
        assert_eq!(g, vec![("Authorization", "Bearer k".to_string())]);
        let c = chat_headers("k", &Protocol::Custom);
        assert_eq!(c, vec![("Authorization", "Bearer k".to_string())]);
    }

    // ---------------- list_models_url / chat_request 的 anthropic /v1 前缀 ----------------

    /// 用户填的 base_url 不含 /v1 → anthropic 协议下应自动补 `/v1`，最终请求
    /// `/v1/models`（anthropic 协议下 `/v1/models` 才是真正的模型列表端点）。
    #[test]
    fn list_models_url_anthropic_appends_v1() {
        assert_eq!(
            list_models_url("https://api.example.com", &Protocol::Anthropic),
            "https://api.example.com/v1/models"
        );
        // 末尾带 `/` 也应被 trim 掉再补 `/v1`，避免出现 `/v1//models`。
        assert_eq!(
            list_models_url("https://api.example.com/", &Protocol::Anthropic),
            "https://api.example.com/v1/models"
        );
    }

    /// 用户已经在 base_url 末尾写了 /v1 → 不应再补一次，避免变成 `/v1/v1/models`。
    #[test]
    fn list_models_url_anthropic_skips_when_v1_already_present() {
        assert_eq!(
            list_models_url("https://api.example.com/v1", &Protocol::Anthropic),
            "https://api.example.com/v1/models"
        );
        // 末尾写成 `/v1/`（多一个 /）—— 防御性兜底, 也不应重复补。
        assert_eq!(
            list_models_url("https://api.example.com/v1/", &Protocol::Anthropic),
            "https://api.example.com/v1/models"
        );
    }

    /// OpenAI / Gemini / Custom 协议不受 /v1 前缀逻辑影响，URL 不变。
    #[test]
    fn list_models_url_other_protocols_unchanged() {
        assert_eq!(
            list_models_url("https://api.example.com", &Protocol::Openai),
            "https://api.example.com/models"
        );
        assert_eq!(
            list_models_url("https://api.example.com", &Protocol::Gemini),
            "https://api.example.com/models"
        );
        assert_eq!(
            list_models_url("https://api.example.com", &Protocol::Custom),
            "https://api.example.com/models"
        );
        // 用户在 base_url 末尾显式带 /v1, 这些协议也不该被自动拆掉 —— 透传。
        assert_eq!(
            list_models_url("https://api.example.com/v1", &Protocol::Openai),
            "https://api.example.com/v1/models"
        );
    }

    /// chat_request 与 list_models_url 在 anthropic 协议下应同步补 /v1，
    /// 即 `${base_url}/v1/messages`，避免"拉得到列表但 ping 不到 /messages"。
    #[test]
    fn chat_request_anthropic_appends_v1_to_messages() {
        let (url, _body) = chat_request("https://api.example.com", &Protocol::Anthropic, "claude-x");
        assert_eq!(url, "https://api.example.com/v1/messages");
        // 用户已带 /v1 → 不重复补。
        let (url2, _) = chat_request("https://api.example.com/v1", &Protocol::Anthropic, "claude-x");
        assert_eq!(url2, "https://api.example.com/v1/messages");
    }

    /// 非 anthropic 协议的 chat 端点路径不被 /v1 前缀逻辑影响。
    #[test]
    fn chat_request_other_protocols_unchanged() {
        let (url, _) = chat_request("https://api.example.com", &Protocol::Openai, "gpt-x");
        assert_eq!(url, "https://api.example.com/chat/completions");
        let (url, _) = chat_request("https://api.example.com", &Protocol::Gemini, "gemini-x");
        assert_eq!(url, "https://api.example.com/models/gemini-x:generateContent");
        let (url, _) = chat_request("https://api.example.com", &Protocol::Custom, "any");
        assert_eq!(url, "https://api.example.com/chat/completions");
    }
}
