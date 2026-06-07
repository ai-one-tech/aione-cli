use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{anyhow, Context};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::config::{AppConfig, CommandDefinition};
use crate::env_file;
use crate::parser;
use crate::shell;

#[derive(Debug, Clone, Deserialize)]
pub struct RunRequest {
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunResponse {
    pub id: String,
    pub command_id: String,
    pub rendered_command: String,
    pub cwd: Option<PathBuf>,
    pub stdout: String,
    pub stderr: String,
    pub status: i32,
    pub parsed: Value,
}

pub fn render_command(
    def: &CommandDefinition,
    params: &BTreeMap<String, String>,
) -> anyhow::Result<String> {
    for (name, param) in &def.params {
        if param.required && !params.contains_key(name) {
            return Err(anyhow!("missing required parameter `{name}`"));
        }
    }

    let re = regex::Regex::new(r"\{\{\s*([A-Za-z_][A-Za-z0-9_-]*)\s*\}\}")?;
    let mut missing = Vec::new();
    let rendered = re.replace_all(&def.command, |caps: &regex::Captures| {
        let key = caps.get(1).unwrap().as_str();
        match params.get(key) {
            Some(value) => shell_escape(value),
            None => {
                missing.push(key.to_string());
                caps.get(0).unwrap().as_str().to_string()
            }
        }
    });
    if !missing.is_empty() {
        missing.sort();
        missing.dedup();
        return Err(anyhow!(
            "missing placeholder values: {}",
            missing.join(", ")
        ));
    }
    Ok(rendered.into_owned())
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

pub async fn run_defined_command(
    config: &AppConfig,
    command_id: &str,
    request: RunRequest,
) -> anyhow::Result<RunResponse> {
    let def = config
        .commands
        .iter()
        .find(|cmd| cmd.id == command_id)
        .ok_or_else(|| anyhow!("unknown command `{command_id}`"))?;
    let rendered_command = render_command(def, &request.params)?;
    let cwd = request.cwd.or_else(|| def.cwd.clone());
    let mut env = env_file::load_env_files(&def.env_files, cwd.as_deref())?;
    env.extend(env_file::load_env_file(
        def.env_file.as_deref(),
        cwd.as_deref(),
    )?);
    env.extend(def.env.clone());
    env.extend(request.env);

    let mut cmd = shell::command(&rendered_command);
    if let Some(cwd) = &cwd {
        cmd.current_dir(cwd);
    }
    for (key, value) in env {
        cmd.env(key, value);
    }
    let output = cmd.output().await.context("running command")?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let status = output.status.code().unwrap_or(-1);
    let parsed = parser::parse_output(&def.parser, &stdout).unwrap_or_else(|err| {
        serde_json::json!({ "type": "parse_error", "message": err.to_string(), "raw": stdout })
    });

    Ok(RunResponse {
        id: Uuid::new_v4().to_string(),
        command_id: def.id.clone(),
        rendered_command,
        cwd,
        stdout,
        stderr,
        status,
        parsed,
    })
}
