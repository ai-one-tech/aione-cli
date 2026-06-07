# aione-cli

Aione CLI is a local-first CLI/session management service. The executable intentionally keeps its own command surface small: it starts a local API + Web UI service and accepts only basic runtime parameters such as bind address, port, config path, and database path.

## What it manages

- Persistent shell sessions that can be created, destroyed, sent additional commands, assigned working directories, and updated with environment variables.
- One-shot configured command execution for any CLI or script that can be represented as a shell command.
- Simple `{{placeholder}}` command parameters.
- Raw command output storage plus optional JSON-oriented parsing.
- Local command definitions in `~/.aione-cli/config.yaml`.
- Local history/session metadata in SQLite at `~/.aione-cli/aione.sqlite`.
- A React + Tailwind + TanStack Query Web UI served by the Rust service.

## Run

```bash
cargo run -- serve --host 127.0.0.1 --port 37891
```

Then open <http://127.0.0.1:37891>.

## Web development

The Vite dev server calls the API directly instead of proxying `/api` requests. By default it uses `http://127.0.0.1:37891`.

```bash
cd web
npm run dev
```

Override the API origin when needed:

```bash
VITE_API_BASE_URL=http://127.0.0.1:37891 npm run dev
```

## Local service mode

Install and manage Aione CLI as a per-user autostart service:

```bash
aione-cli install --host 127.0.0.1 --port 37891
aione-cli start
aione-cli status
aione-cli env sync
aione-cli restart
aione-cli stop
aione-cli uninstall
```

`install` stores the selected `serve` parameters and enables autostart for the current user. Optional `--config` and `--database` paths are also supported.

`install` also writes the current `PATH` and optional `PM2_HOME` into `~/.aione-cli/service.env`. The service loads this file on startup so PM2 and configured actions can find tools installed through nvm, npm, or other user-level toolchains. When your shell `PATH` changes later, run:

```bash
aione-cli env sync
aione-cli restart
```

Platform service backends:

- Linux: user-level systemd unit at `~/.config/systemd/user/aione-cli.service`, enabled with `systemctl --user enable`.
- macOS: LaunchAgent at `~/Library/LaunchAgents/com.aione-cli.plist`, loaded with `launchctl`.
- Windows: current-user Scheduled Task named `Aione CLI`, triggered on logon with `schtasks.exe`.

Show resolved local paths:

```bash
cargo run -- paths
```

## Default config

On first start, `aione-cli` creates `~/.aione-cli/config.yaml` with starter templates for:

- `pm2`
- `codex`
- `claude`

Example command definition:

```yaml
commands:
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
```

## API overview

- `GET /api/health`
- `GET /api/commands?group=pm2`
- `GET /api/commands/groups`
- `GET /api/commands/{id}`
- `POST /api/commands/{id}/run`
- `GET /api/runs?command_id=pm2-logs&limit=50`
- `GET /api/sessions`
- `POST /api/sessions`
- `POST /api/sessions/{id}/send`
- `POST /api/sessions/{id}/env`
- `GET /api/sessions/{id}/events` for Server-Sent Events stream output
- `DELETE /api/sessions/{id}`

## Parser types

The parser always returns JSON to API clients. First-version parser definitions include:

- `raw`: `{ "type": "raw", "text": "..." }`
- `json`: parses stdout directly as JSON
- `lines`: `{ "type": "lines", "items": [...] }`
- `regex`: uses named capture groups and returns JSON rows
- `table`: best-effort table rows from whitespace or pipe-delimited output
