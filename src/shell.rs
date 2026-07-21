use std::env;
use std::path::{Path, PathBuf};

use tokio::process::Command;

pub fn command(script: &str) -> Command {
    let shell = detect_default_shell();
    let mut cmd = Command::new(&shell);
    configure_script_args(&mut cmd, &shell, script);
    apply_bash_env(&mut cmd, &shell);
    cmd
}

pub fn interactive_command() -> Command {
    let shell = detect_default_shell();
    let mut cmd = Command::new(&shell);
    configure_interactive_args(&mut cmd);
    apply_bash_env(&mut cmd, &shell);
    cmd
}

/// bash only sources `.bashrc` for interactive shells. Our sessions and
/// script runs are non-interactive (no `-i`, see `configure_interactive_args`)
/// to avoid job-control warnings and prompt bleed on non-tty pipes, so
/// `~/.bashrc` would otherwise never load and user PATH/env customizations
/// there would be missed. `BASH_ENV` is bash's dedicated hook for sourcing a
/// file in non-interactive shells; point it at `~/.bashrc` unless the caller
/// already set one. zsh needs no equivalent: `~/.zshenv` loads unconditionally.
#[cfg(not(windows))]
fn apply_bash_env(cmd: &mut Command, shell: &Path) {
    if env::var_os("BASH_ENV").is_some() {
        return;
    }
    let is_bash = shell
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == "bash");
    if !is_bash {
        return;
    }
    if let Some(home) = dirs::home_dir() {
        cmd.env("BASH_ENV", home.join(".bashrc"));
    }
}

#[cfg(windows)]
fn apply_bash_env(_cmd: &mut Command, _shell: &Path) {}

pub fn set_env_command(key: &str, value: &str) -> anyhow::Result<String> {
    validate_env_key(key)?;
    if cfg!(windows) {
        Ok(format!("set \"{}={}\"", key, value.replace('"', "\"\"")))
    } else {
        Ok(format!("export {}={}", key, shell_escape(value)))
    }
}

#[cfg(windows)]
fn detect_default_shell() -> PathBuf {
    if env::var_os("PSModulePath").is_some() {
        find_windows_executable("pwsh.exe")
            .or_else(|| find_windows_executable("powershell.exe"))
            .unwrap_or_else(|| {
                PathBuf::from(
                    r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
                )
            })
    } else {
        find_windows_executable("cmd.exe")
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"))
    }
}

#[cfg(windows)]
fn find_windows_executable(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
}

#[cfg(not(windows))]
fn detect_default_shell() -> PathBuf {
    if let Some(shell) = env::var_os("SHELL") {
        let shell = PathBuf::from(shell);
        if shell.is_file() {
            return shell;
        }
    }

    [
        "/bin/zsh",
        "/bin/bash",
        "/usr/bin/zsh",
        "/usr/bin/bash",
        "/bin/sh",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|shell| shell.is_file())
    .unwrap_or_else(|| PathBuf::from("/bin/sh"))
}

#[cfg(windows)]
fn configure_script_args(cmd: &mut Command, shell: &Path, script: &str) {
    let shell_name = shell
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if shell_name.eq_ignore_ascii_case("cmd.exe") {
        cmd.args(["/C", script]);
    } else {
        cmd.args(["-NoLogo", "-NoProfile", "-Command", script]);
    }
}

#[cfg(not(windows))]
fn configure_script_args(cmd: &mut Command, _shell: &Path, script: &str) {
    cmd.args(["-lc", script]);
}

pub fn supervised_script(script: &str) -> String {
    if cfg!(windows) {
        script.to_string()
    } else {
        format!(
            "trap 'trap - TERM INT HUP; kill -TERM -- -$$ 2>/dev/null' TERM INT HUP\n{}",
            script
        )
    }
}

#[cfg(windows)]
fn configure_interactive_args(_cmd: &mut Command) {}

#[cfg(not(windows))]
fn configure_interactive_args(cmd: &mut Command) {
    // Keep in sync with aione-termgrid's shellResolver.getDefaultShell():
    // only pass `-l` (login shell) so profile scripts load. termgrid relies
    // on a real PTY for shells to auto-detect interactive mode; we mirror
    // its args here without introducing a PTY layer.
    cmd.args(["-l"]);
}

fn shell_escape(input: &str) -> String {
    if input
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_+-./:=@".contains(c))
    {
        input.to_string()
    } else {
        format!("'{}'", input.replace('\'', "'\\''"))
    }
}

fn validate_env_key(key: &str) -> anyhow::Result<()> {
    let valid = !key.is_empty()
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && key
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if valid {
        Ok(())
    } else {
        Err(anyhow::anyhow!("invalid environment variable name `{key}`"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // `apply_bash_env` reads the process-wide `BASH_ENV` var, so tests that
    // touch it must not run concurrently with each other.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn rejects_invalid_env_keys() {
        assert!(set_env_command("OK_1", "value").is_ok());
        assert!(set_env_command("1_BAD", "value").is_err());
        assert!(set_env_command("BAD-NAME", "value").is_err());
    }

    #[cfg(not(windows))]
    fn env_value(cmd: &Command, key: &str) -> Option<std::ffi::OsString> {
        cmd.as_std()
            .get_envs()
            .find(|(name, _)| *name == key)
            .and_then(|(_, value)| value.map(|v| v.to_os_string()))
    }

    #[cfg(not(windows))]
    #[test]
    fn sets_bash_env_for_bash() {
        let _guard = ENV_LOCK.lock().unwrap();
        env::remove_var("BASH_ENV");
        let mut cmd = Command::new("bash");
        apply_bash_env(&mut cmd, Path::new("/bin/bash"));
        let expected = dirs::home_dir().unwrap().join(".bashrc");
        assert_eq!(env_value(&cmd, "BASH_ENV"), Some(expected.into()));
    }

    #[cfg(not(windows))]
    #[test]
    fn skips_bash_env_for_non_bash_shells() {
        let _guard = ENV_LOCK.lock().unwrap();
        env::remove_var("BASH_ENV");
        let mut cmd = Command::new("zsh");
        apply_bash_env(&mut cmd, Path::new("/bin/zsh"));
        assert_eq!(env_value(&cmd, "BASH_ENV"), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn does_not_override_existing_bash_env() {
        let _guard = ENV_LOCK.lock().unwrap();
        env::set_var("BASH_ENV", "/tmp/custom_env_file");
        let mut cmd = Command::new("bash");
        apply_bash_env(&mut cmd, Path::new("/bin/bash"));
        env::remove_var("BASH_ENV");
        // apply_bash_env should not have set an override on the command itself.
        assert_eq!(env_value(&cmd, "BASH_ENV"), None);
    }
}
