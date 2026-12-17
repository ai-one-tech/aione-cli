# Runner 统一 CLI 调用层（cli_invoker）设计

日期：2026-10-09
分支：develop

## 背景

`src/runner/task_executor.rs` 目前对 claude-code / codex / gemini-cli / hermes
的调用只是一个简单的 `cli_command_for_provider()` 字符串映射 + 裸
`Command::new()` spawn。为了支持 aione-monihub 新增的"模型可用性测试"
（`ModelTestDispatch`）功能，又在旁边加了一个
`cli_command_for_provider_with_model()` 拼 `--model` flag，逻辑开始分散。

随着未来还要接入更多 CLI、支持环境变量注入（用于临时覆盖 Provider 等场景），
需要把"怎么找到 / 校验 / 拉起 / 监控一个本地 CLI 子进程"这部分收敛成一个独立、
高可用、易排查、可扩展的统一调用层。

## 目标

1. **统一**：所有 CLI 调用（当前两种用途：AgentTaskDispatch 远程任务执行、
   ModelTestDispatch 模型可用性测试；未来可扩展更多）走同一套注册表 + 执行内核。
2. **高可用**：
   - 调用前预检二进制是否存在，不存在快速失败，不假装尝试。
   - 单个调用崩溃/异常不影响其他任务。
   - 每次调用都有确定性的最大生命周期（空闲超时 + 总时长硬顶双重兜底）。
   - 全局并发上限，防止批量测试一次性拉起过多子进程。
3. **易排查**：结构化调用日志（tracing）+ SQLite 执行历史落库，支持事后查询。
4. **可扩展**：新增 CLI 只需在注册表追加一条 `CliSpec`（Rust 代码，非外部配置
   文件）；新增调用方（purpose）只需实现一个薄 executor 复用同一个
   `invoke()`；环境变量注入是通用能力，不绑定具体 Provider 语义。

## 非目标

- 不把环境变量注入接到 `agent_provider` 的自定义 Provider 覆盖场景（base_url /
  api_key 临时覆盖）——这次只做通用注入能力本身，留好扩展点，具体接入是后续任务。
- 不改变 aione-monihub 服务端协议（`AgentTaskDispatchPayload` /
  `ModelTestDispatchPayload` 字段不变），只重构 Runner 客户端内部实现。
- 按本仓库 `AGENTS.md` 约定，没有明确要求时不新增 `#[test]` / `#[cfg(test)]`
  单元测试代码。

## 架构

```
WS 下发 → task_executor / model_test_executor（业务语义层：队列/重发/HTTP回传）
              │  InvocationRequest
              ▼
         cli_invoker::invoke()
   registry → preflight → 并发信号量 → spawn + 双重超时 → 日志 + SQLite 落库
              │  InvocationOutcome
              ▼
   executor 把结果映射回各自的 HTTP 回传协议（success/failed/timeout 等）
```

`task_executor.rs` 和 `model_test_executor.rs` 保留各自的业务语义（串行队列 +
断线重发 vs 批量并发测试、不同的 HTTP 回传接口），但"怎么跑一个 CLI"全部委托
给新模块 `runner::cli_invoker`。

## 核心类型（`runner/cli_invoker/mod.rs` 或拆子模块）

```rust
/// 注册表条目：新增 CLI 只需加一条。
pub struct CliSpec {
    pub id: &'static str,                   // "claude-code"
    pub aliases: &'static [&'static str],   // ["claude"]
    pub binary: &'static str,               // "claude"
    pub base_args: &'static [&'static str], // ["-p"]
    pub model_flag: Option<&'static str>,   // Some("--model") / None
}

pub const CLI_REGISTRY: &[CliSpec] = &[ /* claude-code, codex, gemini-cli, hermes */ ];

pub fn lookup(provider: &str) -> Option<&'static CliSpec>;

pub enum InvocationPurpose {
    AgentTask,
    ModelTest,
}

pub struct InvocationRequest {
    pub correlation_id: String,       // execution_id / test_id
    pub purpose: InvocationPurpose,
    pub provider: String,
    pub model: Option<String>,        // Some → 拼 model_flag；None → 不覆盖
    pub prompt: String,
    pub idle_timeout_seconds: u64,
    pub extra_env: Vec<(String, String)>,
}

pub enum InvocationStatus {
    Success,
    Failed,
    IdleTimeout,
    TotalTimeout,
    UnknownProvider,
    BinaryNotFound,
    SpawnFailed,
}

pub struct InvocationOutcome {
    pub status: InvocationStatus,
    pub exit_code: Option<i32>,
    pub stdout_tail: String,
    pub stderr_tail: String,
    pub error_message: Option<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub duration_ms: i64,
}

#[derive(Clone)]
pub struct CliInvoker {
    semaphore: Arc<Semaphore>,
    db: Database,
}

impl CliInvoker {
    pub fn new(db: Database, max_concurrency: usize) -> Self;
    pub async fn invoke(&self, request: InvocationRequest) -> InvocationOutcome;
}
```

## 高可用落地细节

1. **预检快失败**：`resolve_binary_path(binary)` 做纯文件系统级 PATH 扫描
   （手写，不新增依赖；Windows 额外尝试 `.exe`/`.cmd` 后缀），找不到直接返回
   `BinaryNotFound`，不占并发信号量、不 spawn。
2. **单个调用隔离**：沿用现有 `tokio::spawn` + 独立 output-reader 任务的模式；
   子进程 spawn 失败 / watchdog 触发 kill 都被转成 `InvocationOutcome`，不会
   panic 扩散到 WS 主循环。
