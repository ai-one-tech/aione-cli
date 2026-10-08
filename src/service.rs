use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use anyhow::{anyhow, Context};

use crate::env_file;

#[cfg(target_os = "macos")]
const APP_LABEL: &str = "com.aione-cli";
#[cfg(target_os = "linux")]
const LINUX_SERVICE_NAME: &str = "aione-cli.service";
#[cfg(target_os = "windows")]
const WINDOWS_TASK_NAME: &str = "Aione CLI";

/// 服务安装时要跑的具体命令行。本仓库只维护**一个**系统服务单元
/// （Linux `aione-cli.service` / Windows "Aione CLI"），`install()` 把这个
/// 单元的 `ExecStart` 指向 `Serve` 或 `Runner` 变体对应的子命令——同一台
/// 机器上两者是互斥的部署形态（要么是 Web UI/API 服务端，要么是
/// aione-monihub 的 Runner 客户端），这与现有"单服务单元"的基础设施保持
/// 一致，不引入第二个并行的服务单元。
#[derive(Debug, Clone)]
pub enum ServiceCommand {
    Serve {
        host: String,
        port: u16,
        config: Option<PathBuf>,
        database: Option<PathBuf>,
        auth_token: Option<String>,
    },
    /// 对应 `aione-cli runner start`。`token` 只在首次安装到一台全新机器时
    /// 需要（一次性安装令牌，用完即失效，重放也会被服务端拒绝，与现有
    /// `Serve` 变体里 `auth_token` 同样以明文参数形式出现在服务单元文件中
    /// 的做法一致，不在此另起新的密钥处理方式）。
    Runner {
        workspace_id: String,
        server_url: String,
        token: Option<String>,
        config: Option<PathBuf>,
    },
}

#[derive(Debug, Clone)]
pub struct ServiceInstallOptions {
    pub command: ServiceCommand,
}

pub fn install(options: ServiceInstallOptions) -> anyhow::Result<PathBuf> {
    let env_path = sync_environment()?;
    println!("synced service environment {}", env_path.display());
    platform::install(options)
}

pub fn uninstall() -> anyhow::Result<()> {
    platform::uninstall()
}

pub fn start() -> anyhow::Result<()> {
    platform::start()
}

pub fn stop() -> anyhow::Result<()> {
    platform::stop()
}

pub fn restart() -> anyhow::Result<()> {
    platform::restart()
}

pub fn status() -> anyhow::Result<()> {
    platform::status()
}

/// 仅 Windows 有意义：尝试把当前进程接入 Windows Service Control
/// Dispatcher。非 Windows 平台始终返回 `None`（永远走普通 CLI 流程），
/// 这样 `main()` 可以无条件调用它而不需要额外的 `#[cfg]`。
#[cfg(target_os = "windows")]
pub fn try_dispatch_as_service() -> Option<anyhow::Result<()>> {
    platform::try_dispatch_as_service()
}

#[cfg(not(target_os = "windows"))]
pub fn try_dispatch_as_service() -> Option<anyhow::Result<()>> {
    None
}

pub fn sync_environment() -> anyhow::Result<PathBuf> {
    let env_path = service_env_path()?;
    if let Some(parent) = env_path.parent() {
        fs::create_dir_all(parent).with_context(|| {
            format!(
                "creating service environment directory {}",
                parent.display()
            )
        })?;
    }

    let mut lines = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        lines.push(format!("PATH={}", quote_env_value(&path.to_string_lossy())));
    }
    if let Some(pm2_home) = std::env::var_os("PM2_HOME") {
        lines.push(format!(
            "PM2_HOME={}",
            quote_env_value(&pm2_home.to_string_lossy())
        ));
    }

    fs::write(&env_path, format!("{}\n", lines.join("\n")))
        .with_context(|| format!("writing service environment {}", env_path.display()))?;
    Ok(env_path)
}

pub fn load_synced_environment() -> anyhow::Result<Option<PathBuf>> {
    let env_path = service_env_path()?;
    if !env_path.exists() {
        return Ok(None);
    }

    for (key, value) in env_file::load_env_file(Some(env_path.as_path()), None)? {
        std::env::set_var(key, value);
    }
    Ok(Some(env_path))
}

pub fn service_env_path() -> anyhow::Result<PathBuf> {
    let home = dirs::home_dir()
        .ok_or_else(|| anyhow!("cannot resolve home directory"))?
        .join(".aione-cli");
    Ok(home.join("service.env"))
}

