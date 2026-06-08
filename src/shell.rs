use std::ffi::OsString;
#[cfg(unix)]
use std::path::Path;

use tokio::process::Command;

pub fn command(script: &str) -> Command {
    let shell = script_shell_program();
    let mut cmd = Command::new(&shell);
    cmd.args(shell_script_args(&shell, script));
    cmd
}

pub fn interactive_command() -> Command {
    let shell = interactive_shell_program();
    let mut cmd = Command::new(&shell);
    cmd.args(interactive_shell_args(&shell));
    cmd
}

pub fn script_shell_program() -> OsString {
    if cfg!(windows) {
        OsString::from("cmd.exe")
    } else {
        let shell = unix_shell_program();
        if supports_login_script_shell(&shell) {
            shell
        } else {
            OsString::from("sh")
        }
    }
}

pub fn shell_command_line(program: &str, args: &[String]) -> String {
    std::iter::once(shell_quote(program))
        .chain(args.iter().map(|arg| shell_quote(arg)))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn shell_quote(input: &str) -> String {
    shell_escape(input)
}

pub fn set_env_command(key: &str, value: &str) -> anyhow::Result<String> {
    validate_env_key(key)?;
    if cfg!(windows) {
        Ok(format!("set \"{}={}\"", key, value.replace('"', "\"\"")))
    } else {
        Ok(format!("export {}={}", key, shell_escape(value)))
    }
}

fn interactive_shell_program() -> OsString {
    if cfg!(windows) {
        OsString::from("cmd.exe")
    } else {
        unix_shell_program()
    }
}

fn shell_script_args(shell: &OsString, script: &str) -> Vec<String> {
    if cfg!(windows) {
        vec!["/C".to_string(), script.to_string()]
    } else if supports_login_script_shell(shell) {
        vec!["-lc".to_string(), script.to_string()]
    } else {
        vec!["-c".to_string(), script.to_string()]
    }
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

fn interactive_shell_args(shell: &OsString) -> Vec<String> {
    if cfg!(windows) {
        Vec::new()
    } else if supports_login_interactive_shell(shell) {
        vec!["-l".to_string(), "-i".to_string()]
    } else {
        vec!["-i".to_string()]
    }
}

#[cfg(unix)]
fn unix_shell_program() -> OsString {
    if let Some(shell) = std::env::var_os("SHELL").filter(|value| !value.is_empty()) {
        return shell;
    }

    unsafe {
        let passwd = libc::getpwuid(libc::getuid());
        if !passwd.is_null() && !(*passwd).pw_shell.is_null() {
            let shell = std::ffi::CStr::from_ptr((*passwd).pw_shell)
                .to_string_lossy()
                .into_owned();
            if !shell.is_empty() {
                return OsString::from(shell);
            }
        }
    }

    OsString::from("sh")
}

#[cfg(not(unix))]
fn unix_shell_program() -> OsString {
    OsString::from("sh")
}

fn supports_login_script_shell(shell: &OsString) -> bool {
    if cfg!(windows) {
        return false;
    }

    let Some(name) = shell_name(shell) else {
        return false;
    };
    matches!(name.as_str(), "bash" | "zsh" | "ksh" | "mksh")
}

fn supports_login_interactive_shell(shell: &OsString) -> bool {
    if cfg!(windows) {
        return false;
    }

    let Some(name) = shell_name(shell) else {
        return false;
    };
    matches!(name.as_str(), "bash" | "zsh" | "fish" | "ksh" | "mksh")
}

#[cfg(unix)]
fn shell_name(shell: &OsString) -> Option<String> {
    Path::new(shell)
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.trim_start_matches('-').to_string())
}

#[cfg(not(unix))]
fn shell_name(_shell: &OsString) -> Option<String> {
    None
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

    #[test]
    fn rejects_invalid_env_keys() {
        assert!(set_env_command("OK_1", "value").is_ok());
        assert!(set_env_command("1_BAD", "value").is_err());
        assert!(set_env_command("BAD-NAME", "value").is_err());
    }

    #[test]
    fn uses_login_shell_for_known_unix_shells() {
        let shell = OsString::from("/bin/zsh");
        assert_eq!(
            shell_script_args(&shell, "echo ok"),
            vec!["-lc".to_string(), "echo ok".to_string()]
        );
        assert_eq!(
            interactive_shell_args(&shell),
            vec!["-l".to_string(), "-i".to_string()]
        );
    }

    #[test]
    fn keeps_fish_for_interactive_only() {
        let shell = OsString::from("/opt/homebrew/bin/fish");
        assert_eq!(
            shell_script_args(&shell, "echo ok"),
            vec!["-c".to_string(), "echo ok".to_string()]
        );
        assert_eq!(
            interactive_shell_args(&shell),
            vec!["-l".to_string(), "-i".to_string()]
        );
    }

    #[test]
    fn uses_plain_sh_for_unknown_script_shells() {
        let original_shell = OsString::from("/opt/custom/shell");
        assert!(!supports_login_script_shell(&original_shell));
        assert_eq!(shell_script_args(&OsString::from("sh"), "echo ok"), {
            vec!["-c".to_string(), "echo ok".to_string()]
        });
    }

    #[test]
    fn quotes_shell_command_args() {
        assert_eq!(
            shell_command_line(
                "pm2",
                &[
                    "start".to_string(),
                    "my app".to_string(),
                    "semi;colon".to_string(),
                    "it's".to_string()
                ]
            ),
            "pm2 start 'my app' 'semi;colon' 'it'\\''s'"
        );
    }

    #[test]
    fn falls_back_to_plain_interactive_args_for_unknown_shells() {
        let shell = OsString::from("/opt/custom/shell");
        assert_eq!(
            shell_script_args(&shell, "echo ok"),
            vec!["-c".to_string(), "echo ok".to_string()]
        );
        assert_eq!(interactive_shell_args(&shell), vec!["-i".to_string()]);
    }
}
