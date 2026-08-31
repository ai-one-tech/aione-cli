//! 用 rig-core 调用 LLM provider 的全部代码都集中在这里。
//!
//! 替代早期 `test_runner.rs` 里手写的 `Transport` / `HttpTransport` /
//! `list_models_url` / `chat_request` / `chat_headers` / `extract_model_ids`
//! / `run_test`：每个 provider 的鉴权头、URL 拼接、响应解析都由 rig 处理。
//!
//! 公开面只有两个 async fn：
//! - [`fetch_models`]：列模型，返回 `(model_id, owned_by)` 元组列表，
//!   与 `provider_models::upsert_models_from_list` 兼容。
//! - [`run_check`]：list + chat 双检，返回与现状 `TestReport`
//!   字段完全一致的结构。
//!
//! 错误信封保留现状风格："list_models: GET {url}{path} → {err}" /
//! "chat: POST {url}{path} → {err}"，让前端 i18n `checkFail` 文案保持原状。
//!
//! 超时：rig 内部 `ReqwestClient` 用 reqwest 0.13，我们本仓用的是 reqwest 0.12，
//! 类型不互通，所以本模块不传 `http_client(...)`（让 rig 用默认 backend），
//! 而是用 `tokio::time::timeout` 在外层做 10s 兜底，保持与老 `HttpTransport`
//! 一致的超时预算。

use crate::agent_provider::providers::{Protocol, Provider};
use crate::agent_provider::test_runner::TestReport;
use anyhow::{anyhow, Result};
use rig_core::client::{CompletionClient, ModelLister};
use rig_core::completion::message::{Text, UserContent};
use rig_core::completion::{CompletionModel, CompletionRequest, Message};
use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

/// list / chat 整体超时预算（与老 `HttpTransport` 一致）。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// `fetch_via_*` 三个分支返回的不同 `impl Future` 的统一类型别名，
/// 避免在调用点出现 `Pin<Box<dyn Future<Output = ...> + Send>>` 这种
/// 嵌套泛型噪音。
type FetchFut<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<(String, Option<String>)>>> + Send + 'a>>;

/// 把 anthropic base_url 末尾的 `/v1` 或 `/v1/` 去掉。
/// rig 自己的 `normalize_anthropic_base_url` 也会做类似事，但版本差异下
/// 显式去重更稳：避免某些 rig 版本同时由我们和 rig 各自补一次。
fn strip_trailing_v1(b: &str) -> &str {
    if let Some(stripped) = b.strip_suffix("/v1") {
        stripped
    } else if let Some(stripped) = b.strip_suffix("/v1/") {
        stripped
    } else {
        b
    }
}

/// 错误信封：`{phase}: {method} {url_hint} → {err}`。
/// 保留与老 `run_test` 一致的文案形态，i18n `checkFail` 直接显示。
fn err_envelope(phase: &str, method: &str, url_hint: &str, err: &impl std::fmt::Display) -> String {
    format!("{phase}: {method} {url_hint} → {err}")
}

/// 各协议下的"列表"路径 hint，用于错误信封展示。
/// 实际请求 URL 由 rig 内部拼接；这里只为了在错误信息里显示。
fn list_path_hint(protocol: &Protocol) -> &'static str {
    match protocol {
        Protocol::Anthropic => "/v1/models",
        Protocol::Openai | Protocol::Gemini | Protocol::Custom => "/models",
    }
}

/// 各协议下的"聊天"路径 hint，用于错误信封展示。
fn chat_path_hint(protocol: &Protocol, model_id: &str) -> String {
    match protocol {
        Protocol::Anthropic => "/v1/messages".to_string(),
        Protocol::Openai | Protocol::Custom => "/chat/completions".to_string(),
        Protocol::Gemini => format!("/models/{model_id}:generateContent"),
    }
}

/// 把上游错误包成 `list_models: GET {url}{path} → {err}` 信封。
fn list_err(list_url_hint: &str, e: &impl std::fmt::Display) -> String {
    err_envelope("list_models", "GET", list_url_hint, e)
}

