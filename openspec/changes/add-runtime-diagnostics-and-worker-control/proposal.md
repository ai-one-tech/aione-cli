# 提案：增加运行时诊断端点（历史采样）并内置多 worker 进程控制

## Why

8 月 18 日（commit `849e6c1` “优化性能”）与 8 月 19 日（commit `2242f59` “增加 mcp 端点，优化日志查看”）两次部署后，服务端出现明显的资源压力：

- 现场观测显示进程数膨胀到约 30 个 `/data/aione-cli serve --host 127.0.0.1 --port 37891` 实例；
- 单进程 RES 稳定在 1671 MB，30 个实例合计约 48 GB，超过机器 30 GB 物理内存，必然触发 swap；
- `top -p <pid>` 观察 CPU 在 20%–80% 区间锯齿状跳动，提示有周期性重负载任务在多个 worker 间轮转；
- 之前缺乏任何“运行时内部状态”可视化入口（CPU / 内存 / 任务数 / 定时器 / tokio runtime metrics），定位只能依赖 `top` + `ps` + 日志推断。

同时代码层没有内置 worker 数控制 —— 30 个进程是从外部拉起的（具体启动方式待确认）。这造成两个长期问题：

1. **可移植性差**：换到 systemd / launchd / 直接 `nohup` 启动时，多实例要靠外部工具维持；
2. **配置不可观察**：服务自身不知道“应该跑几个 worker”，没法在启动期自检；
3. **调试困难**：没法在线回答“过去一段时间 CPU 都在干什么 / 内存都分配在哪 / 哪个后台任务最贵”。

本次变更同时引入：

- **内置 `server.workers` 配置项 + 进程级 fork**：在 Rust 进程内根据配置 fork N 个子进程，子进程通过 `SO_REUSEPORT` 共享同一端口，逐步替代外部多实例拉起；
- **三段式 `/api/diagnostics*` 公共诊断端点**：覆盖“当前快照 + 历史采样 + 后台任务详细耗时”，作为后续定位 CPU / 内存问题的常规武器。

**当前状态**：
- 服务以单实例方式启动（Rust 代码内无 fork / cluster），当前以 30 个独立进程运行（外部脚本或历史遗留方式拉起）；
- 没有任何运行时内部状态暴露接口；
- 进程内存 1671 MB 的来源未确认（候选：嵌入式 SKILL.md、`action.rs` 重构后的 in-memory 缓存、`db` 索引缓存）；
- 没法回答“过去 1 小时内存涨到多少”、“哪个后台任务耗时最长”这两类典型问题。

**期望状态**：
- `config.toml` 中 `server.workers = 4`（默认）时，服务启动后**自身** fork 3 个子进程监听同端口（加上父进程共 4 个 worker）；
- 临时设 `server.workers = 1` 即可纯单实例（向后兼容 / 调试用）；
- 任何时候访问三个诊断端点，都能拿到一份可读的运行时数据：
  - `/api/diagnostics`：当前进程 + tokio + 内存映射分布；
  - `/api/diagnostics/history`：过去 1 小时每 5 秒一个采样点的 RSS / CPU / active_tasks 曲线；
  - `/api/diagnostics/background`：每个后台任务（probe / pm2 / term_grid / cleanup / sampler）的 tick 计数、平均耗时、最近 10 次 tick 耗时直方图。
- 未来定位 CPU / 内存问题时，不再依赖 top + ps + 推断。

## What Changes

### 服务端 fork 与 worker 控制

- 新增 `src/server/cluster.rs`：提供基于 `std::process::Command` + `nix::unistd` 的子进程拉起 / 等待 / 信号转发能力。
- 在 `src/main.rs` 的 `serve(...)` 入口新增 cluster 决策：
  - 当 `config.server.workers <= 1` 时维持现状（单实例直接启动 axum）；
  - 当 `config.server.workers > 1` 时 fork N-1 个子进程后由父进程进入 axum 主循环，父进程承担信号接收 / 子进程重启 / 优雅关闭职责。
- 端口监听使用 `SO_REUSEPORT`，每个 worker 独立 `bind` / `accept`，不再依赖任何外部 master / 负载均衡器。
- 在 `src/config.rs` 的 `AppConfig` 中新增嵌套 `ServerConfig { workers: u32, worker_stop_grace_secs: u64 }`，**默认值改为 `workers = 4`**（覆盖当前 30 worker 的现状），并提供 `worker_stop_grace_secs` 默认 10。缺字段时 `#[serde(default)]` 保证向后兼容。
- 在 CLI 增加 `--workers <N>` 参数覆盖 `server.workers`，便于临时验证。

### 三段式诊断 API（全部公开，不需 auth）

#### `/api/diagnostics`（当前快照）

