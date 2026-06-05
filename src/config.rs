use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context};
use serde::{Deserialize, Serialize};

use crate::templates;

#[derive(Debug, Clone)]
pub struct Paths {
    pub home: PathBuf,
    pub config: PathBuf,
    pub database: PathBuf,
}

impl Paths {
    pub fn resolve(config: Option<PathBuf>, database: Option<PathBuf>) -> anyhow::Result<Self> {
        let home = dirs::home_dir()
            .ok_or_else(|| anyhow!("cannot resolve home directory"))?
            .join(".aione-cli");
        Ok(Self {
            config: config.unwrap_or_else(|| home.join("config.yaml")),
            database: database.unwrap_or_else(|| home.join("aione.sqlite")),
            home,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub commands: Vec<CommandDefinition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandDefinition {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub command: String,
    #[serde(default)]
    pub params: BTreeMap<String, ParamDefinition>,
    #[serde(default)]
    pub parser: ParserDefinition,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParamDefinition {
    #[serde(default = "default_param_type")]
    pub r#type: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub description: String,
}

fn default_param_type() -> String {
    "string".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ParserDefinition {
    Raw,
    Json,
    Lines,
    Regex { pattern: String },
    Table,
}

impl Default for ParserDefinition {
    fn default() -> Self {
        Self::Raw
    }
}

pub fn ensure_home_layout(config_override: Option<&Path>) -> anyhow::Result<()> {
    let paths = Paths::resolve(config_override.map(Path::to_path_buf), None)?;
    fs::create_dir_all(&paths.home).context("creating aione home directory")?;
    if !paths.config.exists() {
        fs::write(&paths.config, templates::default_config_yaml())
            .with_context(|| format!("writing default config to {}", paths.config.display()))?;
    }
    Ok(())
}

pub fn load_config(config: Option<PathBuf>) -> anyhow::Result<(Paths, AppConfig)> {
    let paths = Paths::resolve(config, None)?;
    ensure_home_layout(Some(&paths.config))?;
    let content = fs::read_to_string(&paths.config)
        .with_context(|| format!("reading config {}", paths.config.display()))?;
    let parsed: AppConfig = serde_yaml::from_str(&content)
        .with_context(|| format!("parsing config {}", paths.config.display()))?;
    Ok((paths, parsed))
}