/// 列模型：返回 `(model_id, owned_by)` 元组列表。
/// `owned_by` 来自上游 `data[].owned_by` 字段；anthropic / gemini 上游未
/// 返回时为 `None`（与现状 `extract_model_ids` 对 Gemini 的处理一致）。
pub async fn fetch_models(p: &Provider) -> Result<Vec<(String, Option<String>)>> {
    let protocol = p
        .supported_protocols
        .first()
        .copied()
        .ok_or_else(|| anyhow!("provider has no supported_protocols"))?;
    let list_url_hint = format!("{}{}", p.base_url.trim_end_matches('/'), list_path_hint(&protocol));

    // 三个分支各自返回不同的 `impl Future`，包成 boxed dyn Future
    // 让 match arm 类型一致，再交给 `tokio::time::timeout`。
    let fut: FetchFut<'_> = match protocol {
        Protocol::Openai | Protocol::Custom => Box::pin(fetch_via_openai(p)),
        Protocol::Anthropic => Box::pin(fetch_via_anthropic(p)),
        Protocol::Gemini => Box::pin(fetch_via_gemini(p)),
    };
    match tokio::time::timeout(REQUEST_TIMEOUT, fut).await {
        Ok(inner) => inner.map_err(|e| anyhow!("{}", list_err(&list_url_hint, &e))),
        Err(_) => Err(anyhow!(
            "{}",
            list_err(&list_url_hint, &format!("timeout after {REQUEST_TIMEOUT:?}"))
        )),
    }
}

/// list + chat 双检，返回现状 `TestReport` 字段完全一致的结果。
/// 两个 phase 都失败的错误信息用 `"; "` 串接，与老 `run_test` 一致。
/// list 和 chat 共享一份 10s 预算（先后串行）。
pub async fn run_check(p: &Provider, protocol: &Protocol, model_id: &str) -> TestReport {
    let started = Instant::now();
    let list_url = format!("{}{}", p.base_url.trim_end_matches('/'), list_path_hint(protocol));
    let chat_url = format!("{}{}", p.base_url.trim_end_matches('/'), chat_path_hint(protocol, model_id));

    let list_err_msg = match fetch_models(p).await {
        Ok(_) => None,
        Err(e) => Some(err_envelope("list_models", "GET", &list_url, &e)),
    };
    let chat_err_msg = match tokio::time::timeout(REQUEST_TIMEOUT, chat_ping(p, protocol, model_id)).await {
        Ok(Ok(())) => None,
        Ok(Err(e)) => Some(err_envelope("chat", "POST", &chat_url, &e)),
        Err(_) => Some(err_envelope(
            "chat",
            "POST",
            &chat_url,
            &format!("timeout after {REQUEST_TIMEOUT:?}"),
        )),
    };
    let latency_ms = started.elapsed().as_millis() as u64;
    let error = match (&list_err_msg, &chat_err_msg) {
        (None, None) => None,
        (Some(le), None) => Some(le.clone()),
        (None, Some(ce)) => Some(ce.clone()),
        (Some(le), Some(ce)) => Some(format!("{le}; {ce}")),
    };
    TestReport {
        list_ok: list_err_msg.is_none(),
        chat_ok: chat_err_msg.is_none(),
        latency_ms,
        error,
    }
}

// ---------------- per-provider dispatch ----------------
//
// 每个 builder 不用 `.http_client(...)`：rig 0.42 的 `ReqwestClient`
// 实现 `HttpClientExt`，但它包装的是 rig 内部的 reqwest 0.13 客户端，
// 与本仓 reqwest 0.12 类型不同。直接让 rig 走默认 backend 即可，超时
// 在外层 `tokio::time::timeout` 兜底。

async fn fetch_via_openai(p: &Provider) -> Result<Vec<(String, Option<String>)>> {
    let client = rig_core::providers::openai::Client::builder()
        .api_key(&p.api_key)
        .base_url(p.base_url.trim_end_matches('/'))
        .build()
        .map_err(|e| anyhow!("openai client build: {e}"))?;
    let lister = rig_core::providers::openai::OpenAIModelLister::new(client);
    let list = lister.list_all().await.map_err(|e| anyhow!("openai list: {e}"))?;
    // rig 的 `ModelList` 通过 `Serialize` 反射出原始 JSON 结构，
    // 这里序列化成 Value，按 OpenAI `{data:[{id, owned_by?}]}` 解析，
    // 不依赖具体 Rust 类型，避免跨 rig 小版本字段名漂移。
    let payload = serde_json::to_value(&list).map_err(|e| anyhow!("serialize model list: {e}"))?;
    Ok(extract_openai_shape(&payload))
}

