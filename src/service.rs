use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
#[cfg(any(target_os = "linux", target_os = "macos"))]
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
/// 单元的 `ExecStart` 永远指向 `serve` 子命令——Web UI/API 服务端和
/// aione-monihub 的 Runner 客户端合并为同一个进程：`runner_workspace_id` /
/// `runner_server_url` 非空时，`serve` 在提供 API/Web 服务的同时额外跑一份
/// Runner 客户端后台任务，不再是两个互斥的部署形态。
#[derive(Debug, Clone)]
pub enum ServiceCommand {
    Serve {
        host: String,
        port: u16,
        config: Option<PathBuf>,
        database: Option<PathBuf>,
        auth_token: Option<String>,
        /// aione-monihub workspace ID。`None` 时 `serve` 纯跑 API/Web 服务，
        /// 不启动 Runner 客户端。
        runner_workspace_id: Option<String>,
        runner_server_url: Option<String>,
        /// 一次性安装令牌。只有本机从未成功注册过时才需要（用完即失效，
        /// 重放也会被服务端拒绝，与 `auth_token` 同样以明文参数形式出现在
        /// 服务单元文件中的做法一致，不在此另起新的密钥处理方式）。
        runner_token: Option<String>,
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
            runner_workspace_id,
            runner_server_url,
            runner_token,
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
            if let Some(runner_workspace_id) = runner_workspace_id {
                args.push(OsString::from("--runner-workspace-id"));
                args.push(OsString::from(runner_workspace_id));
            }
            if let Some(runner_server_url) = runner_server_url {
                args.push(OsString::from("--runner-server-url"));
                args.push(OsString::from(runner_server_url));
            }
            if let Some(runner_token) = runner_token {
                args.push(OsString::from("--runner-token"));
                args.push(OsString::from(runner_token));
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

#[cfg(any(target_os = "linux", target_os = "macos"))]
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

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    pub fn install(options: ServiceInstallOptions) -> anyhow::Result<PathBuf> {
        let plist_path = plist_path()?;
        if let Some(parent) = plist_path.parent() {
            fs::create_dir_all(parent).context("creating LaunchAgents directory")?;
        }
        fs::write(&plist_path, plist_content(&options)?)
            .with_context(|| format!("writing launch agent {}", plist_path.display()))?;
        let _ = launchctl(&[
            "bootout",
            &gui_domain(),
            plist_path_str(&plist_path)?.as_str(),
        ]);
        launchctl(&[
            "bootstrap",
            &gui_domain(),
            plist_path_str(&plist_path)?.as_str(),
        ])?;
        launchctl(&["enable", &format!("{}/{}", gui_domain(), APP_LABEL)])?;
        println!("installed and enabled {}", plist_path.display());
        Ok(plist_path)
    }

    pub fn uninstall() -> anyhow::Result<()> {
        let path = plist_path()?;
        let _ = launchctl(&["bootout", &gui_domain(), plist_path_str(&path)?.as_str()]);
        if path.exists() {
            fs::remove_file(&path)
                .with_context(|| format!("removing launch agent {}", path.display()))?;
        }
        println!("uninstalled {APP_LABEL}");
        Ok(())
    }

    pub fn start() -> anyhow::Result<()> {
        launchctl(&[
            "kickstart",
            "-k",
            &format!("{}/{}", gui_domain(), APP_LABEL),
        ])
    }

    pub fn stop() -> anyhow::Result<()> {
        launchctl(&["bootout", &gui_domain(), APP_LABEL])
    }

    pub fn restart() -> anyhow::Result<()> {
        launchctl(&[
            "kickstart",
            "-k",
            &format!("{}/{}", gui_domain(), APP_LABEL),
        ])
    }

    pub fn status() -> anyhow::Result<()> {
        launchctl(&["print", &format!("{}/{}", gui_domain(), APP_LABEL)])
    }

    fn plist_path() -> anyhow::Result<PathBuf> {
        dirs::home_dir()
            .map(|home| {
                home.join("Library/LaunchAgents")
                    .join(format!("{APP_LABEL}.plist"))
            })
            .ok_or_else(|| anyhow!("cannot resolve home directory"))
    }

    fn plist_content(options: &ServiceInstallOptions) -> anyhow::Result<String> {
        let exe = current_exe()?;
        let args = command_args(options)
            .into_iter()
            .map(|arg| {
                format!(
                    "        <string>{}</string>",
                    xml_escape(&arg.to_string_lossy())
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{APP_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
{args}
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>StandardOutPath</key>
    <string>/tmp/aione-cli.out.log</string>
    <key>StandardErrorPath</key>
    <string>/tmp/aione-cli.err.log</string>
</dict>
</plist>
"#,
            xml_escape(&exe.display().to_string())
        ))
    }

    fn gui_domain() -> String {
        format!("gui/{}", unsafe { libc::getuid() })
    }

    fn plist_path_str(path: &PathBuf) -> anyhow::Result<String> {
        path.to_str()
            .map(ToOwned::to_owned)
            .ok_or_else(|| anyhow!("launch agent path is not valid UTF-8"))
    }

    fn launchctl(args: &[&str]) -> anyhow::Result<()> {
        let mut command = Command::new("launchctl");
        command.args(args);
        run_status(command, &format!("launchctl {}", args.join(" ")))
    }

    fn xml_escape(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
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
        std::thread::spawn(move || {
            let _ = stop_rx.recv();
            std::process::exit(0);
        });

        crate::run_command_blocking()
    }
}
