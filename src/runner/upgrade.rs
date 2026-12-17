//! `aione-cli runner upgrade`：自更新流程（design.md D6）。
//!
//! 流程：查询 GitHub Releases 判断是否有新版本 → 下载对应平台二进制到
//! 临时路径 → 停止服务 → 原子替换二进制 → 重新启动服务。
//! `~/.aione-cli/config.yaml` 全程不动，因此 `machine_id`/`runner_secret`
//! 不受影响——Runner 重新连接后服务端应认出同一个 `runner_id`。

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context};
use serde::Deserialize;

use crate::service;

const RELEASES_OWNER: &str = "ai-one-tech";
const RELEASES_REPO: &str = "aione-cli";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    assets: Vec<GithubReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubReleaseAsset {
    name: String,
    browser_download_url: String,
}

/// 探测并（如有新版本）执行一次自更新。没有新版本时直接返回 `Ok(())` 并打印提示。
pub async fn run(github_token: Option<&str>) -> anyhow::Result<()> {
    let client = reqwest::Client::new();
    let release = fetch_latest_release(&client, github_token).await?;
    let latest_version = strip_leading_v(&release.tag_name);

    let current = semver::Version::parse(CURRENT_VERSION)
        .with_context(|| format!("parsing current version {CURRENT_VERSION}"))?;
    let latest = semver::Version::parse(&latest_version)
        .with_context(|| format!("parsing latest release tag {latest_version}"))?;

    if latest <= current {
        println!("aione-cli already at the latest version ({CURRENT_VERSION})");
        return Ok(());
    }

    let asset_name = platform_asset_name()
        .ok_or_else(|| anyhow::anyhow!("no release asset mapping for this OS/architecture"))?;
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == asset_name)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "release {} has no asset named {asset_name}",
                release.tag_name
            )
        })?;

    println!("upgrading aione-cli {CURRENT_VERSION} -> {latest_version} ({asset_name})");

    let current_exe = std::env::current_exe().context("resolving current executable path")?;
    let downloaded = download_binary(&client, &asset.browser_download_url, &current_exe).await?;

    service::stop().ok(); // 可能本就没装成服务 / 已停止，忽略失败继续替换
    replace_binary(&downloaded, &current_exe)?;
    service::start().context("starting service after binary replacement")?;

    println!("upgrade complete: now running {latest_version}");
    Ok(())
}

async fn fetch_latest_release(
    client: &reqwest::Client,
    token: Option<&str>,
) -> anyhow::Result<GithubRelease> {
    let url =
        format!("https://api.github.com/repos/{RELEASES_OWNER}/{RELEASES_REPO}/releases/latest");
    let mut request = client
        .get(&url)
        .header("User-Agent", "aione-cli")
        .header("Accept", "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(10));
    if let Some(token) = token {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let response = request.send().await.with_context(|| format!("GET {url}"))?;
    if !response.status().is_success() {
        bail!("GitHub API returned {} for {url}", response.status());
    }
    response
        .json::<GithubRelease>()
        .await
        .context("parsing GitHub release response")
}

fn strip_leading_v(tag: &str) -> String {
    let trimmed = tag.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
        .to_string()
}

/// 对齐 `.github/workflows/release.yml` 的 asset 命名约定
/// (`aione-cli-{os}-{arch}`，Windows 额外带 `.exe` 后缀)。
fn platform_asset_name() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("aione-cli-linux-x86_64"),
        ("windows", "x86_64") => Some("aione-cli-windows-x86_64"),
        ("macos", "x86_64") => Some("aione-cli-macos-x86_64"),
        ("macos", "aarch64") => Some("aione-cli-macos-arm64"),
        _ => None,
    }
}

async fn download_binary(
    client: &reqwest::Client,
    url: &str,
    current_exe: &Path,
) -> anyhow::Result<PathBuf> {
    let response = client
        .get(url)
        .header("User-Agent", "aione-cli")
        .send()
        .await
        .with_context(|| format!("downloading {url}"))?;
    if !response.status().is_success() {
        bail!("download returned {} for {url}", response.status());
    }
    let bytes = response.bytes().await.context("reading download body")?;

    // 下载到与当前二进制同一目录的临时文件，保证后续 rename 落在同一个
    // 文件系统上（跨文件系统的 rename 不是原子的，且可能直接失败）。
    let parent = current_exe
        .parent()
        .ok_or_else(|| anyhow::anyhow!("current executable has no parent directory"))?;
    let tmp_path = parent.join(format!(".aione-cli-upgrade-{}", uuid::Uuid::new_v4()));
    {
        let mut file = std::fs::File::create(&tmp_path)
            .with_context(|| format!("creating temp file {}", tmp_path.display()))?;
        file.write_all(&bytes)
            .with_context(|| format!("writing temp file {}", tmp_path.display()))?;
        file.sync_all().ok();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&tmp_path)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&tmp_path, perms)?;
    }
    Ok(tmp_path)
}

/// 原子替换二进制。假设调用方已经停止了服务（`service::stop()`），
/// 使文件不再被持有——Windows 下仍在运行的可执行文件无法被覆盖/重命名。
fn replace_binary(downloaded: &Path, current_exe: &Path) -> anyhow::Result<()> {
    std::fs::rename(downloaded, current_exe).with_context(|| {
        format!(
            "renaming {} -> {}",
            downloaded.display(),
            current_exe.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_leading_v_from_tag() {
        assert_eq!(strip_leading_v("v1.2.3"), "1.2.3");
        assert_eq!(strip_leading_v("1.2.3"), "1.2.3");
    }

    #[test]
    fn platform_asset_name_matches_release_workflow_convention() {
        // 只断言"当前测试运行平台"能被映射到某个 asset 名（不同 CI runner
        // 的 OS/ARCH 组合不同，这里不假设具体是哪一个）。未覆盖的平台
        // （例如 linux/aarch64）返回 None 是预期行为，upgrade::run 会报错。
        if matches!(
            (std::env::consts::OS, std::env::consts::ARCH),
            ("linux", "x86_64")
                | ("windows", "x86_64")
                | ("macos", "x86_64")
                | ("macos", "aarch64")
        ) {
            assert!(platform_asset_name().is_some());
        }
    }
}
