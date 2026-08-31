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
}