fn command_args(options: &ServiceInstallOptions) -> Vec<OsString> {
    match &options.command {
        ServiceCommand::Serve {
            host,
            port,
            config,
            database,
            auth_token,
        } => {
            let mut args = vec![
                OsString::from("serve"),
                OsString::from("--host"),
                OsString::from(host),
                OsString::from("--port"),
                OsString::from(port.to_string()),
            ];
            if let Some(config) = config {
                args.push(OsString::from("--config"));
                args.push(config.as_os_str().to_os_string());
            }
            if let Some(database) = database {
                args.push(OsString::from("--database"));
                args.push(database.as_os_str().to_os_string());
            }
            if let Some(auth_token) = auth_token {
                args.push(OsString::from("--auth-token"));
                args.push(OsString::from(auth_token));
            }
            args
        }
        ServiceCommand::Runner {
            workspace_id,
            server_url,
            token,
            config,
        } => {
            let mut args = vec![
                OsString::from("runner"),
                OsString::from("start"),
                OsString::from("--workspace-id"),
                OsString::from(workspace_id),
                OsString::from("--server-url"),
                OsString::from(server_url),
            ];
            if let Some(token) = token {
                args.push(OsString::from("--token"));
                args.push(OsString::from(token));
            }
            if let Some(config) = config {
                args.push(OsString::from("--config"));
                args.push(config.as_os_str().to_os_string());
            }
            args
        }
    }
}

fn current_exe() -> anyhow::Result<PathBuf> {
    std::env::current_exe().context("resolving current executable path")
}

