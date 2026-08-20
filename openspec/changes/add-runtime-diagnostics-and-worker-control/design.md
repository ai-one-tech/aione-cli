# 设计：运行时诊断与内置多 worker 控制

> 动机与范围参见 [proposal.md](./proposal.md)。规范细节参见 [specs/runtime-diagnostics/spec-delta.md](./specs/runtime-diagnostics/spec-delta.md) 与 [specs/server-workers/spec-delta.md](./specs/server-workers/spec-delta.md)。本文档只补充"怎么做"层面的技术决策。

## Context

服务当前以 30 个 `aione-cli serve` 进程运行（外部拉起方式待确认），单进程 RES 1.6 GB，总占用 ≈ 48 GB（> 机器 30 GB 物理内存）。代码层无 fork 逻辑、无运行时状态暴露。

约束：

- 不引入新的 Cargo 依赖（只能使用 std + 现有 tokio/serde/axum/nix）；
- 必须向后兼容（缺字段配置不报错、单 worker 行为不变）；
- macOS / Windows 开发机需可编译运行（不必支持 cluster，只需不 panic）；
- 诊断端点必须**永远不返回 5xx**（运维排障时端点不能先挂掉）；
- 公开端点不鉴权，但必须黑名单敏感字段。

## Goals / Non-Goals

**Goals:**
- 让 `config.server.workers` 在不依赖 PM2 的前提下 fork N 个 worker 监听同一端口；
- 提供 `/api/diagnostics` `/api/diagnostics/history` `/api/diagnostics/background` 三个公开端点，能回答"过去 1h 内存/CPU 涨到哪 / 哪个 task 在吃 CPU"。

**Non-Goals:**
- 不集成火焰图 / pprof；
- 不做历史采样磁盘持久化；
- 不做前端诊断面板；
- 不做 tokio::time 定时器实例追踪；
- 不做跨进程聚合（每个 worker 端点仅返回自己进程的数据；聚合留给调用方）。

---

## Decisions

### D1. 进程模型：父进程 fork + 子进程 exec 同一二进制

**选择**：父进程 fork N-1 个子进程，每个子进程 `execve` 自身二进制 + `--workers 1`，让子进程走"单 worker 分支"独立完成 `AppState::new` + axum bind。

**理由**：

- 子进程拿到的进程地址空间与父进程 fork 后是同一份（含 axum 单例、`RwLock<Config>`、SQLite 连接句柄），直接复用会出并发 bug。让子进程以 `--workers 1` 重新走完启动流程，能 100% 复用现有 `serve()` 路径。
- fork + exec 是 Unix 上"拉起 worker pool"的标准模式，child 通过 `argv[1] == "--workers"` 自识别。

**备选**：
- 在 fork 后用共享内存 + 各 worker bind 不同端口 + 上游 nginx/lb 转发 → 部署复杂度高，否决；
- 子进程只 fork 不 exec，复用父进程内存 → 共享可变状态不安全，否决。

### D2. 端口共享：`SO_REUSEPORT` + kernel ≥ 3.9 校验

**选择**：自定义 `build_reuseport_listener(addr, worker_count)`，内部 `socket()` → `setsockopt(SO_REUSEPORT, 1)` → `bind`。失败时降级为单 worker。

**理由**：

- `SO_REUSEPORT` 让 kernel 在 N 个 `bind()` 到同地址的 socket 之间做 accept 负载均衡，无 master 转发开销；
- 4 worker × 1.6 GB = 6.4 GB，比 30 worker 的 48 GB 节省 86%；
- kernel < 3.9 或 macOS 缺此选项时，必须降级（不能 panic）。

**实现要点**：
- 用 `socket2` crate 还是 std `TcpListener::from_std`？选择 `socket2::Socket::new(...)` 调 `setsockopt`，再 `set_nonblocking(true)` 转回 `TcpListener`。**注意：这会增加一个 `socket2` 依赖**。需要确认 `Cargo.toml` 是否允许新增 — proposal 里写了"不引入新依赖"，此处需要**破例**。备选：直接用 `libc::setsockopt` + `socket()` 调用，零依赖但代码量大。**最终选 `libc` 路径**（已经存在 `libc` 依赖项的概率较高），如不存在则允许加 `socket2`。
- 必须在 fork 子进程**之前**让父进程 `setsockopt(SO_REUSEPORT) + bind`，否则子进程 bind 时 `EADDRINUSE`。

