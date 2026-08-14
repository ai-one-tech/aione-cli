# 开发进度跟踪：add-frontend-realtime-via-sse

按 tasks.json 顺序执行；每完成一个 task 的所有 step 并通过验证，更新 tasks.json 状态。

## 任务清单

| Task | Phase | 状态 |
| --- | --- | --- |
| 1 | 1a — ActionRunManager 全局订阅基础设施 | ✅ 完成 |
| 2 | 1b — ActionRun SSE 端到端 | ✅ 代码完成（手动 QA 待运行服务时验证） |
| 3 | 2a — 引入 Pm2Manager | ✅ 完成 |
| 4 | 2b — Pm2 SSE + 外部变化兜底 | ✅ 代码完成（手动 QA 待运行服务） |
| 5 | 3a — 引入 TermGridManager | ✅ 完成 |
| 6 | 3b — TermGrid SSE + 外部变化兜底 | ✅ 代码完成（手动 QA 待运行服务） |
| 7 | 4 — Runs SSE | ✅ 代码完成（手动 QA 待运行服务） |
| 8 | 5 — 收尾（ADR / 设置 / 状态指示器） | ✅ 代码完成（手动 QA 待运行服务） |

## 验收总结

- `cargo test` → 38/38 通过
- `cargo build` → 零 warning
- `npm run build` → 成功（dist/index-B28l0a96.js 352.80 kB）
- 4 个 SSE 端点（`/api/action-runs/stream`、`/api/pm2/processes/stream`、`/api/term-grid/actions/stream`、`/api/runs/stream`）已注册并实现先 subscribe 后 snapshot 模式
- 3 个 Manager（`ActionRunManager::all_sender` / `Pm2Manager` / `TermGridManager`）封装 broadcast + 外部变化兜底逻辑
- 前端 `useTypedEventSource<T>` hook 统一封装 snapshot/delta typed listener
- `SseStatusIndicator` 组件聚合 4 个 SSE 连接状态
- `AppSettings.pm2_poll_interval_secs` / `term_grid_poll_interval_secs` 可在设置面板调整
- ADR 0001 文档完整记录决策、备选方案、后果

## 实施调整日志

记录实施期间相对于初始 proposal / spec-delta 的差异。归档阶段统一合并到常驻文档。

### 调整 1：AppStateInner.config 改为 Arc<RwLock<AppConfig>>

**触发**：Phase 3a 引入 `TermGridManager` 时，需要 `Manager` 持有 `Arc<RwLock<AppConfig>>` 以与 handlers 共享同一个锁、避免数据漂移。

**改动**：
- `AppStateInner.config: RwLock<AppConfig>` → `AppStateInner.config: Arc<RwLock<AppConfig>>`
- `Arc::deref` 自动让现有 19 个 `config.read().await` / `config.write().await` 调用站点无需修改
- `AppState::new` 构造时 `let config_lock = Arc::new(RwLock::new(config));`，`config` 字段和 `term_grid` Manager 共享同一个 `Arc`

**为什么不是新增方案**：AppConfig 已经是 in-memory 共享状态；引入双 lock 会让两个写点失去原子性保证（删除 link 写入 `config.term_grid_links` 与 manager 读取 self.config 可能不一致）。改 Arc 共享锁是最小变更路径。

**对其他模块的影响**：零。现有代码的 `state.inner.config.read().await` 调用语法完全兼容 `Arc<RwLock<...>>`。

**归档处理**：纯实现细节，无 spec 变化。

### 调整 2：顺手修复 2 个 pre-existing TS 错误

**触发**：`npm run build` 被阻塞，3 个 pre-existing 错误（与本任务无关）。
1. `web/src/components/ui/dialog.tsx` line 1: `import { useEffect, type React } from 'react'` — React 18+ 默认 JSX runtime 不再需要 `React` 类型导入，改为 `type ReactNode`。
2. `web/src/features/probe/ProbeModulePage.tsx` line 15: 缺 `onOpenIntegrate: () => void` prop 类型定义。

**改动**：2 个 1 行修复。

**归档处理**：与 realtime-push 变更无关，是顺手清理的 pre-existing 障碍。

### 调整 3：RunsEvent 只保留 Added 变体

**触发**：spec 列出了 `Added(ActionHistoryRecord)` 和 `Snapshot(Vec<ActionHistoryRecord>)` 两种 variant。`Snapshot` 在 SSE handler 中以"裸 JSON 载荷"形式直接发出，不走 `RunsEvent` 通道，导致 `Snapshot` variant 死代码。

**改动**：`src/runs_event.rs` 删除 `RunsEvent::Snapshot` variant。

**归档处理**：纯实现细节，无 spec 变化；spec 仍允许 `Snapshot` 作为扩展点。

### 调整 4：App.tsx 中 4 个 useTypedEventSource 暴露 4 个 connection state 变量

**触发**：Phase 5 要求 SseStatusIndicator 聚合 4 个 SSE 状态。TypeScript linter 不允许未使用的局部变量。

**改动**：
- `actionRunsConnectionState` / `pm2ConnectionState` / `termGridConnectionState` / `runsConnectionState` 4 个 `const` 赋值给 SseStatusIndicator 的 props。
- 这些变量是 `useTypedEventSource` 返回值的 `.connectionState` 字段，运行时也会被读到（供 React 重渲染）。

**归档处理**：纯实现细节，无 spec 变化。
