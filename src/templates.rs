pub fn default_config_yaml() -> &'static str {
    r#"auth:
  enabled: false
  token:
commands:
  - id: pm2-list
    name: PM2 List
    group: pm2
    description: Show PM2 managed processes as raw output.
    command: pm2 list
    parser:
      type: raw
  - id: codex-help
    name: Codex Help
    group: codex
    description: Show Codex CLI help.
    command: codex --help
    parser:
      type: raw
  - id: claude-help
    name: Claude Help
    group: claude
    description: Show Claude CLI help.
    command: claude --help
    parser:
      type: raw
"#
}
