# Action Run 跨重启存活

## 背景

aione-cli 历史上把"运行中的 action"完全放在内存里（`ManagedActionRun`
持有 `Child` 的 stdout/stderr pipe、`stop_tx`、`broadcast::Sender`）。
一旦 aione-cli 服务进程崩溃或被升级重启，浏览器侧的 WebSocket 会断开、
内存里的日志缓冲和控制句柄全部丢失，对应的 run 在 `runs` 表里被
`reconcile_running_runs` 标成 `abandoned`。

用户在 TermGrid 看到的是"已丢失"灰色卡片，按钮失效——即便子进程本身还活着、
stdout 还在持续产生，也无法继续读取或停止。

## 新行为

变更 `action-run-survives-restart` 落地后，action run 在 aione-cli 重启后
仍可被观察和控制：

- **detached 子进程**：启动时使用进程组隔离 + 写日志到磁盘文件。
  - Unix：`setsid()` 建新会话，不再注册 `PR_SET_PDEATHSIG`，
    旧的 aione 进程死了子进程仍然继续运行。
  - Windows：`DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`。
- **持久化元数据**：`runs` 表新增 `pid` / `log_file` 两列，记录子进程 PID
  与日志文件绝对路径，重启后能恢复。
- **日志文件**：每个 run 一个 `<home>/runs/<run_id>.log`，格式为
  `stdout\t<line>\n` 或 `stderr\t<line>\n`。该文件是 aione 重启后恢复
  会话的"唯一真相源"。
- **`stop` 走信号**：Unix `killpg(pid, SIGTERM)` → 2 秒 grace →
  `killpg(pid, SIGKILL)`；Windows `taskkill /T /F /PID <pid>`。
  不再依赖内存里的 `stop_tx` 通道。
- **`rehydrate` 启动钩子**：服务启动时遍历 `running` 行，对每个有 PID
  的记录调用 `kill(pid, 0)` 探活：
  - 活 → 重新挂载到内存 map + 启动 watcher 任务（周期 is_alive + tail
    日志文件 + 退出时落库）；
  - 死 → `mark_run_abandoned`，日志文件保留为只读历史。
- **实时输出协议保持兼容**：`RunEvent` 的 snapshot + delta 协议不变，
  前端订阅层零改动。

## 配置

`config.yaml` 新增字段 `runs_detached: bool`，默认 `true`：

```yaml
runs_detached: true
```

设为 `false` 时回到旧的"重启即 abandoned"语义，便于灰度回滚。

## 日志文件目录

默认 `<home>/runs/<run_id>.log`，其中 `<home>` 即 `Paths::home`
（通常是 `~/.aione-cli`）。目录由 aione 服务进程在首次写入时创建。

文件按 rotate 策略管理：达到 `terminal_log_bytes_per_run` 上限时
截断尾部，旧内容会被覆盖。

## 已知边界

- 单 aione-cli 实例：跨进程实例共享会话不在本期范围。
- 日志文件权限：默认跟随 aione 数据目录权限。
- Windows 路径：`DETACHED_PROCESS` 会切断与父进程控制台的关联，
  `stop` 走 `taskkill /T /F` 时会杀掉整棵进程树，与 Unix `killpg`
  语义对齐。
- 旧版本（无 PID / log_file 列）的 run 记录：`rehydrate` 走 grace 窗口
  判定，与旧 `reconcile_running_runs` 行为一致。