fn quote_env_value(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn run_status(mut command: Command, display: &str) -> anyhow::Result<()> {
    let status = command
        .status()
        .with_context(|| format!("running {display}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(anyhow!("{display} failed with status {status}"))
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;

    pub fn install(options: ServiceInstallOptions) -> anyhow::Result<PathBuf> {
        let service_path = service_file_path()?;
        if let Some(parent) = service_path.parent() {
            fs::create_dir_all(parent).context("creating systemd user service directory")?;
        }
        fs::write(&service_path, service_file_content(&options)?)
            .with_context(|| format!("writing service file {}", service_path.display()))?;
        run_systemctl(&["daemon-reload"])?;
        run_systemctl(&["enable", LINUX_SERVICE_NAME])?;
        println!("installed and enabled {}", service_path.display());
        Ok(service_path)
    }

    pub fn uninstall() -> anyhow::Result<()> {
        let _ = run_systemctl(&["stop", LINUX_SERVICE_NAME]);
        let _ = run_systemctl(&["disable", LINUX_SERVICE_NAME]);
        let service_path = service_file_path()?;
        if service_path.exists() {
            fs::remove_file(&service_path)
                .with_context(|| format!("removing service file {}", service_path.display()))?;
        }
        run_systemctl(&["daemon-reload"])?;
        println!("uninstalled {LINUX_SERVICE_NAME}");
        Ok(())
    }

    pub fn start() -> anyhow::Result<()> {
        run_systemctl(&["start", LINUX_SERVICE_NAME])
    }

    pub fn stop() -> anyhow::Result<()> {
        run_systemctl(&["stop", LINUX_SERVICE_NAME])
    }

    pub fn restart() -> anyhow::Result<()> {
        run_systemctl(&["restart", LINUX_SERVICE_NAME])
    }

    pub fn status() -> anyhow::Result<()> {
        run_systemctl(&["status", LINUX_SERVICE_NAME, "--no-pager"])
    }

    fn service_file_path() -> anyhow::Result<PathBuf> {
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|home| home.join(".config")))
            .ok_or_else(|| anyhow!("cannot resolve user config directory"))?;
        Ok(config_home.join("systemd/user").join(LINUX_SERVICE_NAME))
    }

    fn service_file_content(options: &ServiceInstallOptions) -> anyhow::Result<String> {
        let exe = current_exe()?;
        let args = command_args(options);
        let env_path = service_env_path()?;
        let exec_start = std::iter::once(systemd_escape_arg(exe.as_path().as_os_str()))
            .chain(args.iter().map(|arg| systemd_escape_arg(arg.as_os_str())))
            .collect::<Vec<_>>()
            .join(" ");
        let environment_file = systemd_escape_arg(env_path.as_os_str());

        Ok(format!(
            r#"[Unit]
Description=Aione CLI local service
After=network.target

[Service]
Type=simple
EnvironmentFile=-{environment_file}
ExecStart={exec_start}
Restart=on-failure
RestartSec=2
KillMode=process

[Install]
WantedBy=default.target
"#
        ))
    }

    fn systemd_escape_arg(arg: &std::ffi::OsStr) -> String {
        let value = arg.to_string_lossy();
        if value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._:-=+".contains(c))
        {
            value.into_owned()
        } else {
            format!("'{}'", value.replace('\'', "'\\''"))
        }
    }

    fn run_systemctl(args: &[&str]) -> anyhow::Result<()> {
        let mut command = Command::new("systemctl");
        command.arg("--user").args(args);
        run_status(command, &format!("systemctl --user {}", args.join(" ")))
    }
}

/// Windows 下通过 Windows Service Control Manager（SCM）注册/管理服务，
/// 使用 `windows-service` crate 的类型安全封装而不是包装 `sc.exe` 命令行
/// （design.md D7：`sc.exe` 的本地化错误信息解析和账户权限设置比直接调用
/// Win32 Service API 更脆弱）。
///
/// **关于命令行参数的传递方式**：`ServiceInfo.launch_arguments` 会被
/// `windows-service` 拼接进注册到 SCM 的 `ImagePath`（即可执行文件路径 +
/// 固定参数的完整命令行字符串），因此 SCM 启动服务时，操作系统创建的
/// 进程的 `std::env::args()` 本身就已经带有这些参数（例如
/// `aione-cli.exe runner start --workspace-id ... --server-url ...`）——
/// 这与 Linux systemd 的 `ExecStart=` 行为一致。`service_main` 回调收到的
/// `arguments: Vec<OsString>` 参数是 Win32 `StartService` 调用时才会用到
/// 的运行期参数（本实现不使用，固定为空），**不要**和 `ImagePath` 里的
/// 固定参数混淆。
///
/// **关于服务控制协议**：仅仅注册/启动/停止服务（SCM 层面）不足以让进程
/// 真正"表现为"一个 Windows 服务——进程必须在启动后尽快调用
/// `StartServiceCtrlDispatcherW`（这里通过 [`try_dispatch_as_service`]
/// 包装），否则 SCM 会认定启动失败。[`try_dispatch_as_service`] 在
/// `main()` 里最先调用：若当前进程确实是被 SCM 启动的，该调用会成功并
/// 阻塞当前线程直到服务停止（真正的业务逻辑在系统另开的后台线程上通过
/// 回调运行）；若是用户在终端里直接执行 `aione-cli.exe ...`（不是被 SCM
/// 启动），Win32 API 会返回错误，`try_dispatch_as_service` 据此返回
/// `None`，`main()` 据此继续走普通 CLI 流程。
#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use windows_service::service::{
        ServiceAccess, ServiceErrorControl, ServiceInfo, ServiceStartType, ServiceState,
        ServiceType,
    };
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

    const SERVICE_NAME: &str = WINDOWS_TASK_NAME;

    pub fn install(options: ServiceInstallOptions) -> anyhow::Result<PathBuf> {
        let manager = open_manager(ServiceManagerAccess::CREATE_SERVICE)?;
        let exe = current_exe()?;
        let launch_arguments = command_args(&options)
            .into_iter()
            .map(std::ffi::OsString::from)
            .collect();
        let info = ServiceInfo {
            name: std::ffi::OsString::from(SERVICE_NAME),
            display_name: std::ffi::OsString::from(SERVICE_NAME),
            service_type: ServiceType::OWN_PROCESS,
            start_type: ServiceStartType::AutoStart,
            error_control: ServiceErrorControl::Normal,
            executable_path: exe.clone(),
            launch_arguments,
            dependencies: vec![],
            account_name: None, // 以 LocalSystem 账户运行
            account_password: None,
        };
        let service = manager
            .create_service(&info, ServiceAccess::CHANGE_CONFIG)
            .context("creating Windows service")?;
        let _ = service.set_description("Aione CLI local service");
        println!("installed Windows service {SERVICE_NAME}");
        Ok(exe)
    }

    pub fn uninstall() -> anyhow::Result<()> {
        let _ = stop();
        let manager = open_manager(ServiceManagerAccess::CONNECT)?;
        let service = manager
            .open_service(SERVICE_NAME, ServiceAccess::DELETE)
            .context("opening Windows service for deletion")?;
        service.delete().context("deleting Windows service")?;
        println!("uninstalled Windows service {SERVICE_NAME}");
        Ok(())
    }

    pub fn start() -> anyhow::Result<()> {
        let manager = open_manager(ServiceManagerAccess::CONNECT)?;
        let service = manager
            .open_service(SERVICE_NAME, ServiceAccess::START)
            .context("opening Windows service to start")?;
        service
            .start::<&std::ffi::OsStr>(&[])
            .context("starting Windows service")
    }

    pub fn stop() -> anyhow::Result<()> {
        let manager = open_manager(ServiceManagerAccess::CONNECT)?;
        let service = manager
            .open_service(SERVICE_NAME, ServiceAccess::STOP)
            .context("opening Windows service to stop")?;
        service.stop().context("stopping Windows service")?;
        Ok(())
    }

    pub fn restart() -> anyhow::Result<()> {
        stop()?;
        start()
    }

    pub fn status() -> anyhow::Result<()> {
        let manager = open_manager(ServiceManagerAccess::CONNECT)?;
        let service = manager
            .open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS)
            .context("opening Windows service to query status")?;
        let status = service.query_status().context("querying service status")?;
        println!("{SERVICE_NAME}: {:?}", status.current_state);
        Ok(())
    }

    fn open_manager(access: ServiceManagerAccess) -> anyhow::Result<ServiceManager> {
        ServiceManager::local_computer(None::<&str>, access).context("connecting to Windows SCM")
    }

    windows_service::define_windows_service!(ffi_service_main, handle_service_main);

    /// 尝试以 Windows 服务身份启动。成功（被 SCM 启动）时阻塞直到服务停止，
    /// 返回 `Some(result)`；若当前进程不是被 SCM 启动的（普通终端调用），
    /// 返回 `None`，调用方据此转入正常 CLI 流程。
    pub fn try_dispatch_as_service() -> Option<anyhow::Result<()>> {
        match windows_service::service_dispatcher::start(SERVICE_NAME, ffi_service_main) {
            Ok(()) => Some(Ok(())),
            Err(_) => None,
        }
    }

    fn handle_service_main(_arguments: Vec<std::ffi::OsString>) {
        if let Err(error) = run_as_service() {
            tracing::error!(%error, "windows service exited with error");
        }
    }

    /// 真正的业务逻辑复用普通 CLI 的入口——SCM 启动进程时，操作系统已经把
    /// `ImagePath` 里的固定参数当成本进程的 `std::env::args()`（见上方模块
    /// 文档），所以这里不需要额外传参，直接解析当前进程的真实 argv 即可。
    fn run_as_service() -> anyhow::Result<()> {
        use std::sync::mpsc;
        use std::time::Duration;
        use windows_service::service::{
            ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceStatus,
        };
        use windows_service::service_control_handler::{self, ServiceControlHandlerResult};

        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let event_handler = move |control_event| -> ServiceControlHandlerResult {
            match control_event {
                ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
                ServiceControl::Stop => {
                    let _ = stop_tx.send(());
                    ServiceControlHandlerResult::NoError
                }
                _ => ServiceControlHandlerResult::NotImplemented,
            }
        };
        let status_handle = service_control_handler::register(SERVICE_NAME, event_handler)
            .context("registering Windows service control handler")?;
        status_handle
            .set_service_status(ServiceStatus {
                service_type: ServiceType::OWN_PROCESS,
                current_state: ServiceState::Running,
                controls_accepted: ServiceControlAccept::STOP,
                exit_code: ServiceExitCode::Win32(0),
                checkpoint: 0,
                wait_hint: Duration::default(),
                process_id: None,
            })
            .context("reporting Running status to SCM")?;

        // 简化处理：收到 Stop 控制事件后直接退出进程。`serve`/`runner start`
        // 都是长驻循环，没有现成的取消令牌贯穿到这一层；直接退出对 SCM 而言
        // 等价于"服务已停止"（下一次 query_status 会看到进程不存在），
        // 代价是跳过了业务逻辑自身的优雅关闭钩子（例如 WS 正常关闭帧）。
        std::thread::spawn(|| {
            let _ = stop_rx.recv();
            std::process::exit(0);
        });

        crate::run_command_blocking()
    }
}
