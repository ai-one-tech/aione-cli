# 规范差异：运行时诊断

本文件包含对 `spec/specs/runtime-diagnostics/spec.md` 的规范变更。

## ADDED 需求

### Requirement: 公共诊断端点（三个）
WHEN 任意客户端对以下任一端点发起请求,
且不需要任何鉴权头,
系统 SHALL 返回 200 与对应的 JSON 快照：

- `GET /api/diagnostics`：当前进程 / tokio / 内存分布 快照；
- `GET /api/diagnostics/history`：最近 N 次定时采样（默认覆盖 1 小时）；
- `GET /api/diagnostics/background`：每个后台任务的 tick 计数与耗时统计。

#### Scenario: 健康实例
GIVEN 服务以 `server.workers >= 1` 正常运行
WHEN 客户端依次请求三个端点
THEN 三个响应状态码均为 200
AND 三个响应 JSON 形状分别符合 `Snapshot` / `History` / `BackgroundSnapshot`（见下方 Requirement）

#### Scenario: 非 Linux 平台
GIVEN 服务运行在 macOS / Windows
WHEN 客户端请求三个端点
THEN 三个响应状态码均为 200
AND `memory.maps` 为空数组
AND Linux-only 字段值为 `null` 而不是缺失键

#### Scenario: 内部错误降级
GIVEN 服务运行在 Linux 但 `/proc/self/status` 临时不可读
WHEN 客户端请求三个端点
THEN 三个响应状态码仍为 200
AND 受影响字段值为 `null`
AND 不返回 5xx 错误

---

### Requirement: 当前快照结构（`/api/diagnostics`）
系统 SHALL 返回符合以下形状的 JSON 对象：

```
{
  "process": ProcessInfo,
  "memory":  MemoryInfo,
  "cpu":     CpuInfo,
  "tokio":   TokioRuntimeInfo,
  "background_heartbeats": { "<task_name>": HeartbeatInfo, ... },
  "config":  { "workers": u32, "sample_interval_secs": u64, "history_capacity": usize }
}
```

#### Scenario: 字段齐名
GIVEN 服务运行中
WHEN 客户端解析响应 JSON
THEN 所有顶层键名严格等于 `process` / `memory` / `cpu` / `tokio` / `background_heartbeats` / `config`
AND 不出现别名

---

### Requirement: 进程级信息
系统 SHALL 在 `process` 字段中包含以下键：

- `pid`：当前进程 PID（u32）
- `parent_pid`：父进程 PID（u32，Linux/macOS）
- `command`：进程命令行（字符串，从 `/proc/self/cmdline` 解析）
- `started_at_unix_ms`：进程启动时间戳（u64，毫秒）
- `uptime_secs`：进程运行秒数（u64）
- `rss_bytes`：物理内存占用（u64，字节）
- `vsz_bytes`：虚拟内存大小（u64，字节）
- `threads`：线程数（u32，Linux）
- `open_fds`：已打开文件描述符数（u32，Linux）
- `cpu_user_secs` / `cpu_system_secs`：进程累计用户态 / 内核态 CPU 时间（f64，秒）

#### Scenario: Linux 完整字段
GIVEN 服务运行在 Linux
WHEN 客户端读取 `process`
THEN 所有上述字段值非 `null`

#### Scenario: macOS 部分字段
GIVEN 服务运行在 macOS
WHEN 客户端读取 `process`
THEN `rss_bytes` / `vsz_bytes` / `open_fds` / `cpu_user_secs` / `cpu_system_secs` 为 `null`
AND 其余字段值非 `null`

---

### Requirement: 内存分布聚合
WHEN 系统从 `/proc/self/maps` 解析内存映射,
系统 SHALL 按映射名前缀（前 64 字节）聚合为 `memory.maps` 数组的项：

每项结构：`{ label: string, bytes: u64, percent_of_rss: f64 }`

`percent_of_rss` SHALL 在 `[0.0, 100.0]` 区间内并四舍五入到小数点后 2 位。

#### Scenario: 默认前 10 项
GIVEN 服务运行在 Linux 且 `/proc/self/maps` 包含 ≥ 100 项
WHEN 客户端读取 `memory.maps`
THEN 数组长度 ≤ 10
AND 数组按 `bytes` 倒序排列

#### Scenario: anon / libxxx 聚合
GIVEN `/proc/self/maps` 中 `libc-2.31.so` 出现 3 次，每次 200 KB
WHEN 客户端读取 `memory.maps`
THEN 存在一项 `label = "libc-2.31.so"` 且 `bytes = 614400`

#### Scenario: 大小异常截断
GIVEN `/proc/self/maps` 大小 > 1 MB
WHEN 客户端请求 `/api/diagnostics`
THEN handler 在 50 ms 内返回 200
AND `memory.maps` 数组中追加一项 `label = "__truncated__"` 且 `bytes` 等于被截断项的总和

