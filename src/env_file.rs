use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;

pub fn load_env_file(
    env_file: Option<&Path>,
    cwd: Option<&Path>,
) -> anyhow::Result<BTreeMap<String, String>> {
    let Some(env_file) = env_file else {
        return Ok(BTreeMap::new());
    };
    let path = resolve_env_file(env_file, cwd)?;
    parse_env_content(
        &fs::read_to_string(&path)
            .with_context(|| format!("reading environment file {}", path.display()))?,
    )
}

pub fn load_env_files<'a>(
    env_files: impl IntoIterator<Item = &'a PathBuf>,
    cwd: Option<&Path>,
) -> anyhow::Result<BTreeMap<String, String>> {
    let mut env = BTreeMap::new();
    for env_file in env_files {
        env.extend(load_env_file(Some(env_file.as_path()), cwd)?);
    }
    Ok(env)
}

fn resolve_env_file(env_file: &Path, cwd: Option<&Path>) -> anyhow::Result<PathBuf> {
    if env_file.is_absolute() {
        return Ok(env_file.to_path_buf());
    }
    if let Some(cwd) = cwd {
        return Ok(cwd.join(env_file));
    }
    Ok(std::env::current_dir()
        .context("resolving current directory for environment file")?
        .join(env_file))
}

pub fn parse_env_content(content: &str) -> anyhow::Result<BTreeMap<String, String>> {
    let mut env = BTreeMap::new();
    for (index, line) in content.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            anyhow::bail!(
                "invalid environment file line {}: expected KEY=value",
                index + 1
            );
        };
        let key = key.trim();
        if key.is_empty() {
            anyhow::bail!("invalid environment file line {}: empty key", index + 1);
        }
        env.insert(key.to_string(), unquote_env_value(value.trim()));
    }
    Ok(env)
}

fn unquote_env_value(value: &str) -> String {
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        if (bytes[0] == b'"' && bytes[value.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[value.len() - 1] == b'\'')
        {
            return value[1..value.len() - 1].to_string();
        }
    }
    value.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_key_value_env_file() {
        let env = parse_env_content("A=1\n# comment\nB = two\nC=\"three\"\n").unwrap();
        assert_eq!(env["A"], "1");
        assert_eq!(env["B"], "two");
        assert_eq!(env["C"], "three");
    }
}