3. **双重超时**：
   - 空闲超时：沿用现有"基于最后输出时间"的 watchdog（`IdleTimeout`）。
   - 总时长硬顶：新增一个基于 `started_at` 的 watchdog，默认
     `idle_timeout_seconds × 4`，到点无条件 kill（`TotalTimeout`），不管最近
     是否还有输出。两个 watchdog 谁先触发谁的状态生效。
4. **全局并发上限**：`CliInvoker` 内部 `tokio::sync::Semaphore`，默认 4 个
   许可，可用环境变量 `AIONE_CLI_MAX_CONCURRENCY` 整体覆盖（解析失败或 <1 时
   回退默认值，风格对齐 monihub 服务端 `*_seconds()` 系列函数）。预检通过后、
   真正 spawn 前获取许可；所有调用方（`task_executor` 的串行队列、
   `model_test_executor` 的批量并发）统一经过这一个闸门。

## 排查能力落地细节

- 每次调用结束写一条 `tracing::info!`（成功）/`warn!`（非 Success）结构化
  事件，字段：`correlation_id, purpose, provider, binary, args, env_keys,
  status, exit_code, duration_ms`。`env_keys` 只记录注入的环境变量 **key**
  列表，不记录 value（避免泄露 api_key 等敏感信息到日志）。
- 新表 `cli_invocations`（追加进 `src/db.rs` 现有 `MIGRATION_SQL` 常量，复用
  项目既有的单文件迁移写法）：

  ```sql
  create table if not exists cli_invocations (
      id             text primary key,
      correlation_id text not null,
      purpose        text not null,   -- 'agent_task' | 'model_test'
      provider       text not null,
      binary         text not null,
      args           text not null,   -- JSON 数组
      env_keys       text not null default '[]', -- JSON 数组，只含 key
      model_id       text,
      status         text not null,
      exit_code      integer,
      duration_ms    integer not null,
      stdout_tail    text not null default '',
      stderr_tail    text not null default '',
      error_message  text,
      started_at     text not null,
      finished_at    text not null,
      created_at     text not null
  );
  create index if not exists idx_cli_invocations_correlation
      on cli_invocations(correlation_id);
  create index if not exists idx_cli_invocations_created
      on cli_invocations(created_at desc);
  ```

- 落库是 best-effort：写失败只 `tracing::warn!`，不影响调用方拿到的
  `InvocationOutcome`。
- 保留策略对齐 `agent_provider::backups::cleanup_old_backups` 的现成惯例：
  `delete from cli_invocations where created_at < <30天前>`，在 Runner 启动时
  顺带跑一次（best-effort，失败只记日志）。

## 环境变量注入

`InvocationRequest.extra_env: Vec<(String, String)>` 是通用能力，`cli_invoker`
只负责在 spawn 时 `.envs(extra_env)` 合并进子进程环境，并在日志里脱敏（只记
key）。调用方目前都传空 `Vec`；这次不实现"用 agent_provider 绑定的
base_url/api_key 覆盖"这类具体场景，只是把扩展点留好。

## 接入方式

- `client.rs::run()` 里构造一个共享的 `CliInvoker::new(db, max_concurrency)`，
  `db` 复用 `Paths::resolve(...).database` 指向的同一个 sqlite 文件（WAL 模式
  下多个 `Database`/连接池实例访问同一文件是现有代码已验证的安全模式）。
  `task_executor::TaskExecutor` 和新的 `model_test_executor::ModelTestExecutor`
  各持有 `CliInvoker` 的一份 clone（内部 `Arc`，clone 便宜）。
- 顺带修正现有小问题：`runner::client::run` 目前调用
  `Paths::resolve(config.clone(), None)`，第二个参数硬编码 `None`，没有透传
  用户可能通过 `--database` 传入的自定义库路径。这次会改成透传，保证
  `cli_invoker` 落库的文件和主程序实际使用的数据库文件一致。
- `task_executor.rs`：`run_cli_process` 改为构造 `InvocationRequest` 调用
  `cli_invoker.invoke()`，再把 `InvocationStatus` 映射回现有的
  `ExecutionResultStatus::{Success,Failed,Timeout}` 三态（`IdleTimeout` /
  `TotalTimeout` → `Timeout`；`UnknownProvider`/`BinaryNotFound`/`SpawnFailed`
  → `Failed`，`error_message` 保留原始细分原因），monihub 协议不变。
- `model_test_executor.rs`：`run_model_probe` 同样改为调用
  `cli_invoker.invoke()`，`Success` → `available`，其余 → `unavailable`，
  `error_message` 透传给 `message` 字段。
- `cli_command_for_provider` / `cli_command_for_provider_with_model` 两个函数
  废弃，替换为 `cli_invoker::lookup()` + `CliSpec.model_flag`。

## 数字确认（已与用户确认）

- 并发上限默认 4（`AIONE_CLI_MAX_CONCURRENCY` 可调）。
- 总时长硬顶 = 空闲超时 × 4。
- SQLite 历史保留 30 天。

## 风险 / 已知局限

- `--model` flag 的具体拼法基于业内常见约定假设（`claude --model <id> -p`、
  `codex exec --model <id>`），如实际 CLI 版本参数名不同需要再调整
  `CliSpec.model_flag` 对应值。
- 预检只做"PATH 里能不能找到这个二进制"，不代表该二进制一定能正常运行（版本
  不兼容等问题预检无法发现，仍会在实际 spawn/执行阶段体现为 `Failed`）。
