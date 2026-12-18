//! Runner 客户端的持久身份管理（design.md D1 + D2）。
//!
//! - `machine_id` 只在从未安装过 Runner 的机器上生成一次，此后永不重新生成；
//!   升级只替换二进制，不触碰 `~/.aione-cli/config.yaml`，因此身份天然保持
//!   不变。
//! - 一机一 workspace：本地已持久化的 `workspace_id` 与本次操作传入的
//!   `workspace_id` 不一致时，在发起任何网络请求之前直接报错退出——这是
//!   客户端侧的快速失败层，服务端 `register_or_update_runner` 的跨
//!   workspace 校验才是最终防线。

use anyhow::{anyhow, Context};

use crate::config::{self, AppConfig, Paths, RunnerIdentity};

/// 本地已持久化的 `workspace_id` 与请求的不一致时返回的错误。
#[derive(Debug)]
pub struct WorkspaceMismatch {
    pub existing_workspace_id: String,
    pub requested_workspace_id: String,
}

impl std::fmt::Display for WorkspaceMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "本机已绑定到工作空间 \"{}\"，与本次操作传入的 \"{}\" 不一致；请先卸载后再安装",
            self.existing_workspace_id, self.requested_workspace_id
        )
    }
}

impl std::error::Error for WorkspaceMismatch {}

/// 在发起任何网络请求之前执行的本地预检（design.md D2）。
///
/// - 本地没有 `runner` 身份记录 → 放行（首次安装）。
/// - 本地已有记录且 `workspace_id` 一致 → 放行（重复执行安装命令 / 正常重连）。
/// - 本地已有记录但 `workspace_id` 不一致 → 返回 [`WorkspaceMismatch`]，
///   调用方应直接报错退出，不下载二进制、不写配置、不发起注册。
pub fn precheck_workspace(paths: &Paths, requested_workspace_id: &str) -> anyhow::Result<()> {
    let config = read_config_if_exists(paths)?;
    let Some(config) = config else {
        return Ok(());
    };
    let Some(runner) = config.runner else {
        return Ok(());
    };
    if runner.workspace_id != requested_workspace_id {
        return Err(WorkspaceMismatch {
            existing_workspace_id: runner.workspace_id,
            requested_workspace_id: requested_workspace_id.to_string(),
        }
        .into());
    }
    Ok(())
}

/// 强制重绑：本地已有 `runner` 身份且 `workspace_id` 与请求的不一致时，
/// 清除该身份（下一步 [`load_or_init_identity`] 会生成新的 `machine_id`
/// 并重新注册），返回被清除的旧 `workspace_id`；其余情况（无记录 / 一致）
/// 不做任何修改并返回 `None`，因此该参数可以长期保留在启动命令里。
pub fn rebind_workspace_if_mismatch(
    paths: &Paths,
    requested_workspace_id: &str,
) -> anyhow::Result<Option<String>> {
    let Some(mut config) = read_config_if_exists(paths)? else {
        return Ok(None);
    };
    let Some(runner) = config.runner.as_ref() else {
        return Ok(None);
    };
    if runner.workspace_id == requested_workspace_id {
        return Ok(None);
    }
    let old_workspace_id = runner.workspace_id.clone();
    config.runner = None;
    write_config(paths, &config)?;
    Ok(Some(old_workspace_id))
}

/// 加载（或首次生成）本机的 Runner 身份。
///
/// 调用前应已经通过 [`precheck_workspace`]。不存在 `runner` 记录时生成新
/// `machine_id`（UUID v4）并落盘；已存在时直接复用（`server_url` 允许随本次
/// 调用更新，`machine_id`/`runner_id`/`runner_secret` 绝不在这里被覆盖）。
pub fn load_or_init_identity(
    paths: &Paths,
    workspace_id: &str,
    server_url: &str,
) -> anyhow::Result<RunnerIdentity> {
    let (_, mut config) = config::load_config(Some(paths.config.clone()))
        .context("loading aione-cli config for runner identity")?;

    if let Some(mut runner) = config.runner.clone() {
        if runner.workspace_id != workspace_id {
            return Err(WorkspaceMismatch {
                existing_workspace_id: runner.workspace_id,
                requested_workspace_id: workspace_id.to_string(),
            }
            .into());
        }
        if runner.server_url != server_url {
            runner.server_url = server_url.to_string();
            config.runner = Some(runner.clone());
            write_config(paths, &config)?;
        }
        return Ok(runner);
    }

    let identity = RunnerIdentity {
        machine_id: uuid::Uuid::new_v4().to_string(),
        runner_id: None,
        runner_secret: None,
        workspace_id: workspace_id.to_string(),
        server_url: server_url.to_string(),
    };
    config.runner = Some(identity.clone());
    write_config(paths, &config)?;
    Ok(identity)
}

/// Register 成功后调用：把服务端分配的 `runner_id` + 一次性下发的
/// `runner_secret`（明文）写回配置文件。要求 `runner` 字段此前已经通过
/// [`load_or_init_identity`] 初始化过；若该前提被破坏（例如配置文件在两次
/// 调用之间被删除）则返回错误而不是静默创建一个新身份——避免悄悄生成
/// 第二个 `machine_id` 导致服务端出现重复 Runner 记录。
pub fn persist_registration(
    paths: &Paths,
    runner_id: &str,
    runner_secret: &str,
) -> anyhow::Result<()> {
    let (_, mut config) = config::load_config(Some(paths.config.clone()))
        .context("loading aione-cli config to persist runner registration")?;
    let runner = config.runner.as_mut().ok_or_else(|| {
        anyhow!("runner identity missing from config; call load_or_init_identity first")
    })?;
    runner.runner_id = Some(runner_id.to_string());
    runner.runner_secret = Some(runner_secret.to_string());
    write_config(paths, &config)
}