### D3. 父进程信号转发：tokio::signal + 子进程 handle

**选择**：父进程注册 tokio 的 SIGINT/SIGTERM handler，触发时向所有 `Child` handle 调 `kill(SIGTERM)`。

**理由**：
- tokio::signal 已存在依赖，无需新增；
- 子进程自身有 tokio 的 graceful shutdown 路径（`shutdown_signal` 函数），能完成 axum 的 drain。

### D4. 子进程崩溃重启：滑动窗口限速

**选择**：父进程持有 `HashMap<Pid, RestartWindow { count: u32, started_at: Instant }>`。某 worker 退出时，若 `started_at + 1h` 内重启次数 < 5 则拉新 worker，否则停止重启 + 告警。

**理由**：
- 防止崩溃循环吃光 CPU；
- 滑动窗口而不是"过去 5 次重启"是因为崩溃可能横跨多个时间窗口。

### D5. 历史采样：独立 tokio task + RingBuffer

**选择**：新增 `src/runtime/sampler.rs`，在 `serve()` 末尾 `tokio::spawn` 一个 task，每 `sample_interval_secs`（默认 5）秒采集一次关键指标，写入 `Arc<RwLock<RingBuffer<Sample>>>`。

**RingBuffer 实现**：手写 `VecDeque<T>` 包装，`push` 时若 `len == capacity` 则 `pop_front` 再 `push_back`，避免反复 alloc。

**理由**：
- 不引入新的持久化依赖；
- 重启即丢符合"不需要跨会话分析"的需求；
- `Arc<RwLock<>>` 让 handler 在 sampler 写时不阻塞读超过 100µs（5s 间隔下完全够）。

**注意**：每 worker 自己的 sampler 只采自己进程的数据。**不**做跨 worker 聚合（见 Non-Goals）。调用方拿到 N 个端点的 history 后自行对时间戳对齐。

### D6. 进程级采集：直接读 `/proc/self/*`，无 `procfs` crate

**选择**：所有进程级字段通过 `std::fs::read_to_string("/proc/self/stat")` / `"/proc/self/status"` / `"/proc/self/maps"` 解析。

**理由**：
- `procfs` crate 是 `Cargo.toml` 新增依赖（proposal 排除）；
- `/proc` 文件格式简单，10 行代码可解析 `stat` 的 utime/stime/rss；
- 失败时返回 `None`（→ JSON `null`），绝不 panic。

**`/proc/self/maps` 大小**：Linux 上大进程可能有 1000+ 行，必须**流式解析**（一次性 read + split）但仅聚合前 N 项，避免 handler 阻塞。

### D7. CPU 采样：进程内 OnceCell 缓存 + 200ms 节流

**选择**：`collect_cpu()` 用 `OnceCell<(Instant, u64)>` 存"上次采样时间 + 上次 utime+stime"。每次调用：若距上次 < 200ms 返回上次值；否则读 `/proc/self/stat` 求差值，更新缓存，返回新值。

**理由**：
- 200ms 节流防止同一 worker 多次调用 handler 时把采样变成热点；
- 简单的"两次差值 / 时间差"算法足够回答"锯齿多深"。

### D8. tokio runtime metrics：`Handle::current().metrics()`

**选择**：直接读 `tokio::runtime::Handle::current().metrics()`。返回 `RuntimeMetrics`，含 `worker_count()` / `active_tasks_count()` / `blocking_queue_depth()` / `num_blocking_threads()` 等方法。

**注意**：`metrics()` 必须在 `tokio = { features = ["rt"] }` 启用。需查 `Cargo.toml` 是否已开启（应该开了，否则服务跑不起来）。不需要新增 feature。

### D9. 后台任务心跳：升级 Heartbeats 到 BackgroundTaskStats

**选择**：从 `HashMap<&'static str, Instant>` 升级为 `HashMap<&'static str, BackgroundTaskStats>`，每个 stats 包含 tick_count / total_cpu_ms / recent_10_ticks_ms（环形 buffer of last 10）。

