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

#[derive(Debug, Clone)]
pub struct ServiceInstallOptions {
    pub host: String,
    pub port: u16,
    pub config: Option<PathBuf>,
    pub database: Option<PathBuf>,
    pub auth_token: Option<String>,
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

fn serve_args(options: &ServiceInstallOptions) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("serve"),
        OsString::from("--host"),
        OsString::from(&options.host),
        OsString::from("--port"),
        OsString::from(options.port.to_string()),
    ];
    if let Some(config) = &options.config {
        args.push(OsString::from("--config"));
        args.push(config.as_os_str().to_os_string());
    }
    if let Some(database) = &options.database {
        args.push(OsString::from("--database"));
        args.push(database.as_os_str().to_os_string());
    }
    if let Some(auth_token) = &options.auth_token {
        args.push(OsString::from("--auth-token"));
        args.push(OsString::from(auth_token));
    }
    args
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
        let args = serve_args(options);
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

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::path::Path;

        #[test]
        fn escapes_systemd_args() {
            assert_eq!(
                systemd_escape_arg(Path::new("/usr/bin/aione-cli").as_os_str()),
                "/usr/bin/aione-cli"
            );
            assert_eq!(
                systemd_escape_arg(Path::new("/tmp/aione cli").as_os_str()),
                "'/tmp/aione cli'"
            );
        }

        /// 回归测试：unit 文件必须显式声明 `KillMode=process`，否则
        /// `systemctl --user stop`（`aione-cli stop`/`uninstall` 都会触发）
        /// 默认走 `KillMode=control-group`，把 cgroup 里所有子孙进程一并
        /// 杀掉——包括通过 `setsid()` 脱离会话的 action run 子进程和 pm2
        /// 守护进程/被管理进程，即使它们本意是"跨重启存活"。已用真实
        /// systemd --user 服务实测确认：缺省 KillMode 会杀掉 setsid 出去
        /// 的子进程，加上 `KillMode=process` 后子进程能在 stop 后存活。
        #[test]
        fn service_file_sets_kill_mode_process_so_stop_does_not_kill_child_processes() {
            let options = ServiceInstallOptions {
                host: "127.0.0.1".to_string(),
                port: 8080,
                config: None,
                database: None,
                auth_token: None,
            };
            let content = service_file_content(&options).unwrap();
            assert!(
                content.contains("KillMode=process"),
                "unit file must set KillMode=process, otherwise `systemctl stop` \
                 (systemd default KillMode=control-group) kills every process in \
                 the service's cgroup, including detached action-run children and \
                 the pm2 daemon/managed processes:\n{content}"
            );
        }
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
        let args = serve_args(options)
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

#[cfg(target_os = "windows")]
mod platform {
    use super::*;

    pub fn install(options: ServiceInstallOptions) -> anyhow::Result<PathBuf> {
        let command = windows_task_command(&options)?;
        schtasks(&[
            "/Create",
            "/F",
            "/SC",
            "ONLOGON",
            "/TN",
            WINDOWS_TASK_NAME,
            "/TR",
            &command,
        ])?;
        println!("installed and enabled scheduled task {WINDOWS_TASK_NAME}");
        Ok(PathBuf::from(WINDOWS_TASK_NAME))
    }

    pub fn uninstall() -> anyhow::Result<()> {
        let _ = schtasks(&["/End", "/TN", WINDOWS_TASK_NAME]);
        let _ = schtasks(&["/Delete", "/F", "/TN", WINDOWS_TASK_NAME]);
        println!("uninstalled scheduled task {WINDOWS_TASK_NAME}");
        Ok(())
    }

    pub fn start() -> anyhow::Result<()> {
        schtasks(&["/Run", "/TN", WINDOWS_TASK_NAME])
    }

    pub fn stop() -> anyhow::Result<()> {
        schtasks(&["/End", "/TN", WINDOWS_TASK_NAME])
    }

    pub fn restart() -> anyhow::Result<()> {
        let _ = schtasks(&["/End", "/TN", WINDOWS_TASK_NAME]);
        schtasks(&["/Run", "/TN", WINDOWS_TASK_NAME])
    }

    pub fn status() -> anyhow::Result<()> {
        schtasks(&["/Query", "/TN", WINDOWS_TASK_NAME, "/V", "/FO", "LIST"])
    }

    fn windows_task_command(options: &ServiceInstallOptions) -> anyhow::Result<String> {
        let exe = current_exe()?;
        let args = serve_args(options);
        let mut parts = vec![windows_quote(&exe.as_os_str().to_string_lossy())];
        parts.extend(args.iter().map(|arg| windows_quote(&arg.to_string_lossy())));
        Ok(parts.join(" "))
    }

    fn windows_quote(value: &str) -> String {
        format!("\"{}\"", value.replace('"', "\\\""))
    }

    fn schtasks(args: &[&str]) -> anyhow::Result<()> {
        let mut command = Command::new("schtasks.exe");
        command.args(args);
        run_status(command, &format!("schtasks {}", args.join(" ")))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod platform {
    use super::*;

    pub fn install(_options: ServiceInstallOptions) -> anyhow::Result<PathBuf> {
        Err(anyhow!(
            "service mode is not supported on this operating system"
        ))
    }

    pub fn uninstall() -> anyhow::Result<()> {
        Err(anyhow!(
            "service mode is not supported on this operating system"
        ))
    }

    pub fn start() -> anyhow::Result<()> {
        Err(anyhow!(
            "service mode is not supported on this operating system"
        ))
    }

    pub fn stop() -> anyhow::Result<()> {
        Err(anyhow!(
            "service mode is not supported on this operating system"
        ))
    }

    pub fn restart() -> anyhow::Result<()> {
        Err(anyhow!(
            "service mode is not supported on this operating system"
        ))
    }

    pub fn status() -> anyhow::Result<()> {
        Err(anyhow!(
            "service mode is not supported on this operating system"
        ))
    }
}