fn read_config_if_exists(paths: &Paths) -> anyhow::Result<Option<AppConfig>> {
    if !paths.config.exists() {
        return Ok(None);
    }
    let (_, config) = config::load_config(Some(paths.config.clone()))
        .context("loading existing aione-cli config")?;
    Ok(Some(config))
}

fn write_config(paths: &Paths, config: &AppConfig) -> anyhow::Result<()> {
    config::save_config(&paths.config, config)?;
    config::secure_config_file_permissions(&paths.config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // `config::Paths::resolve` 解析 `dirs::home_dir()`，测试里改用临时目录
    // 直接构造 `Paths`，不触碰真实 `~/.aione-cli`。`HOME`/`icacls` 在 Windows
    // 测试环境下的 `secure_config_file_permissions` 分支不在本单测覆盖范围
    // （见 config.rs 的说明）。
    static TEST_GUARD: Mutex<()> = Mutex::new(());

    /// 测试专用临时目录：手动创建 + `Drop` 时递归删除，避免为单测引入新的
    /// `tempfile` crate 依赖（仓库里其他测试也没有先例）。
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("aione-cli-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_paths() -> (TempDir, Paths) {
        let dir = TempDir::new();
        let home = dir.0.clone();
        let paths = Paths {
            config: home.join("config.yaml"),
            database: home.join("aione.sqlite"),
            credentials: home.join("credentials.json"),
            home,
        };
        (dir, paths)
    }

    #[test]
    fn precheck_allows_first_install() {
        let _guard = TEST_GUARD.lock().unwrap();
        let (_dir, paths) = temp_paths();
        assert!(precheck_workspace(&paths, "ws-1").is_ok());
    }

    #[test]
    fn generates_machine_id_once_and_reuses_it_on_reload() {
        let _guard = TEST_GUARD.lock().unwrap();
        let (_dir, paths) = temp_paths();

        let first = load_or_init_identity(&paths, "ws-1", "https://monihub.example.com")
            .expect("first init");
        assert!(!first.machine_id.is_empty());
        assert!(first.runner_id.is_none());

        let second = load_or_init_identity(&paths, "ws-1", "https://monihub.example.com")
            .expect("second load");
        assert_eq!(first.machine_id, second.machine_id);
    }

    #[test]
    fn rejects_mismatched_workspace_before_any_mutation() {
        let _guard = TEST_GUARD.lock().unwrap();
        let (_dir, paths) = temp_paths();
        load_or_init_identity(&paths, "ws-1", "https://monihub.example.com").expect("first init");

        let precheck = precheck_workspace(&paths, "ws-2");
        assert!(precheck.is_err());

        let reload = load_or_init_identity(&paths, "ws-2", "https://monihub.example.com");
        assert!(reload.is_err());
    }

    #[test]
    fn force_rebind_clears_identity_only_on_workspace_mismatch() {
        let _guard = TEST_GUARD.lock().unwrap();
        let (_dir, paths) = temp_paths();
        // 无配置 / 同 workspace：不改动
        assert_eq!(rebind_workspace_if_mismatch(&paths, "ws-1").unwrap(), None);
        let first = load_or_init_identity(&paths, "ws-1", "https://monihub.example.com")
            .expect("first init");
        assert_eq!(rebind_workspace_if_mismatch(&paths, "ws-1").unwrap(), None);
        let same = load_or_init_identity(&paths, "ws-1", "https://monihub.example.com").unwrap();
        assert_eq!(first.machine_id, same.machine_id);

        // 不同 workspace：清除旧身份，随后可用新 workspace 生成新身份
        assert_eq!(
            rebind_workspace_if_mismatch(&paths, "ws-2")
                .unwrap()
                .as_deref(),
            Some("ws-1")
        );
        assert!(precheck_workspace(&paths, "ws-2").is_ok());
        let rebound = load_or_init_identity(&paths, "ws-2", "https://monihub.example.com").unwrap();
        assert_eq!(rebound.workspace_id, "ws-2");
        assert_ne!(rebound.machine_id, first.machine_id);
    }

    #[test]
    fn persists_runner_id_and_secret_after_registration() {
        let _guard = TEST_GUARD.lock().unwrap();
        let (_dir, paths) = temp_paths();
        load_or_init_identity(&paths, "ws-1", "https://monihub.example.com").expect("init");

        persist_registration(&paths, "runner-123", "plaintext-secret").expect("persist");

        let (_, config) = config::load_config(Some(paths.config.clone())).expect("reload");
        let runner = config.runner.expect("runner identity");
        assert_eq!(runner.runner_id.as_deref(), Some("runner-123"));
        assert_eq!(runner.runner_secret.as_deref(), Some("plaintext-secret"));
    }

    #[cfg(unix)]
    #[test]
    fn config_file_is_locked_to_current_user_after_persisting_secret() {
        use std::os::unix::fs::PermissionsExt;

        let _guard = TEST_GUARD.lock().unwrap();
        let (_dir, paths) = temp_paths();
        load_or_init_identity(&paths, "ws-1", "https://monihub.example.com").expect("init");
        persist_registration(&paths, "runner-123", "plaintext-secret").expect("persist");

        let mode = std::fs::metadata(&paths.config)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
}
