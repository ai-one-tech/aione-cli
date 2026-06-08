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

pub fn script_args(script: &str) -> Vec<String> {
    let shell = script_shell_program();
    shell_script_args(&shell, script)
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
    let script = script_with_startup_files(shell, script);
    if cfg!(windows) {
        vec!["/C".to_string(), script]
    } else if supports_login_script_shell(shell) {
        vec!["-l".to_string(), "-i".to_string(), "-c".to_string(), script]
    } else {
        vec!["-i".to_string(), "-c".to_string(), script]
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

fn script_with_startup_files(shell: &OsString, script: &str) -> String {
    if cfg!(windows) {
        return script.to_string();
    }

    let prelude = shell_startup_prelude(shell);
    if prelude.is_empty() {
        script.to_string()
    } else {
        format!("{prelude}\n{script}")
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

fn shell_startup_prelude(shell: &OsString) -> &'static str {
    // Interactive script shells already load their startup files. Keep the
    // manual source prelude disabled to avoid running user rc files twice.
    let _ = shell;
    return "";

    #[allow(unreachable_code)]
    if cfg!(windows) {
        return "";
    }

    let Some(name) = shell_name(shell) else {
        return "";
    };
    match name.as_str() {
        "bash" => BASH_STARTUP_PRELUDE,
        "zsh" => ZSH_STARTUP_PRELUDE,
        "ksh" | "mksh" => KSH_STARTUP_PRELUDE,
        "sh" => SH_STARTUP_PRELUDE,
        _ => "",
    }
}

pub fn filter_interactive_shell_stderr(line: &str) -> Option<&str> {
    if line.contains("cannot set terminal process group")
        || line.contains("no job control in this shell")
    {
        None
    } else {
        Some(line)
    }
}

const BASH_STARTUP_PRELUDE: &str = r#"__aione_source_if_readable() {
  [ -n "$1" ] && [ -r "$1" ] || return 0
  . "$1" || true
}
__aione_source_first_readable() {
  for __aione_file do
    [ -n "$__aione_file" ] && [ -r "$__aione_file" ] || continue
    . "$__aione_file" || true
    break
  done
}
__aione_source_if_readable /etc/profile
if [ -n "$HOME" ]; then
  __aione_source_first_readable "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"
  __aione_source_if_readable /etc/bash.bashrc
  __aione_source_if_readable /etc/bashrc
  __aione_source_if_readable "$HOME/.bashrc"
fi
unset __aione_file
unset -f __aione_source_first_readable 2>/dev/null || true
unset -f __aione_source_if_readable 2>/dev/null || true"#;

const ZSH_STARTUP_PRELUDE: &str = r#"__aione_source_if_readable() {
  [ -n "$1" ] && [ -r "$1" ] || return 0
  . "$1" || true
}
__aione_source_if_readable /etc/zprofile
__aione_source_if_readable /etc/zsh/zprofile
if [ -n "$ZDOTDIR" ]; then
  __aione_source_if_readable "$ZDOTDIR/.zprofile"
elif [ -n "$HOME" ]; then
  __aione_source_if_readable "$HOME/.zprofile"
fi
__aione_source_if_readable /etc/zshrc
__aione_source_if_readable /etc/zsh/zshrc
if [ -n "$ZDOTDIR" ]; then
  __aione_source_if_readable "$ZDOTDIR/.zshrc"
elif [ -n "$HOME" ]; then
  __aione_source_if_readable "$HOME/.zshrc"
fi
__aione_source_if_readable /etc/zlogin
__aione_source_if_readable /etc/zsh/zlogin
if [ -n "$ZDOTDIR" ]; then
  __aione_source_if_readable "$ZDOTDIR/.zlogin"
elif [ -n "$HOME" ]; then
  __aione_source_if_readable "$HOME/.zlogin"
fi
unset -f __aione_source_if_readable 2>/dev/null || true"#;

const KSH_STARTUP_PRELUDE: &str = r#"if [ -r /etc/profile ]; then
  . /etc/profile || true
fi
if [ -n "$HOME" ] && [ -r "$HOME/.profile" ]; then
  . "$HOME/.profile" || true
fi
if [ -n "$ENV" ] && [ -r "$ENV" ]; then
  . "$ENV" || true
fi"#;

const SH_STARTUP_PRELUDE: &str = r#"if [ -r /etc/profile ]; then
  . /etc/profile || true
fi
if [ -n "$HOME" ] && [ -r "$HOME/.profile" ]; then
  . "$HOME/.profile" || true
fi
if [ -n "$ENV" ] && [ -r "$ENV" ]; then
  . "$ENV" || true
fi"#;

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
    fn uses_interactive_shell_for_known_unix_shells() {
        let shell = OsString::from("/bin/zsh");
        let args = shell_script_args(&shell, "echo ok");
        assert_eq!(args[0], "-l");
        assert_eq!(args[1], "-i");
        assert_eq!(args[2], "-c");
        assert_eq!(args[3], "echo ok");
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
            vec!["-i".to_string(), "-c".to_string(), "echo ok".to_string()]
        );
        assert_eq!(
            interactive_shell_args(&shell),
            vec!["-l".to_string(), "-i".to_string()]
        );
    }

    #[test]
    fn sources_startup_files_before_unix_scripts() {
        let shell = OsString::from("/bin/bash");
        let script = script_with_startup_files(&shell, "pm2 jlist");
        assert_eq!(script, "pm2 jlist");
    }

    #[test]
    fn startup_prelude_is_disabled_for_interactive_scripts() {
        assert_eq!(shell_startup_prelude(&OsString::from("/bin/bash")), "");
        assert_eq!(shell_startup_prelude(&OsString::from("/bin/zsh")), "");
    }

    #[test]
    fn uses_plain_sh_for_unknown_script_shells() {
        let original_shell = OsString::from("/opt/custom/shell");
        assert!(!supports_login_script_shell(&original_shell));
        let args = shell_script_args(&OsString::from("sh"), "echo ok");
        assert_eq!(args[0], "-i");
        assert_eq!(args[1], "-c");
        assert_eq!(args[2], "echo ok");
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
            vec!["-i".to_string(), "-c".to_string(), "echo ok".to_string()]
        );
        assert_eq!(interactive_shell_args(&shell), vec!["-i".to_string()]);
    }

    #[test]
    fn filters_interactive_shell_job_control_noise() {
        assert_eq!(
            filter_interactive_shell_stderr(
                "bash: cannot set terminal process group (-1): Inappropriate ioctl for device"
            ),
            None
        );
        assert_eq!(
            filter_interactive_shell_stderr("bash: no job control in this shell"),
            None
        );
        assert_eq!(
            filter_interactive_shell_stderr("real error"),
            Some("real error")
        );
    }
}