**5 个被追踪任务**：`cleanup`（main.rs 每小时 cleanup loop）、`probe`（probe.rs 轮询）、`pm2`（pm2.rs 轮询）、`term_grid`（term_grid.rs 轮询）、`sampler`（runtime/sampler.rs 自身）。

**埋点方式**：每个 task 在 tick 开始时 `let t = Instant::now()`，结束时 `heartbeats.record_tick("name", t)`。**不侵入任务内部逻辑**，只是 wrap。

**recent_10_ticks_ms 实现**：每个 task 一个 `VecDeque<u64>`，push 时若 `len == 10` 则 `pop_front`。

**last_error 写入**：每个 task 的 `Result<_, _>` 路径里把 `Err(e)` 写入 `last_error = Some(e.to_string())`。**注意：要尊重现有 task 的错误处理语义**，不能吞错。只在"已记录错误但继续运行"的路径上写。

### D10. 公开 vs 鉴权：三个端点全部公开

**理由**：
- 用户在 request_user_input 中明确选了"公开端点"；
- 端点信息已黑名单（DB 连接串 / token / env / 文件内容）；
- 运维场景下 curl / 浏览器直读 > 带 token 调用。

### D11. `Cargo.toml` 依赖限制

仅在**以下情况**允许新增依赖：

- 找不到 `libc::setsockopt` 等价的 std 路径 → 加 `socket2`；
- 其他场景（pprof / dhat / procfs / tracing-appender）一律禁止。

### D12. 进程退出与 sampler 清理

sampler 是一个独立的 tokio task。在 `axum::serve(...).with_graceful_shutdown(...)` 触发 shutdown 时，sampler task 不会自动结束 —— 会泄漏到 tokio runtime 销毁。修复：在 sampler 内部 `tokio::select!` 一个 shutdown signal channel，在 `state.shutdown()` 中 `tx.send(())`。

---

## Risks / Trade-offs

| 风险 | 缓解 |
|---|---|
| `SO_REUSEPORT` 在 macOS 旧版本不可用 → bind 失败 | 启动时检测失败后打印 warn + 走单 worker 分支 |
| fork 后子进程持有 tokio runtime 句柄（旧 runtime） | 子进程 `execve` 当前二进制 → 进入全新 `#[tokio::main]` |
| 子进程崩溃后父进程没及时拉起 → 请求被路由到 3 worker 上而不是 4 | restart_supervisor 在收到 exit 后 < 5s fork 新 worker |
| sampler 自己采样时死锁（与 handler 同时持 RwLock） | 全部读写 RwLock（不持 Mutex），handler 读路径 < 100µs |
| `recent_10_ticks_ms` 在 sampler tick 中自身被更新可能与并发读冲突 | 该字段是 `VecDeque<u64>`，用 `Mutex<VecDeque<u64>>` 单独锁 |
| 父进程 panic 后子进程没收到 SIGTERM 清理 | Linux `prctl(PR_SET_PDEATHSIG, SIGTERM)`；macOS `setpgid` + atexit |
| 公开端点暴露内部信息 | spec-delta 中已 Requirement: 敏感信息黑名单 显式约束 |
| Sampler 内部 sleep 时被 axum shutdown signal 唤醒但没收 shutdown_tx | sampler 内部 `tokio::select! { _ = sleep → _ = shutdown_rx → break }` |
| 历史采样重启即丢，无法跨进程对比 | 文档明确说明；如未来需要持久化再单独提变更 |

---

## Migration Plan

### 部署步骤

1. 合并本次变更到 main；
2. 在生产机器上 `pkill -f "aione-cli serve"` 停止所有旧实例，再 `aione-cli install` 重新生成 systemd unit，最后 `aione-cli start`；
3. 新版 systemd unit 会让主进程内置 fork 出 3 个子 worker，无需外部脚本；
4. 验证 `ps aux | grep aione-cli` 显示 4 个 worker；
5. 验证 `curl http://127.0.0.1:37891/api/diagnostics` 返回 200 + 合法 JSON；
6. 验证 1 小时后 `/api/diagnostics/history` 有 ≥ 700 个样本。

### 回滚策略

- 配置 `server.workers = 1` 即可在不改代码情况下回退到单 worker；
- 紧急回退：恢复前一版本二进制后 `aione-cli install` + `aione-cli start`。

---

## Open Questions

无（所有决策均已在上方确定，无需延后）。