- 新增 `src/api/diagnostics.rs` 模块；
- 数据采集分四块：进程级（`/proc/self/stat` + `/proc/self/status`）、内存分布（`/proc/self/maps` 按 label 聚合前 10）、CPU 采样（两次 `/proc/self/stat` 差值）、tokio runtime metrics；
- 所有 IO 失败（读 `/proc` 失败、Linux-only 字段在 macOS 上不可用）必须**降级**返回，绝不返回 500。

#### `/api/diagnostics/history`（历史采样）

- 新增 `src/runtime/sampler.rs`：独立 tokio task，每 `sample_interval_secs`（默认 5）秒采集一次关键指标；
- 写入 `Arc<RwLock<RingBuffer<Sample>>>`，容量 `history_capacity`（默认 720，覆盖 1 小时）；
- 每个 `Sample` 包含：`ts_unix_ms`、`rss_bytes`、`cpu_usage_percent`、`active_tasks`、`blocking_queue_depth`；
- 端点返回最近 N 个采样点（默认全量），支持 `?since_unix_ms=` 与 `?limit=` 查询参数；
- **目的**：回答"过去 1h 内存涨到多少 / CPU 锯齿有多深"。

#### `/api/diagnostics/background`（后台任务详细）

- 在已有 Heartbeats 基础上扩展 `BackgroundTaskStats { name, tick_count, total_cpu_ms, avg_tick_ms, recent_10_ticks_ms: Vec<u64>, interval_secs, last_tick_unix_ms, last_tick_duration_ms, last_error }`；
- 每个后台任务（cleanup / probe / pm2 / term_grid / sampler）在 tick 末尾调用 `heartbeats.complete_tick(name, started_at)`；
- 端点返回所有任务的 stats 列表，**按 `total_cpu_ms` 倒序**，方便定位"哪个 task 累计消耗 CPU 最多"；
- **目的**：回答"CPU 高峰是哪个 task 引起的 / 哪个 task 耗时变长"。

### 在 `src/api.rs` 的 `router(...)` 中注册

- `GET /api/diagnostics`（当前快照）
- `GET /api/diagnostics/history`（历史采样，可选 `?since_unix_ms=`, `?limit=`）
- `GET /api/diagnostics/background`（后台任务详细）

三条都加入 **公开 Router**（与 `/mcp`、`/api/auth/status` 同级），**不走 `require_auth`**。

### 不做（明确排除）

- 不追踪 tokio::time::sleep / interval 实例数（改造成本高，收益边际；用 `background_heartbeats` + 历史采样已足够定位）；
- 不集成 pprof / 火焰图（避免二进制 +1 MB 与运行时 ~1-3% 开销）；
- 不做前端诊断面板（仅暴露 JSON，curl / 浏览器直读即可）；
- 不改 `Cargo.toml` 依赖（仅使用 Rust 标准库 + 现有 `tokio`、`serde`、`axum`）；
- 不做磁盘持久化历史采样（仅内存 RingBuffer，重启即丢）。

## Impact

### 受影响的规范

- 新增 `openspec/specs/runtime-diagnostics/spec.md`（首次写入该能力的常驻规范）。
- 新增 `openspec/specs/server-workers/spec.md`（首次写入该能力的常驻规范）。
- 本次变更通过两个 `spec-delta.md` 描述上述能力的 ADDED Requirements。

### 受影响的代码

- `src/main.rs`
  - 在 `serve(...)` 顶部新增 cluster 决策分支；
  - 启动 sampler 后台任务；
  - `--workers` CLI 参数解析。
- `src/server/mod.rs`（新增）
  - `pub mod cluster;` 与该模块的导出。
- `src/server/cluster.rs`（新增）
  - fork 逻辑、信号转发、SIGTERM 优雅关闭。
- `src/config.rs`
  - 新增 `ServerConfig` 结构、`ServerConfig::default()`；
  - `AppConfig` 增加 `pub server: ServerConfig` 字段（带 `#[serde(default)]`）；
  - 新增 `default_workers() -> u32`（**默认 4**）与 `default_worker_stop_grace_secs() -> u64`（默认 10）；
  - 新增 `default_sample_interval_secs() -> u64`（默认 5）与 `default_history_capacity() -> usize`（默认 720）。
- `src/api.rs`
  - 在公开 Router 注册三条 `.route("/api/diagnostics", get(diagnostics::snapshot))`、`.route("/api/diagnostics/history", get(diagnostics::history))`、`.route("/api/diagnostics/background", get(diagnostics::background))`。
- `src/runtime/mod.rs`（新增）
  - `pub mod sampler;` 与该模块的导出。
- `src/runtime/sampler.rs`（新增）
  - 独立 tokio task，按 `sample_interval_secs` 间隔采集关键指标；
  - 维护 `Arc<RwLock<RingBuffer<Sample>>>`。
