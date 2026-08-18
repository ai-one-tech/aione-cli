pub fn default_config_yaml() -> &'static str {
    r#"auth:
  enabled: false
  token:
settings:
  terminal_log_lines: 100
  terminal_log_bytes_per_line: 65536
  terminal_log_bytes_per_run: 1048576
  terminal_log_list_lines: 100
  runs_retention_days: 7
commands:
  - id: pm2-list
    name: PM2 List
    group: pm2
    description: Show PM2 managed processes as raw output.
    command: pm2 list
    parser:
      type: raw
  - id: pm2-logs
    name: PM2 Logs
    group: pm2
    description: Show PM2 logs for an app.
    command: pm2 logs {{app}}
    params:
      app:
        type: string
        required: true
        description: PM2 app name or id.
    parser:
      type: raw
  - id: codex-help
    name: Codex Help
    group: codex
    description: Show Codex CLI help.
    command: codex --help
    parser:
      type: raw
  - id: codex-version
    name: Codex Version
    group: codex
    description: Show Codex CLI version.
    command: codex --version
    parser:
      type: raw
  - id: claude-help
    name: Claude Help
    group: claude
    description: Show Claude CLI help.
    command: claude --help
    parser:
      type: raw
  - id: claude-version
    name: Claude Version
    group: claude
    description: Show Claude CLI version.
    command: claude --version
    parser:
      type: raw
"#
}
