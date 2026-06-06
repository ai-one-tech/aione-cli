use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use anyhow::{anyhow, Context};

const SERVICE_NAME: &str = "aione-cli.service";

#[derive(Debug, Clone)]
pub struct ServiceInstallOptions {
    pub host: String,
    pub port: u16,
    pub config: Option<PathBuf>,
    pub database: Option<PathBuf>,
}

pub fn install(options: ServiceInstallOptions) -> anyhow::Result<PathBuf> {
    require_linux()?;
    let service_path = service_file_path()?;
    if let Some(parent) = service_path.parent() {
        fs::create_dir_all(parent).context("creating systemd user service directory")?;
    }
    fs::write(&service_path, service_file_content(&options)?)
        .with_context(|| format!("writing service file {}", service_path.display()))?;
    run_systemctl(&["daemon-reload"])?;
    println!("installed {}", service_path.display());
    Ok(service_path)
}

pub fn uninstall() -> anyhow::Result<()> {
    require_linux()?;
    let _ = run_systemctl(&["stop", SERVICE_NAME]);
    let _ = run_systemctl(&["disable", SERVICE_NAME]);
    let service_path = service_file_path()?;
    if service_path.exists() {
        fs::remove_file(&service_path)
            .with_context(|| format!("removing service file {}", service_path.display()))?;
    }
    run_systemctl(&["daemon-reload"])?;
    println!("uninstalled {SERVICE_NAME}");
    Ok(())
}

pub fn start() -> anyhow::Result<()> {
    require_linux()?;
    run_systemctl(&["start", SERVICE_NAME])
}

pub fn stop() -> anyhow::Result<()> {
    require_linux()?;
    run_systemctl(&["stop", SERVICE_NAME])
}

pub fn restart() -> anyhow::Result<()> {
    require_linux()?;
    run_systemctl(&["restart", SERVICE_NAME])
}

pub fn status() -> anyhow::Result<()> {
    require_linux()?;
    run_systemctl(&["status", SERVICE_NAME, "--no-pager"])
}

fn service_file_path() -> anyhow::Result<PathBuf> {
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")))
        .ok_or_else(|| anyhow!("cannot resolve user config directory"))?;
    Ok(config_home.join("systemd/user").join(SERVICE_NAME))
}

fn service_file_content(options: &ServiceInstallOptions) -> anyhow::Result<String> {
    let exe = std::env::current_exe().context("resolving current executable path")?;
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
    let exec_start = std::iter::once(systemd_escape_arg(exe.as_path().as_os_str()))
        .chain(args.iter().map(|arg| systemd_escape_arg(arg.as_os_str())))
        .collect::<Vec<_>>()
        .join(" ");

    Ok(format!(
        r#"[Unit]
Description=Aione CLI local service
After=network.target

[Service]
Type=simple
ExecStart={exec_start}
Restart=on-failure
RestartSec=2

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
    let status = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .status()
        .with_context(|| format!("running systemctl --user {}", args.join(" ")))?;
    if status.success() {
        Ok(())
    } else {
        Err(anyhow!(
            "systemctl --user {} failed with status {}",
            args.join(" "),
            status
        ))
    }
}

fn require_linux() -> anyhow::Result<()> {
    if cfg!(target_os = "linux") {
        Ok(())
    } else {
        Err(anyhow!("service mode currently supports Linux systemd user services only"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn escapes_systemd_args() {
        assert_eq!(systemd_escape_arg(Path::new("/usr/bin/aione-cli").as_os_str()), "/usr/bin/aione-cli");
        assert_eq!(systemd_escape_arg(Path::new("/tmp/aione cli").as_os_str()), "'/tmp/aione cli'");
    }
}
