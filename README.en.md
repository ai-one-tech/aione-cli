# Aione CLI Product Guide and User Manual

[中文](README.md) | English

Aione CLI is a local-first CLI session and task management service. It starts a local API and Web Control Center through a Rust backend, allowing users to manage reusable shell actions, PM2 processes, live logs, execution history, and local service state from a browser.

## Use Cases

- Start, stop, and restart scripts or services frequently in a local development environment.
- Turn common commands into reusable action templates.
- Manage Node.js apps, frontend development servers, background scripts, or other long-running processes with PM2.
- Inspect command logs, execution history, and latest run status.
- Use the same control console in light or dark mode.

## Core Features

### Actions Management

Actions define reusable shell commands. Each action can include a name, group, working directory, environment variables, environment file, and shell command.

Key capabilities:

- Create, edit, and delete actions.
- Filter actions by group and run status.
- Search by name, command, working directory, and environment variables.
- Run, restart, and stop actions.
- View the latest 500 log lines.
- Clear logs, scroll to bottom, and expand the log window.
- View execution history.

#### Actions List

Light theme:

![light-actions.png](docs/images/light-actions.png)

Dark theme:

![dark-action-list.png](docs/images/dark-action-list.png)

#### Add Action

Light theme:

![light-action-add.png](docs/images/light-action-add.png)

Dark theme:

![dark-actino-add.png](docs/images/dark-actino-add.png)

Note: `dark-actino-add.png` is referenced exactly as currently named.

### PM2 Process Management

The PM2 page lists and controls PM2-managed processes. Users can add PM2 tasks and operate existing processes with start, stop, restart, reload, delete, save state, and log cleanup actions.

Key capabilities:

- View PM2 process name, ID, namespace, status, CPU, memory, restart count, uptime, working directory, script, and interpreter.
- Filter by namespace and process status.
- Search process metadata with the global search box.
- Start, stop, restart, and reload processes.
- Delete PM2 processes.
- View the latest 500 PM2 log lines.
- Clear logs for one process or all PM2 processes.
- Save the current PM2 process state.

#### PM2 List

Light theme:

![light-pm2-list.png](docs/images/light-pm2-list.png)

Dark theme:

![dark-pm2-list.png](docs/images/dark-pm2-list.png)

#### Add PM2 Task

Light theme:

![light-pm2-add.png](docs/images/light-pm2-add.png)

Dark theme:

![dark-pm2-add.png](docs/images/dark-pm2-add.png)

### Global Search and Filters

The top search box can search names, commands, working directories, environment variables, and related metadata in Actions and PM2. The Actions page supports group and run status filters; the PM2 page supports namespace and process status filters.

### Theme Switching

The console supports light and dark themes. The selected theme is saved in browser local storage and restored automatically on the next visit.

### Authentication

If backend authentication is enabled, users must enter an auth token on the login page before accessing the console. After a successful sign-in, the page loads Actions, PM2 data, run records, and other available resources.

Pass `--auth-token` to the `serve` or `install` command to enable authentication. The option supports three forms:

- `--auth-token <token>`: use the provided token.
- `--auth-token`: generate a random token automatically and print the Web UI login URL plus API authentication format.
- `AIONE_AUTH_TOKEN=<token>`: set the token through an environment variable.

When authentication is enabled, users can sign in through the Web UI login page or open the printed `/?token=<token>` URL. API clients can authenticate with `Authorization: Bearer <token>` or `x-api-key: <token>`.

### TermGrid Project Linking

The console can link TermGrid projects. After linking, each project appears as an independent tab where users can run exposed actions, inspect logs, and review history. TermGrid actions are currently shown in read-only mode and are mainly used for running and monitoring.

