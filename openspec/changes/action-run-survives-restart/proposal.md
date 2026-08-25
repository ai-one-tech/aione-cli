## Why

当前 `ActionRunManager` 把"运行中的进程"完全放在内存里（`ManagedActionRun` 持
有 `Child` 的 stdout/stderr pipe、`stop_tx`、`broadcast::Sender`）。一旦 aione-cli
服务进程崩溃或被升级重启，浏览器侧的 WebSocket 会断开、内存里的日志缓冲和
控制句柄全部丢失，对应的 run 在 `runs` 表里被 `reconcile_running_runs` 标成
`abandoned`。用户在 UI 上看到的是"已丢失"灰色卡片，按钮失效——即便子进程
本身还活着、stdout 还在持续产生，也无法继续读取或停止。

这次变更让"运行中的 action"具备跨 aione-cli 重启的存活能力：进程脱离 aione
进程组、日志落到磁盘文件、控制走信号；服务重启后通过 PID 探活和文件 tail
把会话重新挂回去，浏览器可以无感地继续订阅输出和执行 stop/restart。

## What Changes

- **新增能力 `action-run-survives-restart`**：让 action run 在 aione-cli 重启后
  仍可被观察和控制（读取尾部输出、停止、重启）。
  - 启动子进程时使用进程组隔离 + 写日志到磁盘文件，子进程不再依赖 aione 的
    stdout pipe 生命周期。
  - 把子进程 PID、日志文件路径、启动参数（cwd/env/rendered_command）等元数据
    持久化到 `runs` 表，使重启后能恢复。
  - 启动时调用 `reconcile_running_runs` 时改为"先 `kill(pid, 0)` 探活再决定状态"：
    进程还活着 → 恢复为 `running` 并重新订阅日志文件；进程已死 → `abandoned`。
  - 实时输出从"消费 stdout pipe"切换为"tail 日志文件"，沿用现有
    `broadcast::Sender<RunEvent>` 协议，因此前端订阅层无需改动。
  - `stop` 走信号（Unix SIGTERM/SIGKILL 进程组；Windows 用 taskkill /T），
    不再依赖内存里的 `stop_tx`。
  - 日志文件按 `<data_dir>/runs/<run_id>.log` 路径组织，配合现有
    `runs.stdout_tail` / `runs.stderr_tail` 持久化策略做尾部回放。
  - `restart` 由前端触发新 run（每次新 UUID），UI 层面通过 action_id 关联，
    本变更不引入额外"跨 run 关联"的逻辑。

- **新增能力 `action-run-lifecycle`**（主 spec，当前不存在）：
  - 明确"运行中的 run 必须在服务重启后保持可观察"的契约。
  - 明确 `stop` / 状态查询的语义基于 OS 信号 + PID，而非内存中的 tokio 句柄。

- **BREAKING（内部）**：`ActionRunMeta` 增加 `pid: Option<i32>` 与
  `log_file: Option<PathBuf>` 字段；旧客户端会忽略未知字段，不破坏既有前端展示，
  但需要在 design 中记录 schema 兼容策略。

## Capabilities

### New Capabilities
- `action-run-survives-restart`: aione-cli 重启后，运行中的 action run 仍能被
  重新关联、继续读取输出并执行 stop / restart。
- `action-run-lifecycle`: 定义 action run 的生命周期、状态机与控制语义，
  作为本变更及其后续演进的基础契约。

### Modified Capabilities
（当前 `openspec/specs/` 目录为空，没有既有 capability 需要修改；本变更不引入
对旧 spec 的修改。）

## Impact

- 受影响代码：
  - `src/action.rs` — `ActionRunManager::run` / `stop` / `snapshot` / 启动逻辑、
    `ManagedActionRun` 结构调整、日志写入策略。
  - `src/db.rs` — `runs` 表新增 `pid` / `log_file` 列；`reconcile_running_runs`
    增加 PID 探活分支；新增 `update_run_pid` / `get_running_runs_with_pid` 等方法。
  - `src/runtime/*` / `src/main.rs` — 启动时调用"恢复运行中会话"的流程。
  - `src/shell.rs` 或新增模块 — 进程组 spawn 封装、信号发送封装。
- 受影响 API：`GET /api/action-runs/:id`、`POST /api/action-runs/:id/stop`、
  `POST /api/action-runs/:id/restart`、实时事件 topic `runs/<id>`。这些接口的
  协议形状不变，只是后端数据来源从内存切换到磁盘 + 进程信号。
- 受影响依赖：可能新增 `nix` crate（Unix 信号与 `kill(pid, 0)` 探测），
  Windows 走 `taskkill /T /F`；如不希望引入新依赖，可用 `libc` 的最小封装
  或 std 的 `Command::kill`。
- 受影响测试：现有 `stops_action_process_group` 测试需要适配新进程组策略；
  需要新增跨重启场景的集成测试（spawn → kill aione 子树 → 重启 → 验证可读可停）。
- 不在范围：方案 C（PTY 续接）、跨 aione-cli 实例共享会话（分布式部署）。
