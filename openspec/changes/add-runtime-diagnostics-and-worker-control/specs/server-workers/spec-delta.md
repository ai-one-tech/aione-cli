# 规范差异：服务端多 worker 控制

本文件包含对 `spec/specs/server-workers/spec.md` 的规范变更。

## ADDED 需求

### Requirement: 服务端 worker 数配置
WHEN 客户端在 `config.toml` 中提供 `server.workers` 字段,
系统 SHALL 读取该字段并按其值决定是否 fork 子进程。

`server.workers` SHALL 接受 `u32`，**默认值为 `4`**，合法范围 `[1, 64]`。

#### Scenario: 默认多 worker
GIVEN 配置文件未提供 `server.workers` 字段
WHEN 服务启动
THEN 实际 worker 数为 4
AND 父进程 fork 出 3 个子进程，加上父进程共 4 个 worker
AND 所有 worker 监听同一端口（`SO_REUSEPORT`）

#### Scenario: 显式单实例
GIVEN 配置文件设置 `server.workers = 1`
WHEN 服务启动
THEN 实际 worker 数为 1
AND 不发生 fork

#### Scenario: 显式多 worker
GIVEN 配置文件设置 `server.workers = 8`
WHEN 服务启动
THEN 父进程 fork 出 7 个子进程，加上父进程共 8 个 worker
AND 所有 worker 监听同一端口（`SO_REUSEPORT`）

#### Scenario: 越界值
GIVEN 配置文件设置 `server.workers = 0` 或 `server.workers = 100`
WHEN 服务启动
THEN 服务以非零退出码退出
AND stderr 包含说明 `server.workers must be in [1, 64]`

#### Scenario: 缺失字段使用默认值
GIVEN 现有配置文件无 `server.workers` 字段
WHEN 服务用旧配置启动
THEN 实际 worker 数为 4
AND 启动日志打印 `workers: 4 (from default)`
AND 不修改配置文件、不打 warning

---

### Requirement: CLI 覆盖参数
WHEN 用户以 `--workers <N>` 启动 `aione-cli serve`,
系统 SHALL 用命令行值覆盖配置文件中的 `server.workers` 与默认值，其余字段保持配置文件取值。

#### Scenario: 命令行覆盖
GIVEN 配置文件 `server.workers = 1`
WHEN 用户执行 `aione-cli serve --host 127.0.0.1 --port 37891 --workers 8`
THEN 实际 worker 数为 8
AND 启动日志第一行打印 `workers: 8 (from --workers)`

#### Scenario: 命令行缺省
GIVEN 配置文件 `server.workers = 2`
WHEN 用户执行 `aione-cli serve --host 127.0.0.1 --port 37891` 不带 `--workers`
THEN 实际 worker 数为 2
AND 启动日志第一行打印 `workers: 2 (from config)`

---

### Requirement: SO_REUSEPORT 共享端口
WHEN `server.workers > 1`,
系统 SHALL 在每个 worker 进程内独立调用 `socket(..., SO_REUSEPORT, ...)` 并 `bind` 到同一端口。

#### Scenario: SO_REUSEPORT 启用
GIVEN kernel ≥ 3.9 且 `server.workers = 4`
WHEN 服务启动
THEN 4 个进程均成功 `bind` 到同一端口
AND 日志显示 `using SO_REUSEPORT for 4 workers`

#### Scenario: SO_REUSEPORT 不可用降级
GIVEN kernel < 3.9 或 `SO_REUSEPORT` 不可用
WHEN 服务尝试启动
THEN 服务以单 worker 模式启动
AND stderr 包含警告 `SO_REUSEPORT not supported; falling back to single worker`

---

### Requirement: 父进程负责子进程生命周期
WHEN 父进程 fork 出子进程,
系统 SHALL 由父进程负责：

1. 接收 SIGINT / SIGTERM 并转发给所有子进程；
2. 监听子进程退出码；子进程崩溃时自动重启（最多 5 次/小时）；
3. 父进程退出前等所有子进程优雅退出，超时则 SIGKILL。

`worker_stop_grace_secs`（默认 10） SHALL 控制优雅关闭超时时长。

#### Scenario: 父进程收到 SIGTERM
GIVEN 服务以 4 个 worker 运行中
WHEN 父进程收到 SIGTERM
THEN 父进程在 1 秒内向所有子进程转发 SIGTERM
AND 每个子进程在收到 SIGTERM 后停止接受新连接并完成当前请求
AND 父进程等所有子进程退出（最长 `worker_stop_grace_secs` 秒）
AND 超时未退出的子进程被 SIGKILL

#### Scenario: 子进程崩溃自动重启
GIVEN 服务以 4 个 worker 运行中
WHEN 某个 worker 因 panic 退出（退出码 ≠ 0）
THEN 父进程在 5 秒内 fork 一个新子进程替换
AND 日志打印 `worker <pid> crashed (exit code N); restarting`

#### Scenario: 重启次数超限
GIVEN 某个 worker 在过去 1 小时内重启 5 次
WHEN 该 worker 再次崩溃
THEN 父进程不再重启
AND 日志打印 `worker <pid> crashed; restart limit reached, leaving slot empty`
AND 服务其他 worker 继续运行

---

### Requirement: 父进程退出后子进程一并清理
WHEN 父进程异常退出（panic / SIGKILL）,
系统 SHALL 确保所有子进程在 5 秒内退出。

#### Scenario: Linux PR_SET_PDEATHSIG
GIVEN 服务运行在 Linux 且 `server.workers > 1`
WHEN 父进程 fork 出子进程
THEN 每个子进程调用 `prctl(PR_SET_PDEATHSIG, SIGTERM)`
AND 父进程退出后子进程立即收到 SIGTERM

#### Scenario: macOS / Windows 兜底
GIVEN 服务运行在 macOS 或 Windows
WHEN fork 出的子进程启动
THEN 调用 `setpgid` 让子进程进入新进程组
AND 父进程注册 `atexit` 在退出前向进程组发 SIGTERM

---

### Requirement: 向后兼容（workers = 1 仍可用）
WHEN `server.workers = 1`,
系统 SHALL 不调用 fork，不注册 SO_REUSEPORT，行为与本次变更前的 `aione-cli serve` 完全一致。

#### Scenario: 单实例等价
GIVEN `server.workers = 1`
WHEN 服务启动并运行 24 小时
THEN 进程数稳定为 1
AND 现有 systemd / 直接 nohup 部署方式不变
AND 无任何额外父进程进程组操作

---

### Requirement: 默认值变化对用户的告知
WHEN 本次变更首次部署,
文档 SHALL 包含显眼提示：

> 默认 `server.workers = 4` 会让 aione-cli 自带 fork。**如果同时用外部脚本拉起 N 个实例，会导致 N × 4 个实例并存**。请在迁移到新版本前先停止所有外部启动的旧实例（`pkill -f "aione-cli serve"`），再 `aione-cli install` + `aione-cli start`。

#### Scenario: 用户遵循迁移说明
GIVEN 用户在归档本次变更后阅读 changelog
WHEN 用户执行 `pkill -f "aione-cli serve"` 停止旧实例后 `aione-cli install` + `aione-cli start`
THEN 进程数为 4
AND 不再有外部多实例拉起

---

## 备注

- 本能力属于"新能力 ADDED"：本次变更首次建立 `server-workers` capability 的常驻规范。
- 端点、行为、配置项缺省值均向后兼容已有部署；唯一破坏点是外部多实例拉起同时存在时进程数爆炸（已通过 Requirement: 默认值变化对用户的告知 缓解）。