async fn fetch_via_anthropic(p: &Provider) -> Result<Vec<(String, Option<String>)>> {
    // rig 的 `normalize_anthropic_base_url` 也会去掉末尾 `/v1`，
    // 我们这里先 trim 一次，避免在 builder 报错时把 `/v1/v1/...` 暴露给上层。
    let base = strip_trailing_v1(p.base_url.trim_end_matches('/'));
    let client = rig_core::providers::anthropic::Client::builder()
        .api_key(&p.api_key)
        .base_url(base)
        .build()
        .map_err(|e| anyhow!("anthropic client build: {e}"))?;
    let lister = rig_core::providers::anthropic::model_listing::AnthropicModelLister::new(client);
    let list = lister.list_all().await.map_err(|e| anyhow!("anthropic list: {e}"))?;
    // Anthropic `/v1/models` 返回 `{data:[{id, display_name?, type?, ...}]}`，
    // 没有 `owned_by`，统一置 None（与现状 `extract_model_ids` 对 Gemini 的处理对齐）。
    let payload = serde_json::to_value(&list).map_err(|e| anyhow!("serialize model list: {e}"))?;
    Ok(extract_anthropic_shape(&payload))
}

async fn fetch_via_gemini(p: &Provider) -> Result<Vec<(String, Option<String>)>> {
    let client = rig_core::providers::gemini::Client::builder()
        .api_key(&p.api_key)
        .base_url(p.base_url.trim_end_matches('/'))
        .build()
        .map_err(|e| anyhow!("gemini client build: {e}"))?;
    let lister = rig_core::providers::gemini::GeminiModelLister::new(client);
    let list = lister.list_all().await.map_err(|e| anyhow!("gemini list: {e}"))?;
    // Gemini `/v1beta/models` 返回 `{models:[{name, ...}]}`，name 里通常带
    // `models/` 前缀；这里保留 rig 给我们的全名（与现状一致：直接把
    // `name` 当 model_id 落库）。
    let payload = serde_json::to_value(&list).map_err(|e| anyhow!("serialize model list: {e}"))?;
    Ok(extract_gemini_shape(&payload))
}

async fn chat_ping(p: &Provider, protocol: &Protocol, model_id: &str) -> Result<()> {
    let req = CompletionRequest {
        preamble: None,
        chat_history: vec![Message::User {
            content: vec![UserContent::Text(Text::new("ping"))],
        }],
        documents: vec![],
        tools: vec![],
        temperature: None,
        max_tokens: Some(1),
        additional_params: None,
        tool_choice: None,
        model: Some(model_id.to_string()),
        output_schema: None,
        record_telemetry_content: false,
    };
    match protocol {
        Protocol::Openai | Protocol::Custom => {
            let client = rig_core::providers::openai::Client::builder()
                .api_key(&p.api_key)
                .base_url(p.base_url.trim_end_matches('/'))
                .build()
                .map_err(|e| anyhow!("openai client build: {e}"))?;
            let model = client.completion_model(model_id);
            let _ = model.completion(req).await.map_err(|e| anyhow!("{e}"))?;
        }
        Protocol::Anthropic => {
            let base = strip_trailing_v1(p.base_url.trim_end_matches('/'));
            let client = rig_core::providers::anthropic::Client::builder()
                .api_key(&p.api_key)
                .base_url(base)
                .build()
                .map_err(|e| anyhow!("anthropic client build: {e}"))?;
            let model = client.completion_model(model_id);
            let _ = model.completion(req).await.map_err(|e| anyhow!("{e}"))?;
        }
        Protocol::Gemini => {
            let client = rig_core::providers::gemini::Client::builder()
                .api_key(&p.api_key)
                .base_url(p.base_url.trim_end_matches('/'))
                .build()
                .map_err(|e| anyhow!("gemini client build: {e}"))?;
            let model = client.completion_model(model_id);
            let _ = model.completion(req).await.map_err(|e| anyhow!("{e}"))?;
        }
    }
    Ok(())
}

// ---------------- response shape extractors ----------------
//
// 三个 extractor 都把 rig 序列化后的 `ModelList` Value 转成本仓
// `(model_id, owned_by)` 元组。设计取舍：不去假设 rig 内部具体 Rust
// 类型字段名，而是依赖其 `Serialize` 实现反射出 wire JSON。
// 这避免跨 rig 小版本时 `OpenAIModel` / `AnthropicModel` 等字段名
// 微调带来的编译错误。

