## Context

动机参见 `proposal.md` 的 Why。当前实现将 `ManagedActionRun` 完整生命周期
（`Child`、stdout/stderr pipe、`stop_tx`、`broadcast::Sender`）保存在
`ActionRunManager` 的内存结构里。`runs` 表虽然记录了 run 的元数据，但缺失
PID 与日志路径，无法独立支撑"重启后恢复"。

约束：
- 实时事件 topic 与事件 schema 已稳定，前端订阅不能破坏。
- 跨平台：Unix（Linux/macOS）+ Windows。
- 日志量需要可观测、可限制（已有 `terminal_log_lines` 等配置）。

## Goals / Non-Goals

**Goals:**
- 让运行中的 run 跨 aione-cli 重启可被重新关联与控制。
- 沿用现有 `RunEvent` realtime 协议，前端订阅层零改动。
- `stop` 语义以 OS 信号 + PID 为准，可跨重启调用。

**Non-Goals:**
- 不引入 PTY（方案 C）。
- 不实现跨多个 aione-cli 实例的分布式会话共享。
- 不变更 `ActionRunMeta` 的对外 JSON 字段名（仅新增可空字段，老客户端忽略即可）。

## Decisions

### D1. 进程组隔离 + detached spawn

采用 `Command::pre_exec`（Unix）/ `Command::creation_flags`（Windows）将子
进程放入新进程组/新 job object，并在 spawn 时 `setsid` 风格的清理。

- 备选 A：`nohup &`。命令侧控制力弱，需要 shell 包装，与现有 `render_command`
  的 `shell::supervised_script` 路径有耦合。
- 备选 B：使用第三方 `nix` crate 的 `setsid`。引入新依赖，但语义最清晰。

最终选择 B 的语义、最小依赖实现：用 `unsafe { libc::setsid() }` 包裹在
`pre_exec` 中（已用 `unsafe` 在 `configure_action_process` 等位置），Windows
端走 `Command::creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)`。
不引入 `nix` crate，保持 `Cargo.toml` 干净。

### D2. 日志文件作为唯一真相源

每个 run 启动时分配 `<data_dir>/runs/<run_id>.log`，由 aione 后台任务把
stdout/stderr 拼成带前缀的行写入文件，同时维持一个 `broadcast::Sender` 把
新行推给前端订阅者。

- 文件格式：`stdout\t<line>\n` 或 `stderr\t<line>\n`。
- 现有 `terminal_log_lines` / `terminal_log_bytes_per_line` /
  `terminal_log_bytes_per_run` 限额同样适用于磁盘文件：超出时截断或 rotate。
- 备选：写两个独立文件（`.out` / `.err`）。引入复杂度，收益不明显；
  单文件 + 前缀更便于 tail。

### D3. `ManagedActionRun` 改为"轻量句柄"

`ManagedActionRun` 不再持有 `Child`（`Child` 句柄无法跨进程保留），改为：
- 持有 `pid`、`log_file`、`log_offset`（已消费字节偏移）、`stop_signal_tx`
  （仅用于通知"前端订阅者退订"这类内部协调）。
- 后台 watcher 任务：定期 `kill(pid, 0)` 探活 + 增量 tail 日志文件 + 进程
  退出时（通过 `/proc/<pid>` 或 `waitid` 轮询）落库。

- 备选：让 aione 用 `prctl(PR_SET_PDEATHSIG)` 监听自身死亡再 detach。
  Linux-only，且需要 `unsafe`。

最终采用 watcher 轮询 + 文件 tail 的纯 tokio 实现，跨平台一致。

### D4. `runs` 表 schema 增量

新增两列：`pid INTEGER NULL`、`log_file TEXT NULL`。配套：
- `db.rs` 增加 `update_run_pid(id, pid, log_file)`、
  `get_running_runs_with_pid()`。
- 迁移策略：在 `ensure_indexes` / 启动钩子里做 `ALTER TABLE runs ADD COLUMN`，
  对老库幂等。

- 备选：单独建 `run_handles` 表。增加 join 复杂度；当前单表已够。

### D5. 启动恢复流程

`runtime::serve` 启动 → `ActionRunManager::rehydrate(db)`：
1. 读所有 `state='running'` 的行；
2. 对每行调用 `is_alive(pid)`：
   - 活 → 构造 `ManagedActionRun`，spawn watcher，发送初始 snapshot；
   - 死 → `finish_run(state='abandoned')`、保留日志文件。
3. 这一步替换原 `reconcile_running_runs(grace=0)` 的"全部 abandoned"语义，
   仅在"grace > 0 且未到时间"时沿用旧行为。

### D6. stop 信号路径

Unix：先 `killpg(pid, SIGTERM)`，2 秒后未退出则 `killpg(pid, SIGKILL)`。
Windows：`taskkill /T /F /PID <pid>`，必要时回退 `ChildProcess::kill`。

- 备选：依赖 `tokio::process::Child::kill`。`Child` 句柄已无法跨进程保留，
  故必须走"信号直接打 PID"。

### D7. realtime 协议兼容

`RunEvent` schema 不变；backend 实现从"pipe reader"换成"file tail"。Snapshot
端点在 attach 时先读取日志文件最近 N 行（N 取自 `terminal_log_lines`）作为
初始 `logs` 字段，后续 delta 同协议推送。

## Risks / Trade-offs

- **R1：日志文件无界增长** → 已有 `terminal_log_bytes_per_run` 上限；超限时
  rotate（`run_id>.log` → `run_id>.log.1`）。
- **R2：进程组清理在 Windows 上语义差异大** → `taskkill /T /F` 已在 PM2 路径
  验证；fallback 时记录 warning 日志。
- **R3：watcher 轮询存在毫秒级状态滞后** → 用户体验上"已停止"→"stopped"
  状态切换最多延迟一个轮询周期（默认 250ms）。可接受。
- **R4：日志文件权限与磁盘占用** → 落在 `<data_dir>/runs/` 下，统一由 aione
  数据目录清理策略管理。
- **R5：跨重启 attach 时，前端可能看到"日志回放 + 新行"两段** → snapshot
  只包含最近 N 行 + delta 继续推送新行，前端 append 即可，行为透明。

## Migration Plan

1. 新代码灰度：先用特性开关/配置（`runs.detached=true` 默认）启用。
2. 老库的 `runs` 表自动 `ALTER TABLE` 增加两列，向后兼容。
3. 回滚：关闭特性开关 → 回到旧的"重启即 abandoned"语义；已有日志文件保留
   作为只读历史。
4. 部署顺序：先发新版 aione-cli（双写兼容期），再发前端（前端无需改动）。
