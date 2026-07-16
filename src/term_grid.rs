use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::config::{ActionType, CommandDefinition, ParserDefinition, TermGridLink};

#[derive(Debug, Clone, Serialize)]
pub struct TermGridLinkSummary {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub action_count: usize,
}

#[derive(Debug, Clone, Deserialize)]
struct TermGridConfig {
    #[serde(default)]
    name: String,
    #[serde(default)]
    cells: Vec<TermGridCell>,
}

#[derive(Debug, Clone, Deserialize)]
struct TermGridCell {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    command: Option<TermGridCommand>,
    #[serde(default)]
    cwd: Option<PathBuf>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default, alias = "envFile")]
    env_file: Option<PathBuf>,
    #[serde(default, alias = "envFiles")]
    env_files: Vec<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum TermGridCommand {
    Simple(String),
    Platform(BTreeMap<String, String>),
}

pub fn new_link(path: PathBuf) -> anyhow::Result<TermGridLink> {
    let path = normalize_project_path(path)?;
    ensure_term_grid_project(&path)?;
    Ok(TermGridLink {
        id: Uuid::new_v4().simple().to_string()[..8].to_string(),
        name: project_name(&path),
        path,
    })
}

pub fn summarize_link(link: &TermGridLink) -> TermGridLinkSummary {
    TermGridLinkSummary {
        id: link.id.clone(),
        name: link.name.clone(),
        path: link.path.clone(),
        action_count: actions_for_link(link)
            .map(|actions| actions.len())
            .unwrap_or(0),
    }
}

pub fn actions_for_links(links: &[TermGridLink]) -> Vec<CommandDefinition> {
    links
        .iter()
        .flat_map(|link| actions_for_link(link).unwrap_or_default())
        .collect()
}

pub fn actions_for_link(link: &TermGridLink) -> anyhow::Result<Vec<CommandDefinition>> {
    ensure_term_grid_project(&link.path)?;
    let mut actions = Vec::new();
    for tg_file in tg_files(&link.path)? {
        let file_stem = tg_file
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("tg")
            .to_string();
        let content = fs::read_to_string(&tg_file)
            .with_context(|| format!("reading term-grid config {}", tg_file.display()))?;
        let parsed: TermGridConfig = serde_yaml::from_str(&content)
            .with_context(|| format!("parsing term-grid config {}", tg_file.display()))?;
        let config_name = parsed.name.trim();
        let group = if config_name.is_empty() || config_name == file_stem {
            file_stem.clone()
        } else {
            format!("{} / {}", file_stem, config_name)
        };
        for cell in parsed.cells {
            let Some(cell_command) = &cell.command else {
                continue;
            };
            let Some(command) = command_for_current_platform(cell_command) else {
                continue;
            };
            if command.trim().is_empty() {
                continue;
            }
            let cwd = resolve_cell_cwd(&link.path, cell.cwd.as_deref());
            let env_file = cell.env_file.map(|path| {
                if path.is_absolute() {
                    path
                } else {
                    link.path.join(path)
                }
            });
            let env_files = cell
                .env_files
                .into_iter()
                .map(|path| {
                    if path.is_absolute() {
                        path
                    } else {
                        link.path.join(path)
                    }
                })
                .collect();
            let title = if cell.title.trim().is_empty() {
                cell.id.clone()
            } else {
                cell.title.trim().to_string()
            };
            actions.push(CommandDefinition {
                id: format!(
                    "term-grid:{}:{}:{}",
                    link.id,
                    sanitize_id(&file_stem),
                    sanitize_id(&cell.id)
                ),
                name: title,
                group: group.clone(),
                action_type: ActionType::Shell,
                description: format!("TermGrid {} / {}", link.name, file_stem),
                cwd: Some(cwd),
                env: cell.env,
                env_file,
                env_files,
                command,
                params: BTreeMap::new(),
                parser: ParserDefinition::Raw,
            });
        }
    }
    // Preserve the order cells are declared in the .tg file (grid position order),
    // matching how the TermGrid plugin renders cells by array index. Do not
    // re-sort by group/name — that diverges from the plugin's grid layout order.
    Ok(actions)
}

pub fn find_action(links: &[TermGridLink], id: &str) -> anyhow::Result<Option<CommandDefinition>> {
    if !id.starts_with("term-grid:") {
        return Ok(None);
    }
    for link in links {
        if let Some(action) = actions_for_link(link)?
            .into_iter()
            .find(|action| action.id == id)
        {
            return Ok(Some(action));
        }
    }
    Ok(None)
}

fn command_for_current_platform(command: &TermGridCommand) -> Option<String> {
    match command {
        TermGridCommand::Simple(command) => Some(command.clone()),
        TermGridCommand::Platform(commands) => commands
            .get(platform_key())
            .or_else(|| commands.get("default"))
            .cloned(),
    }
}

fn platform_key() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "win32"
    }
    #[cfg(target_os = "macos")]
    {
        "darwin"
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        "linux"
    }
}

fn normalize_project_path(path: PathBuf) -> anyhow::Result<PathBuf> {
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    };
    Ok(path)
}

fn ensure_term_grid_project(path: &Path) -> anyhow::Result<()> {
    if !path.is_dir() {
        return Err(anyhow!("project path is not a directory"));
    }
    let config_dir = path.join(".term-grid");
    if !config_dir.is_dir() {
        return Err(anyhow!("project does not contain .term-grid directory"));
    }
    if tg_files(path)?.is_empty() {
        return Err(anyhow!(
            "project .term-grid directory does not contain .tg files"
        ));
    }
    Ok(())
}

fn tg_files(project_path: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let config_dir = project_path.join(".term-grid");
    let mut files = Vec::new();
    if !config_dir.is_dir() {
        return Ok(files);
    }
    for entry in fs::read_dir(&config_dir)
        .with_context(|| format!("reading term-grid directory {}", config_dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("tg") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn resolve_cell_cwd(project_path: &Path, cwd: Option<&Path>) -> PathBuf {
    match cwd {
        Some(cwd) if cwd.is_absolute() => cwd.to_path_buf(),
        Some(cwd) => project_path.join(cwd),
        None => project_path.to_path_buf(),
    }
}

fn project_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("TermGrid")
        .to_string()
}

fn sanitize_id(value: &str) -> String {
    let mut out = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>();
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    out.trim_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_term_grid_actions() {
        let dir = tempfile::tempdir().unwrap();
        let tg_dir = dir.path().join(".term-grid");
        fs::create_dir_all(&tg_dir).unwrap();
        fs::write(
            tg_dir.join("dev.tg"),
            r#"
name: Dev
cells:
  - id: server
    title: Server
    command:
      default: npm run dev
      linux: npm run dev:linux
    cwd: .
    env:
      NODE_ENV: development
    envFiles:
      - .env.local
  - id: empty
    title: Empty
"#,
        )
        .unwrap();

        let link = TermGridLink {
            id: "abc".into(),
            name: "demo".into(),
            path: dir.path().to_path_buf(),
        };
        let actions = actions_for_link(&link).unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].group, "dev / Dev");
        assert_eq!(actions[0].cwd, Some(dir.path().join(".")));
        assert_eq!(actions[0].env["NODE_ENV"], "development");
        assert_eq!(actions[0].env_files, vec![dir.path().join(".env.local")]);
    }
}
