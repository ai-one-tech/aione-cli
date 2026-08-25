# 实施任务清单
> 按以下顺序执行；每完成一组任务的全部 step 且通过验证后，将对应复选框标记为 `[x]`。
> 详细步骤见 `tasks.json`（机器可读版本）。

## 1. 阶段 1：配置与 CLI

- [x] 1.1 在 AppConfig 中加入 ServerConfig（workers 默认 4 + stop_grace_secs）与 sampler 配置
  - [x] 1.2 在 src/config.rs 中新增 pub struct ServerConfig { workers: u32, worker_stop_grace_secs: u64 }
  - [x] 1.3 为 ServerConfig 实现 Default（workers=4, worker_stop_grace_secs=10）
  - [x] 1.4 在 AppConfig 中新增 pub server: ServerConfig 字段并加 #[serde(default)] 保证向后兼容
  - [x] 1.5 新增 default_workers() -> u32（返回 4）与 default_worker_stop_grace_secs() -> u64（返回 10）
  - [x] 1.6 在 AppSettings 中新增 pub sample_interval_secs: u64 与 pub history_capacity: usize 字段
  - [x] 1.7 新增 default_sample_interval_secs() -> u64（返回 5）与 default_history_capacity() -> usize（返回 720）
  - [x] 1.8 在 AppConfig 中校验 server.workers ∈ [1, 64]、history_capacity ∈ [1, 10000]，越界时 anyhow::bail!

## 2. 阶段 1：配置与 CLI

- [x] 2.1 为 serve 子命令加入 --workers CLI 参数覆盖 server.workers
  - [x] 2.2 在 src/main.rs 的 Cli/Commands 中新增 --workers: Option<u32>
  - [x] 2.3 在 serve() 顶部以 CLI 值覆盖 config.server.workers（如 Some 则覆盖）
  - [x] 2.4 启动日志打印 'workers: N (from {default|config|--workers})'
  - [x] 2.5 保持 install / uninstall / paths 子命令不变

## 3. 阶段 2：cluster fork 与 SO_REUSEPORT

- [x] 3.1 新增 src/server/cluster.rs 实现父-子进程 fork 与信号转发
  - [x] 3.2 在 src/server/mod.rs 中导出 pub mod cluster
  - [x] 3.3 在 cluster.rs 中实现 spawn_workers(count, env) -> anyhow::Result<Vec<ChildHandle>>
  - [x] 3.4 在 Linux 上每个子进程调用 prctl(PR_SET_PDEATHSIG, SIGTERM)
  - [x] 3.5 在非 Linux 上调用 setpgid 并由父进程 atexit 兜底（isolate_workers 在所有平台都调用 setpgid，与 prctl 在 Linux 上互为冗余但无害）
  - [x] 3.6 实现 wait_with_termination(handles, grace_secs) -> anyhow::Result<()>（先 SIGTERM 等到 graceful，再 SIGKILL）
  - [x] 3.7 实现 signal_forward_loop(parent_signal, handles) — forward_signals_to_workers — 收到 SIGINT/SIGTERM 时向所有子进程转发
  - [x] 3.8 实现 restart_supervisor — can_restart + record_restart + replace_worker 三个原语；supervisor 主循环在 main.rs 里

## 4. 阶段 2：cluster fork 与 SO_REUSEPORT

- [x] 4.1 在 axum 监听处启用 SO_REUSEPORT，并在 src/main.rs 决策 fork
  - [x] 4.2 新建 src/server/reuseport.rs 提供 build_reuseport_listener（零依赖，libc::socket/setsockopt/bind/listen）
  - [x] 4.3 setsockopt(SO_REUSEPORT + SO_REUSEADDR) 已加；失败时 warn + fallback 到 std TcpListener::bind
  - [x] 4.4 run_master() 拉起 N-1 子进程，每个传 --workers 1 + 环境变量 AIONE_WORKER_CHILD=1
  - [x] 4.5 父进程仅 supervise（tokio::select 信号 + try_wait + replace_worker），不进入 axum；子进程 AIONE_WORKER_CHILD 跳过 fork decision
  - [x] 4.6 server.workers = 1 时 if 分支跳过 run_master，走原 axum serve 路径

## 5. 阶段 3：Heartbeats 升级（基础版 → 详细版）