---

### Requirement: CPU 采样
系统 SHALL 在 `cpu` 字段中包含：

- `usage_percent`：上一秒的 CPU 占用百分比（f64，保留 2 位小数）
- `usage_method`：`"sample"` 字符串
- `total_secs`：进程累计 CPU 时间（`cpu_user_secs + cpu_system_secs`，f64）

`usage_percent` SHALL 通过两次 `/proc/self/stat` 采样差值计算，采样间隔 ≥ 200 ms。

#### Scenario: 空闲进程
GIVEN 进程在最近 5 秒内未做任何 CPU 密集工作
WHEN 客户端读取 `cpu.usage_percent`
THEN 数值在 `[0.0, 5.0]` 区间

#### Scenario: 锯齿型负载
GIVEN 进程在 1 秒内有 800 ms 的 CPU 占用 + 200 ms 空闲
WHEN 客户端读取 `cpu.usage_percent`
THEN 数值在 `[70.0, 90.0]` 区间

---

### Requirement: tokio runtime 指标
系统 SHALL 在 `tokio` 字段中包含：

- `worker_count`：runtime worker 线程数（u32）
- `active_tasks`：当前活跃任务数（u64）
- `blocking_queue_depth`：当前 blocking pool 队列深度（u64）
- `blocking_threads`：blocking pool 线程数（u64）

字段 SHALL 通过 `tokio::runtime::Handle::current().metrics()` 读取。

#### Scenario: 默认 tokio runtime
GIVEN 服务使用默认 `#[tokio::main]` runtime
WHEN 客户端读取 `tokio`
THEN `worker_count` 等于机器 CPU 核心数
AND `blocking_threads` ≥ 0

---

### Requirement: 后台任务心跳（基础版）
系统 SHALL 在 `background_heartbeats` 字段中包含一组键值对：

- 键：后台任务名（`"cleanup"` / `"probe"` / `"pm2"` / `"term_grid"` / `"sampler"` 中至少这五个）
- 值：`HeartbeatInfo { last_tick_unix_ms: u64, interval_secs: u64 }`

后台任务每次 tick 完成后 SHALL 调用 `heartbeats.complete_tick(name, started_at)` 写入当前时间。

#### Scenario: 健康任务
GIVEN `probe` 后台任务每 30 秒 tick 一次
WHEN 客户端读取 `background_heartbeats.probe`
THEN `last_tick_unix_ms` 距当前时间 ≤ 30 秒
AND `interval_secs` 等于 30

#### Scenario: 任务停滞
GIVEN `pm2` 后台任务在最近 120 秒内未 tick
WHEN 客户端读取 `background_heartbeats.pm2`
THEN `last_tick_unix_ms` 距当前时间 > 60 秒
AND 客户端可据此判断该后台任务停滞

---

### Requirement: 历史采样（`/api/diagnostics/history`）
WHEN 服务启动,
系统 SHALL 启动一个独立的 sampler 后台任务，按 `sample_interval_secs`（默认 5）秒采集一次以下指标：

- `ts_unix_ms`：采样时刻（u64，毫秒）
- `rss_bytes`：进程物理内存（u64）
- `cpu_usage_percent`：采样间隔内的平均 CPU 占用百分比（f64）
- `active_tasks`：tokio 当前活跃任务数（u64）
- `blocking_queue_depth`：tokio blocking pool 队列深度（u64）

采样结果 SHALL 写入 `RingBuffer<Sample>`，容量 `history_capacity`（默认 720，**上限 10000**）。超过容量后最旧的样本被覆盖。

`GET /api/diagnostics/history` SHALL 返回以下 JSON：

```
{
  "interval_secs": u64,
  "capacity": usize,
  "samples": [Sample, ...]   // 按 ts_unix_ms 升序
}
```

支持查询参数：
- `?since_unix_ms=<u64>`：仅返回 `ts_unix_ms >= since_unix_ms` 的样本；
- `?limit=<usize>`：返回最多 N 条（按时间倒序截取）。

#### Scenario: 默认 1h 历史
GIVEN 服务启动 1 小时后
WHEN 客户端请求 `/api/diagnostics/history`
THEN 响应 `samples` 长度在 `[710, 720]` 区间
AND 每个 `ts_unix_ms` 与相邻样本间隔在 `[4, 6]` 秒

#### Scenario: since 过滤
GIVEN 服务启动 30 分钟后
WHEN 客户端请求 `/api/diagnostics/history?since_unix_ms=<25分钟前>`
THEN 响应 `samples` 长度在 `[110, 120]` 区间
AND 所有 `ts_unix_ms` >= 查询参数

#### Scenario: limit 截断
GIVEN `/api/diagnostics/history` 返回 720 条
WHEN 客户端请求 `/api/diagnostics/history?limit=10`
THEN 响应 `samples` 长度为 10
AND 为最近 10 条

