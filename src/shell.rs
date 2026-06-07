use tokio::process::Command;

pub fn command(script: &str) -> Command {
    let mut cmd = Command::new(shell_program());
    cmd.args(shell_script_args(script));
    cmd
}

pub fn interactive_command() -> Command {
    let mut cmd = Command::new(shell_program());
    cmd.args(interactive_shell_args());
    cmd
}

pub fn set_env_command(key: &str, value: &str) -> anyhow::Result<String> {
    validate_env_key(key)?;
    if cfg!(windows) {
        Ok(format!("set \"{}={}\"", key, value.replace('"', "\"\"")))
    } else {
        Ok(format!("export {}={}", key, shell_escape(value)))
    }
}

fn shell_program() -> &'static str {
    if cfg!(windows) {
        "cmd.exe"
    } else {
        "sh"
    }
}

fn shell_script_args(script: &str) -> Vec<&str> {
    if cfg!(windows) {
        vec!["/C", script]
    } else {
        vec!["-c", script]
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

fn interactive_shell_args() -> Vec<&'static str> {
    if cfg!(windows) {
        Vec::new()
    } else {
        vec!["-i"]
    }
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
}