- [x] 5.1 升级 Heartbeats 让每个后台任务记录 tick_count / total_cpu_ms / recent_10_ticks_ms
  - [x] 5.2 在 src/api/diagnostics.rs 中定义 pub struct BackgroundTaskStats { name, tick_count, total_cpu_ms, avg_tick_ms, recent_10_ticks_ms, interval_secs, last_tick_unix_ms, last_tick_duration_ms, last_error }
  - [x] 5.3 为 BackgroundTaskStats 实现 record_tick(started: Instant) 方法，更新上述字段
  - [x] 5.4 在 src/api/diagnostics.rs 中定义 pub struct Heartbeats { map: Mutex<HashMap<&'static str, BackgroundTaskStats>> }
  - [x] 5.5 为 Heartbeats 实现 snapshot() -> Vec<BackgroundTaskStats>（按 total_cpu_ms 倒序）
  - [x] 5.6 在 AppStateInner 中增加 pub heartbeats: Arc<Heartbeats>
  - [x] 5.7 在 src/main.rs 的 cleanup loop 改为：let t = Instant::now(); ...原有...; heartbeats.record_tick("cleanup", t)
  - [x] 5.8 在 src/probe.rs 的 polling tick 末尾调用 heartbeats.record_tick("probe", t)
  - [x] 5.9 在 src/pm2.rs 的 polling tick 末尾调用 heartbeats.record_tick("pm2", t)
  - [x] 5.10 在 src/term_grid.rs 的 polling tick 末尾调用 heartbeats.record_tick("term_grid", t)
  - [x] 5.11 在每个 task 的 catch_unwind / Result 路径里，把错误写入 stats.last_error

## 6. 阶段 4：sampler 与 RingBuffer

^- [x] 6.1 新增 src/runtime/sampler.rs：定时采集关键指标
  - [x] 6.2 在 src/runtime/mod.rs 中导出 pub mod sampler
  - [x] 6.3 在 src/runtime/sampler.rs 中定义 pub struct Sample { ts_unix_ms, rss_bytes, cpu_usage_percent, active_tasks, blocking_queue_depth }
  - [x] 6.4 实现 pub struct RingBuffer<T> { inner: VecDeque<T>, capacity: usize }，提供 push / snapshot / since(usize, limit) 方法
  - [x] 6.5 在 sampler.rs 中实现 pub fn spawn(state: AppState) -> Arc<RwLock<RingBuffer<Sample>>>
  - [x] 6.6 sampler 内 spawn tokio task：loop { sleep(sample_interval_secs); collect rss_bytes / active_tasks / blocking_queue_depth; push 进 RingBuffer; heartbeats.record_tick("sampler", t) }
  - [x] 6.7 在 src/main.rs serve() 末尾（cleanup loop 之后）调用 runtime::sampler::spawn(state.clone())

## 7. 阶段 5：诊断快照结构（当前）

- [x] 7.1 实现 src/api/diagnostics.rs 中的 DiagnosticsSnapshot 与四个采集模块
  - [x] 7.2 定义 ProcessInfo / MemoryInfo / CpuInfo / TokioRuntimeInfo / HeartbeatInfo / DiagnosticsSnapshot 六个 struct（serde Serialize + Deserialize）
  - [x] 7.3 实现 collect_process() -> ProcessInfo：从 /proc/self/stat 与 /proc/self/status 解析；非 Linux 字段返回 None（→ null）
  - [x] 7.4 实现 collect_memory() -> MemoryInfo：先取 RSS / VSZ / VmData；再解析 /proc/self/maps 按前 64 字节 label 聚合到前 10 项
  - [x] 7.5 实现 collect_cpu() -> CpuInfo：用 OnceCell 存上一次 (utime+stime, wall_time)，每次调用做差值得到 usage_percent（间隔 ≥ 200 ms）
  - [x] 7.6 实现 collect_tokio() -> TokioRuntimeInfo：从 tokio::runtime::Handle::current().metrics() 取 worker_count / active_tasks / blocking_queue_depth / blocking_threads
  - [x] 7.7 实现 snapshot_handler() -> Json<DiagnosticsSnapshot>：并发 await 四个采集函数（tokio::join!）；额外返回 config = { workers, sample_interval_secs, history_capacity }
  - [x] 7.8 确保任何子采集函数 panic / 返回 Err 时降级为 null，绝不让 handler 返回 5xx

## 8. 阶段 5：诊断快照结构（历史 + 后台）

- [x] 8.1 实现 history_handler 与 background_handler
  - [x] 8.2 实现 history_handler(Query(since_unix_ms, limit)) -> Json<HistorySnapshot>：从 sampler 的 RingBuffer 读样本；按 since_unix_ms / limit 过滤
  - [x] 8.3 实现 HistorySnapshot { interval_secs, capacity, samples } 结构
  - [x] 8.4 实现 background_handler() -> Json<Vec<BackgroundTaskStats>>：从 heartbeats.snapshot() 读取（已按 total_cpu_ms 倒序）
  - [x] 8.5 校验 since_unix_ms / limit 边界（limit > history_capacity 时截断为 history_capacity）

## 9. 阶段 6：路由注册

- [x] 9.1 在 src/api.rs 的公开 Router 注册三条诊断端点
  - [x] 9.2 在 router() 中新增 use crate::api::diagnostics::{snapshot_handler, history_handler, background_handler}
  - [x] 9.3 在公开 Router（不经过 require_auth）注册 .route("/api/diagnostics", get(snapshot_handler)).route("/api/diagnostics/history", get(history_handler)).route("/api/diagnostics/background", get(background_handler))
  - [x] 9.4 确保三条端点与 /mcp 一致不加 auth layer

## 10. 阶段 7：质量与验证

- [ ] 10.1 手工与构建验证（不写自动化测试，按用户偏好）
  - [ ] 10.2 在 Linux 机器 cargo build --release 通过 (需用户手动运行与验证)
  - [ ] 10.3 首次启动（无 config），验证默认 workers=4，日志打印 'workers: 4 (from default)' (需用户手动验证)
  - [ ] 10.4 访问 /api/diagnostics 验证 process/memory/cpu/tokio/background_heartbeats/config 六块字段齐全；非 Linux 字段为 null (需用户手动验证)
  - [ ] 10.5 运行 1 分钟后访问 /api/diagnostics/history，验证样本数 ≈ 12（5s 间隔），且 ts_unix_ms 单调递增 (需用户手动验证)
  - [ ] 10.6 访问 /api/diagnostics/history?limit=5，验证返回最近 5 条 (需用户手动验证)
  - [ ] 10.7 访问 /api/diagnostics/background，验证数组按 total_cpu_ms 倒序，cleanup/probe/pm2/term_grid/sampler 五项齐全 (需用户手动验证)
  - [ ] 10.8 手动 kill -STOP / kill -CONT 后访问 /api/diagnostics 验证 cpu.usage_percent 数值合理 (需用户手动验证)
  - [ ] 10.9 pkill 掉所有旧实例，让 aione-cli 以默认配置直启（workers=4），验证 ss -ltnp 显示 4 个进程监听 37891 (需用户手动验证)
  - [ ] 10.10 kill 一个 worker 子进程，验证父进程在 5 秒内拉起新 worker，日志显示 'crashed; restarting' (需用户手动验证)
  - [ ] 10.11 父进程收到 SIGTERM，验证所有 worker 在 worker_stop_grace_secs 内优雅退出 (需用户手动验证)
  - [ ] 10.12 在 macOS 开发机跑 workers=4，验证 SO_REUSEPORT 缺失降级为单 worker + 警告日志 (需用户手动验证)
  - [ ] 10.13 访问 /api/diagnostics* 三个端点，确认响应 JSON 中不包含 auth token、数据库连接串、env 变量 (需用户手动验证)
  - [ ] 10.14 重放问题：top 看到 aione-cli 进程数从 30 降到 4；RES 总和从 ~48 GB 降到 ~6.4 GB；CPU 锯齿幅度收敛 (需用户手动验证)
  - [ ] 10.15 运行 24 小时后访问 /api/diagnostics/history，验证样本数 ≤ history_capacity，最近样本 ts 与 now 差距 ≤ sample_interval_secs * 2 (需用户手动验证)
  - [ ] 10.16 运行 24 小时后访问 /api/diagnostics/background，定位 total_cpu_ms 最高的后台任务；通过 recent_10_ticks_ms 找到耗时暴涨的 tick (需用户手动验证)

