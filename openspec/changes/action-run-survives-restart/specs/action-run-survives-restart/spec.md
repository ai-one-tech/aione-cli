## Purpose

让 action run 在 aione-cli 服务进程重启后仍然可被观察和控制，浏览器侧无感
续接（继续读取 stdout、停止、重启）。

## ADDED Requirements

### Requirement: Detached child process group

When the system starts an action run, the system MUST spawn the child process in
its own process group that does NOT terminate when the aione-cli service process
exits.

#### Scenario: Service restart does not kill the child
- **WHEN** the aione-cli service process is killed (SIGKILL or graceful shutdown)
  while an action run is `running`
- **THEN** the child process and its descendants continue executing until they
  exit on their own or the system sends a stop signal.

### Requirement: Persistent run metadata

When the system starts an action run, the system MUST persist at least the
following fields so the run can be re-associated after a restart: `run_id`,
`pid`, `log_file` (absolute path), `cwd`, `rendered_command`, `started_at`,
`action_id`.

#### Scenario: Run metadata survives restart
- **WHEN** aione-cli restarts
- **THEN** it can read the persisted row for a `running` run and obtain its
  `pid` and `log_file` without operator intervention.

### Requirement: Log file as source of truth

The system MUST write every line of the child process's stdout and stderr to a
per-run log file under `<data_dir>/runs/<run_id>.log` in chronological order,
prefixing each line with `stdout\t` or `stderr\t` so the merged stream can be
split by readers.

#### Scenario: Append after restart
- **WHEN** aione-cli restarts and reattaches to a still-running run
- **THEN** the tail reader resumes from the last byte offset already consumed
  and continues appending new output to the same file without truncation.

#### Scenario: Existing log file on stale run
- **WHEN** aione-cli restarts and finds a `running` row whose `pid` no longer
  resolves to a live process
- **THEN** the run is marked `abandoned`, the existing log file is preserved
  verbatim, and the snapshot endpoint returns the file contents as historical
  output.

### Requirement: Stop via OS signal

The `stop` action on a `running` run MUST be implemented by sending a process
group termination signal to the persisted `pid` (SIGTERM then SIGKILL on Unix;
`taskkill /T /F` on Windows), NOT by signalling an in-memory channel.

#### Scenario: Stop succeeds after restart
- **WHEN** aione-cli restarts, reattaches to a running run, and the user issues
  `stop`
- **THEN** the OS terminates the child process group, the watcher task observes
  exit, and the run transitions to `stopped` with an exit code.

#### Scenario: Stop is idempotent
- **WHEN** `stop` is called on a run whose child has already exited
- **THEN** the system returns success and the run's status reflects the actual
  terminal state (`exited`, `failed`, or `abandoned`).

### Requirement: Restart-safe reattachment

When aione-cli starts, for every persisted `running` run the system MUST
attempt to reattach by checking `kill(pid, 0)` (or platform equivalent), and:

- if the process is alive → resume tailing the log file, keep status `running`,
  publish a snapshot to the realtime topic;
- if the process is gone → mark the run `abandoned`, preserve the log file.

#### Scenario: Live process reattached
- **WHEN** aione-cli starts and finds a `running` row whose PID is alive
- **THEN** a new tail task begins from the current end-of-file, the run's
  `started_at` and `pid` are unchanged, and subscribers receive a fresh
  snapshot with `status=running`.

#### Scenario: Dead process reaped
- **WHEN** aione-cli starts and finds a `running` row whose PID is gone
- **THEN** the row's state is updated to `abandoned` with `finished_at` set to
  the reconciliation time, and the row is no longer returned by
  `list_running_runs`.

### Requirement: Realtime protocol compatibility

The realtime event format published for an action run (snapshot + delta line
events on topic `runs/<id>`) MUST remain shape-compatible with the existing
frontend subscription API; only the backend source of the events changes.

#### Scenario: Existing WebSocket clients still receive lines
- **WHEN** an existing WebSocket client subscribes to `runs/<id>` for a run
  that was already running before aione-cli restarted
- **THEN** it first receives a snapshot derived from the log file tail, then
  receives subsequent lines as deltas exactly as if no restart had happened.

## REMOVED Requirements

（无）