#### Scenario: 启动初期样本不足
GIVEN 服务启动不足 1 分钟
WHEN 客户端请求 `/api/diagnostics/history`
THEN 响应 `samples` 长度等于实际已采样数
AND `capacity` 仍等于 720

#### Scenario: 容量上限防呆
GIVEN 配置文件 `history_capacity = 50000`
WHEN 服务启动
THEN 服务以非零退出码退出
AND stderr 包含 `history_capacity must be in [1, 10000]`

---

### Requirement: 后台任务详细（`/api/diagnostics/background`）
每个后台任务 SHALL 维护以下统计：

```
BackgroundTaskStats {
  name: String,                       // "cleanup" / "probe" / "pm2" / "term_grid" / "sampler"
  tick_count: u64,                    // 自启动以来累计 tick 次数
  total_cpu_ms: u64,                  // 自启动以来累计 tick 耗时（毫秒）
  avg_tick_ms: f64,                   // 平均单次 tick 耗时（毫秒，保留 2 位小数）
  recent_10_ticks_ms: [u64, ...],     // 最近 10 次 tick 的耗时（毫秒）
  interval_secs: u64,                 // tick 间隔
  last_tick_unix_ms: u64,             // 最近一次 tick 时间戳
  last_tick_duration_ms: u64,          // 最近一次 tick 耗时（毫秒）
  last_error: Option<String>          // 最近一次 tick 抛错时的错误信息（如有）
}
```

`GET /api/diagnostics/background` SHALL 返回所有任务的 stats 列表，**按 `total_cpu_ms` 倒序排列**。

#### Scenario: 定位 CPU 高峰任务
GIVEN 服务运行 10 分钟后 `probe` 累计耗时 4500 ms，`pm2` 累计耗时 200 ms，`cleanup` 累计耗时 50 ms
WHEN 客户端请求 `/api/diagnostics/background`
THEN 数组第一项 `name = "probe"`，`total_cpu_ms = 4500`
AND 数组第二项 `name = "pm2"`
AND 数组第三项 `name = "cleanup"`

#### Scenario: 单次 tick 耗时暴涨
GIVEN `cleanup` 最近 10 次 tick 耗时依次为 `[10, 12, 11, 13, 8500, 14, 12, 11, 13, 10]` 毫秒
WHEN 客户端读取 `cleanup.recent_10_ticks_ms`
THEN 第 5 项为 `8500`
AND 客户端可据此定位"那次清理耗时暴涨"

#### Scenario: 任务抛错
GIVEN `pm2` 上一次 tick 抛错 `connection refused`
WHEN 客户端读取 `pm2.last_error`
THEN 值为 `Some("connection refused")`

#### Scenario: 任务从未跑过
GIVEN 服务刚启动 `< 1` 秒
WHEN 客户端请求 `/api/diagnostics/background`
THEN 对应任务 `tick_count = 0`，`total_cpu_ms = 0`，`recent_10_ticks_ms = []`

---

### Requirement: 敏感信息黑名单
WHEN 服务构造诊断快照,
系统 SHALL 永不包含以下字段：
- 数据库连接字符串
- 任何 aione auth token
- 任何环境变量（`process.env` 全集）
- 用户密码 / SSH 私钥 / cookie 内容
- 任何路径下读取到的文件内容

#### Scenario: 黑名单验证
GIVEN 服务配置中包含数据库路径 `/data/aione.db` 与 auth token `secret123`
WHEN 客户端请求 `/api/diagnostics*` 任一端点
THEN 响应 JSON 不包含字符串 `secret123`
AND 响应 JSON 不包含完整字符串 `/data/aione.db`（可仅包含进程级 `command` 中的路径部分）

---

### Requirement: 配置自我描述
WHEN 客户端读取 `/api/diagnostics` 的 `config` 字段,
系统 SHALL 返回：

- `workers`：当前 `server.workers` 取值
- `sample_interval_secs`：当前 sampler 间隔
- `history_capacity`：当前 RingBuffer 容量

#### Scenario: 核对配置生效
GIVEN 配置文件 `server.workers = 4`，`sample_interval_secs = 10`，`history_capacity = 360`
WHEN 客户端读取 `/api/diagnostics` 的 `config` 字段
THEN `workers = 4`，`sample_interval_secs = 10`，`history_capacity = 360`

---

## 备注

- 本能力属于"新能力 ADDED"：本次变更首次建立 `runtime-diagnostics` capability 的常驻规范。
- 所有 SHOULD / MAY 关键词未使用；需求一律用 SHALL 以保证可测试。
- 端点不需要鉴权以方便 curl / 浏览器快速排查；但返回内容已通过 Requirement: 敏感信息黑名单 限制暴露面。
- 历史采样仅在内存中，重启即丢；不做磁盘持久化。