- `src/api/diagnostics.rs`（新增）
  - handler × 3、`DiagnosticsSnapshot` / `HistorySnapshot` / `BackgroundSnapshot` 三个结构；
  - 四个数据采集函数（process / memory / cpu / tokio）；
  - 启动时构造 sampler 并暴露 `Arc<RwLock<RingBuffer<Sample>>>`。
- `src/api/diagnostics.rs` 内嵌 `Heartbeats`（升级）
  - 从仅记录 last_tick_unix_ms 升级为记录 tick_count / total_cpu_ms / avg_tick_ms / recent_10_ticks_ms。
- `src/probe.rs` / `src/pm2.rs` / `src/term_grid.rs` / `src/main.rs`（cleanup loop） / `src/runtime/sampler.rs`（自身）
  - 在每次 tick 末尾改为：
    ```
    let started = Instant::now();
    // ... 原有逻辑 ...
    heartbeats.complete_tick(name, started);
    ```
  - **零业务逻辑侵入**，只包一层 `Instant::now()`。

### 用户影响

- **默认行为变化**（重要）：缺省 `server.workers = 4`，现有外部多实例配置与本次变更冲突，**用户在合并本次变更后需要 `aione-cli install` 重新生成 systemd unit 文件，再 `aione-cli start`，由新版 systemd unit 拉起主进程 + 主进程内置 fork 子 worker aione-cli**，否则会出现"外部拉起 N 个 + 每个进程内部 fork 3 个 = N×4 个进程"的事故。归档变更的 changelog 必须显眼提示这一迁移步骤。
- 三个 `GET /api/diagnostics*` 端点无需认证，浏览器 / curl 即可访问；非 Linux 平台返回子集字段，绝不 500。
- 配置项 `server.workers = 1` 仍可用于调试单实例场景。

### API 变更

- **新增**：`GET /api/diagnostics`、`GET /api/diagnostics/history`、`GET /api/diagnostics/background`（均公开，无需 auth）。
- **破坏性变更**：无。
- **CLI 变更**：新增 `--workers <N>` 全局参数，仅影响 `serve` 子命令。

### 需要迁移

- [ ] 数据库迁移：无
- [ ] API 版本提升：无
- [ ] **用户沟通**：归档变更前必须写一段显眼 changelog：
  1. 现有外部多实例拉起不再需要；
  2. 直接用 `aione-cli install` + `aione-cli start` 即可，新的 systemd unit 会让主进程内置 fork 出 3 个子 worker；
  3. 旧 PM2 cluster / 外部脚本配置必须清理。
- [ ] 文档更新：建议在 README 中补一段"如何用 server.workers 替代外部多实例拉起"。

## 时间线评估

**中等**（约 3-4 个工作日）

- 阶段 1（config + CLI 参数）：0.5 天
- 阶段 2（cluster fork + SO_REUSEPORT）：1 天
- 阶段 3（Heartbeats 增强 + 改造 5 个后台任务）：0.5 天
- 阶段 4（sampler + RingBuffer）：0.5 天
- 阶段 5（diagnostics 三个 handler + /proc 采集）：1 天
- 阶段 6（注册路由 + 验证）：0.5-1 天

## 风险

| 风险 | 缓解方案 |
|---|---|
| `SO_REUSEPORT` 在老 kernel 上不可用 | 启动时 `set_socket_reuseport` 失败 → 自动降级到单 worker 模式 + 打印警告 |
| fork 后子进程持有 axum 单例状态（如 `Db`、`RwLock`）导致写竞争 | fork 前不持有任何共享可变状态；每个 worker 重新 `Database::open` 与 `AppState::new`（与现有启动流程一致） |
| fork 后 tokio runtime 句柄泄漏到子进程 | 在 fork 完成后子进程立即 `std::env::set_var` 区分，必要时重新构造 runtime |
| `/proc/self/maps` 体积过大阻塞 handler | 采集时仅聚合前 N 项（默认 10），并在大小超限时截断返回 |
| 父进程崩溃后子进程变成孤儿 | 父进程注册 `prctl(PR_SET_PDEATHSIG, SIGTERM)`（Linux）或在 fork 后立即 `setpgid` 由 systemd / 进程组统一清理 |
| 公开 `/api/diagnostics*` 暴露内部信息 | 仅返回聚合后的非敏感数据；不返回 SQL 语句、连接字符串、token；返回结构需在 spec 中明确列出黑名单字段 |
| 历史采样内存累积 | RingBuffer 容量上限 720，每个 Sample < 1 KB，总占用 < 1 MB；启动时校验 `history_capacity ≤ 10000` 防呆 |
| Sampler 自己占 CPU 太多 | 默认间隔 5 秒；每 tick 仅读 4 个文件 + 写 1 个 RwLock，开销 < 0.1% CPU；通过 `/api/diagnostics/background` 自监控 |