/// OpenAI 形状：`{data:[{id, owned_by?}]}` → `[(id, owned_by)]`。
fn extract_openai_shape(payload: &serde_json::Value) -> Vec<(String, Option<String>)> {
    payload
        .get("data")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    let id = m.get("id").and_then(|v| v.as_str()).map(String::from)?;
                    let owned_by = m.get("owned_by").and_then(|v| v.as_str()).map(String::from);
                    Some((id, owned_by))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Anthropic 形状：`{data:[{id, ...}]}`（无 `owned_by`）→ `[(id, None)]`。
fn extract_anthropic_shape(payload: &serde_json::Value) -> Vec<(String, Option<String>)> {
    payload
        .get("data")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    let id = m.get("id").and_then(|v| v.as_str()).map(String::from)?;
                    Some((id, None))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Gemini 形状：`{models:[{name, ...}]}` → `[(name, None)]`。
fn extract_gemini_shape(payload: &serde_json::Value) -> Vec<(String, Option<String>)> {
    payload
        .get("models")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    let id = m.get("name").and_then(|v| v.as_str()).map(String::from)?;
                    Some((id, None))
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_trailing_v1_removes_suffix() {
        assert_eq!(strip_trailing_v1("https://host/v1"), "https://host");
        assert_eq!(strip_trailing_v1("https://host/v1/"), "https://host");
        assert_eq!(strip_trailing_v1("https://host"), "https://host");
        // 末段不是 /v1 就不动 —— 例如 "/v1beta"。
        assert_eq!(strip_trailing_v1("https://host/v1beta"), "https://host/v1beta");
        assert_eq!(strip_trailing_v1(""), "");
    }

    #[test]
    fn err_envelope_includes_phase_method_url() {
        let s = err_envelope("list_models", "GET", "https://api.example.com/v1/models", &"401 bad key");
        assert_eq!(
            s,
            "list_models: GET https://api.example.com/v1/models → 401 bad key"
        );
    }

    #[test]
    fn list_path_hint_per_protocol() {
        assert_eq!(list_path_hint(&Protocol::Anthropic), "/v1/models");
        assert_eq!(list_path_hint(&Protocol::Openai), "/models");
        assert_eq!(list_path_hint(&Protocol::Gemini), "/models");
        assert_eq!(list_path_hint(&Protocol::Custom), "/models");
    }

    #[test]
    fn chat_path_hint_per_protocol() {
        assert_eq!(chat_path_hint(&Protocol::Anthropic, "claude-x"), "/v1/messages");
        assert_eq!(chat_path_hint(&Protocol::Openai, "gpt-x"), "/chat/completions");
        assert_eq!(chat_path_hint(&Protocol::Custom, "any"), "/chat/completions");
        assert_eq!(
            chat_path_hint(&Protocol::Gemini, "gemini-1.5-pro"),
            "/models/gemini-1.5-pro:generateContent"
        );
    }

    #[test]
    fn extract_openai_shape_reads_id_and_owned_by() {
        let v = serde_json::json!({
            "data": [
                {"id": "gpt-4o", "owned_by": "openai"},
                {"id": "deepseek-v3", "owned_by": "deepseek"},
                {"id": "no-owner"}
            ]
        });
        assert_eq!(
            extract_openai_shape(&v),
            vec![
                ("gpt-4o".to_string(), Some("openai".to_string())),
                ("deepseek-v3".to_string(), Some("deepseek".to_string())),
                ("no-owner".to_string(), None),
            ]
        );
    }

    #[test]
    fn extract_anthropic_shape_reads_id_only() {
        let v = serde_json::json!({
            "data": [
                {"id": "claude-3-5-sonnet"},
                {"id": "claude-3-haiku"}
            ]
        });
        assert_eq!(
            extract_anthropic_shape(&v),
            vec![
                ("claude-3-5-sonnet".to_string(), None),
                ("claude-3-haiku".to_string(), None),
            ]
        );
    }

    #[test]
    fn extract_gemini_shape_reads_name_only() {
        let v = serde_json::json!({
            "models": [
                {"name": "models/gemini-1.5-pro"},
                {"name": "models/gemini-1.5-flash"}
            ]
        });
        assert_eq!(
            extract_gemini_shape(&v),
            vec![
                ("models/gemini-1.5-pro".to_string(), None),
                ("models/gemini-1.5-flash".to_string(), None),
            ]
        );
    }
}