Project reference: [TermGrid](https://github.com/ai-one-tech/term-grid)

### MCP Interface

The console includes a minimal MCP (Model Context Protocol) JSON-RPC 2.0 server so AI agents can discover and call action, pm2, and term-grid grid capabilities remotely through a standard protocol, without needing to know the shape of the REST API.

- **Endpoint**: `POST /mcp`, **public endpoint, no authentication required**. MCP is a remote control protocol aimed at local AI agent integrations, and is intentionally open (same tier as `/api/probe/ingest`); any client that can reach the endpoint can call it directly, no `Authorization` / `x-api-key` / cookie / `?token=` needed.
- **Protocol methods**: `initialize`, `ping`, `tools/list`, `tools/call`. Tool-level failures (missing required parameters, unknown ids, etc.) are returned as successful responses with `isError: true`, not as JSON-RPC protocol errors; only malformed requests or unknown methods return a standard JSON-RPC error object.
- **Available tools (17)**:
  - Action: `action_list`, `action_create`, `action_run`, `action_run_list`, `action_run_stop`, `action_run_restart`
  - PM2: `pm2_list`, `pm2_create`, `pm2_start`, `pm2_stop`, `pm2_restart`
  - TermGrid: `term_grid_list_links`, `term_grid_list_grids`, `term_grid_run_grid`
  - Coding Tools (external module name; underlying HTTP paths keep the historical `probe` naming and tool ids retain the `probe_*` prefix for API consistency): `probe_event_query`, `probe_app_list`, `probe_session_list`
- TermGrid grids have no dedicated stop/restart tools: a grid is resolved into a regular action under the hood and started through the same executor, so the run id returned by `term_grid_run_grid` can be passed directly to `action_run_stop` / `action_run_restart` to stop or restart it.

### AI Debug Coding Tools

The console includes a generic **Coding Tools** (external module name; the underlying HTTP interface keeps the historical `probe` naming, so all paths remain `/api/probe/*`) ingestion and query capability so AI agents can push debug logs to aione-cli in real time while debugging, then look them up quickly through MCP or the web console. The data model uses a unified `type` field to distinguish event kinds; today only `type=log` is produced (future stages will add `network`/`storage`/`env` browser Coding Tools events on the same endpoint, with no protocol changes required for clients).

- **Ingestion endpoints**: `POST /api/probe/ingest` (single event) and `POST /api/probe/ingest/batch` (array), both **unauthenticated** so debugging scripts without a token can call them directly.
- **Required fields**: `app_id` (a free-form app/project identifier), `session_id` (a debug session id the client generates itself, e.g. a uuid, to distinguish separate debugging sessions for the same app), and `message` (required when `type=log`).
- **Optional fields**: `level` (e.g. `info`/`warn`/`error`/`debug`), `location` (e.g. `file.ts:42`), `payload` (arbitrary JSON context data).

Example:

```bash
curl -X POST http://127.0.0.1:37891/api/probe/ingest \
  -H "Content-Type: application/json" \
  -d '{
    "app_id": "my-project",
    "session_id": "debug-8f3c",
    "level": "info",
    "message": "checkout handler received empty cart",
    "location": "src/checkout.ts:88",
    "payload": { "cartId": "c_123" }
  }'
```

- **Querying**:
  - MCP (public, no authentication): `probe_event_query` (filter by `app_id`/`session_id`/`type`/`level`/`since`/`until`/keyword `q`), `probe_app_list`, `probe_session_list`. Tool descriptions use the "Coding Tools" wording, not "probe".
  - REST (authenticated, same as the rest of `/api/*`): `GET /api/probe/events`, `GET /api/probe/events/:id`, `GET /api/probe/apps`, `GET /api/probe/sessions`. Realtime push goes through the unified WebSocket endpoint `/api/realtime` (subscribe to topic `probe_events`), see the API overview below.
  - The "Coding Tools" tab in the web console offers a filterable (app/session/level) list view with event detail.
- **Retention**: Coding Tools events are cleaned up automatically after a configurable number of days (default 14), adjustable from the web console's Settings dialog (`settings.probe_retention_days` in the config file).

## Quick Start

### Start the Local Service

Run from the project root:

```bash
cargo run -- serve --host 127.0.0.1 --port 37891
```

Enable authentication:

```bash
cargo run -- serve --host 127.0.0.1 --port 37891 --auth-token your-token
```

If `--auth-token` is passed without a value, Aione CLI generates a random token:

```bash
cargo run -- serve --host 127.0.0.1 --port 37891 --auth-token
```

Then open:

```text
http://127.0.0.1:37891
```

### Frontend Development Mode

To run the Web development server separately:

```bash
cd web
npm run dev
```

By default, the Vite frontend calls:

```text
http://127.0.0.1:37891
```

Override the API origin when needed:

```bash
VITE_API_BASE_URL=http://127.0.0.1:37891 npm run dev
```

### Local Service Mode

Aione CLI can be installed as a per-user autostart service:

```bash
aione-cli install --host 127.0.0.1 --port 37891
aione-cli start
aione-cli status
aione-cli env sync
aione-cli restart
aione-cli stop
aione-cli uninstall
```

Authentication can also be enabled when installing the service:

```bash
aione-cli install --host 127.0.0.1 --port 37891 --auth-token your-token
```

`install` stores the selected `serve` parameters and enables autostart for the current user. Optional `--config` and `--database` paths are also supported.

`install` also writes the current `PATH` and optional `PM2_HOME` into `~/.aione-cli/service.env`. The service loads this file on startup so PM2 and configured actions can find tools installed through nvm, npm, or other user-level toolchains. When your shell `PATH` changes later, run:

```bash
aione-cli env sync
aione-cli restart
```

Platform service backends:

- Linux: user-level systemd unit at `~/.config/systemd/user/aione-cli.service`.
- macOS: LaunchAgent at `~/Library/LaunchAgents/com.aione-cli.plist`.
- Windows: current-user Scheduled Task named `Aione CLI`, triggered on logon.

Show resolved local paths:

```bash
cargo run -- paths
```

## Actions User Guide

### Add an Action

1. Open the `Actions` tab.
2. Click `Add Action`.
3. Fill in the fields:
   - `Name`: display name.
   - `Group`: action group; use the default group if left empty.
   - `Working Directory`: command execution directory, such as `/path/to/project`.
   - `Environment Variables`: one variable per line, such as `KEY=value`.
   - `Environment File`: environment file path, such as `.env.local`.
   - `Operation Type`: currently fixed to `shell`.
   - `Shell Command`: the actual shell command to execute.
   - `Run as user` (POSIX only, optional): pick one of the credentials maintained in the Settings page. When set, the spawned child switches to that OS user before exec; requires `aione serve` to run as root. See `docs/agents/user-credentials.md` for details. Hidden on Windows.
4. Click `Save`.

### Run and Stop

- `Run`: starts a new action run.
- `Restart`: restarts the latest run; if no run exists, it starts a new one.
- `Stop`: stops a running action.

### Logs and History

- The bottom of each card shows the latest 500 log lines.
- The down-arrow button scrolls to the bottom of the logs.
- The eraser button clears the current run logs.
- The expand button opens the log details dialog.
- The history button opens the execution history for that action.

## PM2 User Guide

### Prerequisite

PM2 must be installed before using PM2 features:

```bash
npm install -g pm2
pm2 -v
```

### Add a PM2 Task

1. Open the `PM2` tab.
2. Click `Add PM2 Task`.
3. Fill in the fields:
   - `Name`: PM2 process name.
   - `Namespace`: PM2 namespace; the default namespace is used if left empty.
   - `Working Directory`: command execution directory.
   - `Shell Command`: command started by PM2, such as `npm run dev`.
4. Click `Add`.

### Process Operations

- `Start`: starts an offline process.
- `Stop`: stops an online process.
- `Restart`: restarts the process.
- `Reload`: reloads the process.
- Delete button: deletes the PM2 process.
- `Flush Logs`: clears all PM2 logs.
- `Save`: saves the current PM2 process list state.

### Log Operations

Each PM2 process card shows the latest 500 log lines. Users can scroll to the bottom, clear the current process logs, or expand log details.

## Configuration and Data Storage

On first start, Aione CLI creates the default config file:

```text
~/.aione-cli/config.yaml
```

Local history and session metadata are stored in SQLite:

```text
~/.aione-cli/aione.sqlite
```

The default config includes starter templates for `pm2`, `codex`, and `claude`. Example command definition:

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

## API Overview

Common APIs include:

- `GET /api/health`
- `GET /api/commands`
- `POST /api/commands/{id}/run`
- `GET /api/runs`
- `GET /api/sessions`
- `POST /api/sessions`
- `POST /api/sessions/{id}/send`
- `GET /api/sessions/{id}/events`
- `DELETE /api/sessions/{id}`
- `GET /api/actions`
- `POST /api/actions`
- `PUT /api/actions/{id}`
- `DELETE /api/actions/{id}`
- `GET /api/action-runs`
- `POST /api/action-runs/{id}/stop`
- `POST /api/action-runs/{id}/restart`
- `POST /api/action-runs/{id}/clear-logs`
- `GET /api/pm2/processes`
- `POST /api/pm2/processes`
- `POST /api/pm2/processes/{id}/start`
- `POST /api/pm2/processes/{id}/stop`
- `POST /api/pm2/processes/{id}/restart`
- `POST /api/pm2/processes/{id}/reload`
- `DELETE /api/pm2/processes/{id}`
- `POST /api/pm2/logs/flush`
- `POST /api/pm2/processes/{id}/logs/flush`
- `POST /api/pm2/save`
- `GET /api/term-grid/links`
- `POST /api/term-grid/links`
- `DELETE /api/term-grid/links/{id}`
- `GET /api/term-grid/actions`
- `POST /api/term-grid/actions/{id}/run`
- `POST /api/probe/ingest` — unauthenticated, Coding Tools event ingestion, see [AI Debug Coding Tools](#ai-debug-coding-tools)
- `POST /api/probe/ingest/batch` — unauthenticated, batch probe event ingestion
- `GET /api/probe/events`
- `GET /api/probe/events/{id}`
- `GET /api/probe/apps`
- `GET /api/probe/sessions`
- `GET /api/realtime` — unified WebSocket realtime push endpoint; carries snapshot + delta frames for all topics (`action_runs`, `pm2_processes`, `term_grid_actions`, `runs`, `probe_events`)
- `POST /mcp` — MCP JSON-RPC 2.0 endpoint, see [MCP Interface](#mcp-interface)

## FAQ

### What should I do if the PM2 page is unavailable?

Make sure PM2 is installed and the Aione CLI service process can find `pm2` in `PATH`. If running in service mode, run the following after environment changes:

```bash
aione-cli env sync
aione-cli restart
```

### Why can't I see a newly created or modified process?

The PM2 page refreshes periodically. If the status does not update, check that the backend service is healthy, PM2 is available, the command started successfully, and filters or search terms are not hiding the process.

### How do I troubleshoot failed Actions?

Check the following first:

- Whether `Shell Command` runs directly in a terminal.
- Whether `Working Directory` exists.
- Whether environment variables and environment file paths are correct.
- `stderr` output in the logs.
- Exit status and output in execution history.

## Screenshot Index

The following screenshots are inserted by their current filenames:

- `dark-actino-add.png`
- `dark-action-list.png`
- `dark-pm2-add.png`
- `dark-pm2-list.png`
- `light-action-add.png`
- `light-actions.png`
- `light-pm2-add.png`
- `light-pm2-list.png`
