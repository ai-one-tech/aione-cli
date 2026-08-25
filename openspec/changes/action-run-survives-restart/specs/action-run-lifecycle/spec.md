## Purpose

明确 action run 的生命周期、状态枚举、控制语义与持久化契约，作为相关能力
（包括 `action-run-survives-restart`）的共同基础。

## ADDED Requirements

### Requirement: Run status state machine

The system SHALL expose a run's status as one of: `not_run`, `running`,
`exited`, `failed`, `stopped`, `abandoned`. Transitions MUST follow:

- `not_run → running` on start;
- `running → exited` (exit code 0) or `running → failed` (non-zero);
- `running → stopped` when the user issues stop and the process exits in
  response;
- `running → abandoned` when the service loses ownership of the process
  (e.g. hard restart with the PID gone) without ever observing a clean exit.

Terminal states (`exited`, `failed`, `stopped`, `abandoned`) MUST NOT transition
to any other state.

#### Scenario: Normal lifecycle
- **WHEN** a run starts, executes to completion with exit code 0
- **THEN** its terminal state is `exited`.

#### Scenario: Stopped run is terminal
- **WHEN** a user stops a run and the process subsequently exits
- **THEN** the run's state is `stopped` and remains so across restarts.

### Requirement: Persisted run history

The system MUST persist every run's start, every observed terminal state, and
enough metadata (`pid`, `log_file`, `cwd`, `rendered_command`, `action_id`,
`started_at`, `finished_at`, `exit_code`) to reconstruct the snapshot endpoint
after a restart.

#### Scenario: Restart preserves history
- **WHEN** aione-cli restarts
- **THEN** every prior run, including terminal ones, is still returned by the
  list / snapshot endpoints with its correct status and metadata.

### Requirement: Single active run per action

At any instant there SHALL be at most one `running` run per `action_id`. A
second `start` for the same `action_id` while one is `running` MUST return the
existing run's snapshot, not start a new process.

#### Scenario: Repeated start is idempotent
- **WHEN** the user starts the same action twice while the first run is
  still `running`
- **THEN** the second call returns the existing run's snapshot with no new
  process spawned.

### Requirement: Stop is a request, not a guarantee

`stop` is a request to terminate the child process group. The system MUST
report the run as `stopped` only after observing the process exit; while the
signal has been sent but the process is still alive, the status remains
`running`.

#### Scenario: Pending stop
- **WHEN** `stop` is called but the child ignores SIGTERM and remains alive
- **THEN** the run's status stays `running` until the watchdog escalates to
  SIGKILL or the process exits, after which it becomes `stopped`.

### Requirement: Abandoned is non-error

A run in state `abandoned` indicates the service lost ownership of the child.
The system MUST treat `abandoned` as terminal and as informational only: it is
not an error condition, and no automatic retry is performed.

#### Scenario: Abandoned run is terminal
- **WHEN** a run is marked `abandoned`
- **THEN** no further state transitions occur, and `start` for the same
  `action_id` creates a fresh new run.

## REMOVED Requirements

（无）
