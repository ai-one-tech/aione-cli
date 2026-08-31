//! 远端"最新版本号"的 HTTP 拉取实现。
//!
//! - [`fetch_npm_latest`]：从 npm registry 取某个包的 `dist-tags.latest`
//!   版本号字符串。
//! - [`fetch_github_latest`]：从 GitHub releases 取某个 repo 的最新 release
//!   tag（去掉前缀 `v`）。
//!
//! 两个 fetcher 都接受调用方传入的 reqwest::Client（复用同一连接池）+ 单次
//! timeout，不在内部新建 Client。

use anyhow::Context;
use serde::Deserialize;
use std::time::Duration;

/// 从 `<registry>/<pkg>` 的 JSON 响应里读 `dist-tags.latest`。
#[derive(Debug, Deserialize)]
struct NpmPackageResponse {
    #[serde(rename = "dist-tags")]
    dist_tags: NpmDistTags,
}

#[derive(Debug, Deserialize)]
struct NpmDistTags {
    latest: String,
}

/// 从 GitHub `/repos/{owner}/{repo}/releases/latest` 响应里读 `tag_name`。
#[derive(Debug, Deserialize)]
struct GithubReleaseResponse {
    tag_name: String,
}

/// 拉取 npm 包当前 latest 版本号。
///
/// `registry_url` 通常是 `https://registry.npmjs.org`；也支持企业内网私有
/// registry（不带尾斜杠）。`client` 调用方传入复用连接池。`timeout` 单次
/// HTTP 超时（推荐 5 秒）。
pub async fn fetch_npm_latest(
    client: &reqwest::Client,
    registry_url: &str,
    pkg: &str,
    timeout: Duration,
) -> anyhow::Result<Option<String>> {
    // npm 包名合法字符是 `[a-z0-9@/_-]`，但走 urlencoding 比手写安全。
    // `reqwest::Url::parse` + `path_segments` 的方式无法优雅处理 `@scope/`
    // 前缀的 `/`，所以直接 percent-encode 整个包名。
    let encoded = percent_encode_pkg(pkg);
    let url = format!(
        "{}/{}",
        registry_url.trim_end_matches('/'),
        encoded
    );
    let resp = client
        .get(&url)
        .timeout(timeout)
        .header("Accept", "application/json")
        .send()
        .await
        .with_context(|| format!("GET {url} failed"))?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !resp.status().is_success() {
        anyhow::bail!(
            "npm registry returned {} for {pkg}",
            resp.status()
        );
    }

    let body: NpmPackageResponse = resp
        .json()
        .await
        .with_context(|| format!("parse npm registry response for {pkg}"))?;
    Ok(Some(body.dist_tags.latest))
}

/// 拉取 GitHub repo 最新 release tag（去掉前缀 `v`）。
///
/// `token` 是可选的 OAuth token；不为 None 时加上 `Authorization: Bearer ...`
/// 头以提高匿名速率限制（60 req/h → 5000 req/h）。GitHub API 要求所有请求
/// 带 User-Agent 头（这里固定写 "aione-cli"）。
pub async fn fetch_github_latest(
    client: &reqwest::Client,
    owner: &str,
    repo: &str,
    token: Option<&str>,
    timeout: Duration,
) -> anyhow::Result<Option<String>> {
    let url = format!(
        "https://api.github.com/repos/{owner}/{repo}/releases/latest"
    );
    let mut req = client
        .get(&url)
        .timeout(timeout)
        .header("User-Agent", "aione-cli")
        .header("Accept", "application/vnd.github+json");
    if let Some(tok) = token {
        req = req.header("Authorization", format!("Bearer {tok}"));
    }
    let resp = req
        .send()
        .await
        .with_context(|| format!("GET {url} failed"))?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        // 没有 release（只有 tag / draft），按"暂无版本"返回 None。
        return Ok(None);
    }
    if !resp.status().is_success() {
        anyhow::bail!(
            "GitHub API returned {} for {owner}/{repo}",
            resp.status()
        );
    }

    let body: GithubReleaseResponse = resp
        .json()
        .await
        .with_context(|| format!("parse github release response for {owner}/{repo}"))?;
    Ok(Some(strip_leading_v(&body.tag_name)))
}

/// 把 tag 字符串前的单个 `v` 或 `V` 前缀去掉。GitHub 的 tag_name 经常是
/// `v1.2.3` 或 `1.2.3`；npm latest 通常不带 `v`。统一去掉让两边后续
/// 都能进 `semver::Version::parse`。
fn strip_leading_v(tag: &str) -> String {
    let trimmed = tag.trim();
    if let Some(rest) = trimmed.strip_prefix('v').or_else(|| trimmed.strip_prefix('V')) {
        rest.to_string()
    } else {
        trimmed.to_string()
    }
}

/// 把 npm 包名按 path segment 规则 percent-encode。
/// `@scope/pkg` 中的 `@` 不应该被编码（在 npm URL 里 `@` 是合法字符）；
/// 真正的"路径分隔符"由调用方用 `/` 已经处理好。这里只对空格等少数字符做
/// 防御性编码（理论上 npm 包名不会有这些字符，但有人拼装错误包名时容易炸）。
fn percent_encode_pkg(pkg: &str) -> String {
    // npm 包名允许：a-z 0-9 - _ . @ /  以及 scope 里的 @ 后跟小写字母数字。
    // 任何不在该白名单的字符都走 percent-encoding。
    let mut out = String::with_capacity(pkg.len());
    for ch in pkg.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '@' | '/') {
            out.push(ch);
        } else {
            // 单字节 UTF-8 字符走 %XX 编码；多字节字符走 %XX 多次。
            let mut buf = [0u8; 4];
            for byte in ch.encode_utf8(&mut buf).as_bytes() {
                out.push_str(&format!("%{:02X}", byte));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_leading_v_handles_lowercase() {
        assert_eq!(strip_leading_v("v1.2.3"), "1.2.3");
    }

    #[test]
    fn strip_leading_v_handles_uppercase() {
        assert_eq!(strip_leading_v("V1.2.3"), "1.2.3");
    }

    #[test]
    fn strip_leading_v_handles_no_prefix() {
        assert_eq!(strip_leading_v("1.2.3"), "1.2.3");
    }

    #[test]
    fn strip_leading_v_handles_whitespace() {
        assert_eq!(strip_leading_v("  v1.2.3\n"), "1.2.3");
    }

    #[test]
    fn strip_leading_v_keeps_v_after_first_char() {
        // 防止误吞中间字符：va1.2.3 应该整串保留（虽然语义上不是合法 version）
        assert_eq!(strip_leading_v("va1.2.3"), "va1.2.3");
    }

    #[test]
    fn percent_encode_pkg_passes_normal_through() {
        assert_eq!(percent_encode_pkg("@anthropic-ai/claude-code"), "@anthropic-ai/claude-code");
        assert_eq!(percent_encode_pkg("@google/gemini-cli"), "@google/gemini-cli");
    }

    #[test]
    fn percent_encode_pkg_encodes_unsafe_chars() {
        assert_eq!(percent_encode_pkg("foo bar"), "foo%20bar");
    }
}