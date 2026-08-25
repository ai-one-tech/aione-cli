## 1. 数据层：runs 表新增 pid / log_file 列

- [x] 1.1 在 `src/db.rs` 中实现 `ALTER TABLE runs ADD COLUMN pid INTEGER NULL`
      与 `ADD COLUMN log_file TEXT NULL`，启动时幂等执行（参考
      `ensure_indexes` 现有迁移写法）。
- [x] 1.2 新增 `update_run_pid(id, pid, log_file)` 方法与
      `get_running_runs_with_pid()` 方法，写单元测试覆盖空表、有 running 行、
      pid 为 NULL 几种情况。
- [x] 1.3 修改 `reconcile_running_runs`：当 `pid IS NOT NULL` 时改为基于
      `is_alive(pid)` 判定状态；保留原 `grace > 0` 行为作为兜底。

## 2. 进程层：detached 进程组 + 日志文件

- [x] 2.1 新建 `src/process.rs` 提供 `make_detached(&mut Command)`：
      Unix 用 `pre_exec` 中 `unsafe { libc::setsid() }`（同时移除
      `PR_SET_PDEATHSIG`）；Windows 用 `creation_flags(DETACHED_PROCESS |
      CREATE_NEW_PROCESS_GROUP)`。PID 由调用方从 `child.id()` 取。
- [x] 2.2 在 `CommandDefinition::to_command` / `run` 路径里替换原有 spawn，
      让 child stdout/stderr 通过 aione 后台任务写入
      `<data_dir>/runs/<run_id>.log`，写入格式
      `stdout\t<line>\n` / `stderr\t<line>\n`。
- [x] 2.3 实现 `log_writer` 任务：消费 stdout/stderr reader，写入文件；同时
      把每行通过 `broadcast::Sender<RunEvent>` 推给订阅者；处理 rotate
      （达到 `terminal_log_bytes_per_run` 上限）。

## 3. ActionRunManager：轻量句柄 + 跨重启状态

- [x] 3.1 重构 `ManagedActionRun`：移除 `Child` 字段，新增 `pid: i32`、
      `log_file: PathBuf`、`log_offset: AtomicU64`、`stop_signal_tx`（仅内部）。
- [x] 3.2 在 `ActionRunManager::run` 中：
      - 调用 `spawn_detached` 获取 pid；
      - 立即 `db.update_run_pid(id, pid, log_file)`；
      - 启动 `log_writer` 任务 + `process_watcher` 任务；
      - 返回 snapshot。
- [x] 3.3 新增 `ActionRunManager::rehydrate(db)`：启动时遍历
      `get_running_runs_with_pid()`，逐个调用 `is_alive(pid)` 并据此
      决定 attach / abandon，参考 `design.md` §D5。
- [x] 3.4 在 `src/main.rs` 的 `serve` 启动路径里调用 `rehydrate`，并把
      `reconcile_running_runs` 的兜底调用移到这里（grace 仍由配置控制）。

## 4. stop / restart 控制路径

- [x] 4.1 实现 `stop_run(pid)`：Unix `killpg(pid, SIGTERM)`，2 秒未退出
      `killpg(pid, SIGKILL)`；Windows `taskkill /T /F /PID <pid>`。封装在
      新的 `src/process.rs` 模块里。
- [x] 4.2 改造 `ActionRunManager::stop`：移除对 `stop_tx` 的依赖，按 pid 走
      信号；状态变更等待 watcher 任务观察到退出后再写入。
- [x] 4.3 现有 `stops_action_process_group` 测试更新为：spawn 后 kill aione
      "假重启"（drop manager、新建 manager、rehydrate），再 stop，验证最终
      状态为 `stopped`。
- [x] 4.4 新增 `restart_run` 集成测试：spawn → drop manager → 新 manager
      rehydrate → stop → 验证进程被信号杀掉；再 spawn 同 action 验证
      "single active run per action" 仍然成立。

## 5. Snapshot / realtime 协议兼容

- [x] 5.1 `ActionRunSnapshot::snapshot` 在 attach 分支读取日志文件最近 N 行
      （N 来自 `terminal_log_lines`），回填 `logs` 字段。
- [x] 5.2 验证前端 `useRealtimeTopic('runs/<id>', ...)` 在 attach 之后能正确
      收到 snapshot + delta；写一个 mock 后端的端到端测试覆盖 attach 场景。
- [x] 5.3 `ActionRunMeta` 新增 `pid: Option<i32>` 与
      `log_file: Option<PathBuf>` 字段，`#[serde(skip_serializing_if = ...)]`；
      单元测试覆盖序列化输出包含新字段且老字段不变。

## 6. 配置 / 文档

- [x] 6.1 在 `src/config.rs` 增加 `runs.detached: bool`（默认 `true`）开关，
      关闭时回到旧的"全部 abandoned"语义，便于回滚。
- [x] 6.2 在 `docs/agents/` 或 `README.md` 增加一节说明新的存活语义与
      `<data_dir>/runs/` 日志路径、轮询间隔、rotate 策略。
- [x] 6.3 更新 `openspec/specs/action-run-survives-restart/spec.md` 与
      `action-run-lifecycle/spec.md` 在归档时落地到 `openspec/specs/` 主
      spec 目录（这一步由 `openspec-archive-change` 完成，不在手工任务里）。

## 7. 验证

- [x] 7.1 `cargo check` / `cargo clippy` / `cargo fmt --check`。

### 修复（实施期间发现）

- [x] F1 `process::make_detached` 不能同时调 `tokio::Command::process_group(0)`
      与 `pre_exec(setsid)`：fork 后子进程被 `setpgid(0,0)` 设为进程组
      leader，再 `setsid()` 会返回 `EPERM` (`Operation not permitted`)。
      修复：仅在 `pre_exec` 里调 `setsid()`，去掉 `process_group(0)`；
      `setsid()` 同时建立新会话与新进程组，覆盖原 `process_group(0)` 语义。
      验证：`POST /api/term-grid/actions/.../run` 返回 200 + 含 `pid` 与
      `log_file` 的 snapshot，日志写入 `<home>/runs/<run_id>.log`。
- [x] 7.2 `cargo test`（含现有 action / term_grid / db 测试）。
- [x] 7.3 手动验证：TermGrid 启动 `cargo run` 的长跑命令，触发 `kill -9`
      当前 aione 进程，再启动新的 aione，浏览器不刷新页面的情况下应能继续
      看到输出并执行 stop。
