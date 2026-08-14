# 规范差异：realtime-push

本文件包含对 `openspec/specs/realtime-push/spec.md` 的规范变更。
这是首次为 `realtime-push` 能力建立常驻规范，因此采用 `## ADDED Requirements` 描述目标行为，并附带被替代的旧行为（前端轮询）说明以便归档与回溯。

---

## ADDED 需求

### Requirement: SSE 端点契约

WHERE 后端暴露 4 个 SSE 端点用于前端实时推送（`/api/action-runs/stream`、`/api/pm2/processes/stream`、`/api/term-grid/actions/stream`、`/api/runs/stream`），
系统 SHALL 使用与现有 `/api/probe/events/stream` 一致的模式：
- HTTP SSE（`text/event-stream`）；
- 鉴权走现有 `require_auth` 中间件（cookie）；
- 客户端使用 `EventSource(url, { withCredentials: true })`；
- `KeepAlive::new().interval(15s).text("keepalive")`；
- 事件使用 SSE `event` 字段区分 `snapshot` 与 `delta` 两类。

#### Scenario: 端点 URL 与鉴权
GIVEN 任意客户端调用上述 4 个 SSE 端点中的任意一个
WHEN 客户端未携带有效的 `aione_auth` cookie
THEN 服务端返回 401 响应
AND 不建立 SSE 连接
WHEN 客户端携带有效 cookie
THEN 服务端建立 SSE 连接并开始推送事件

#### Scenario: SSE event type 区分
GIVEN 客户端已建立 SSE 连接
WHEN 客户端订阅 `snapshot` 事件
THEN 服务端推送的第一帧 payload 是当前完整状态（snapshot）
WHEN 客户端订阅 `delta` 事件
THEN 服务端推送的事件载荷为状态变更项（delta），载荷包含完整状态字段而非 patch 协议

#### Scenario: keep-alive
GIVEN SSE 连接空闲超过 15 秒
WHEN 服务端没有 snapshot 或 delta 事件需要推送
THEN 服务端发送 `keepalive` 注释帧保持连接

---

### Requirement: 服务端 push snapshot

WHEN 客户端订阅任意一个 SSE 端点，
系统 SHALL 在 `subscribe()` 拿到订阅之后、进入 delta 循环之前，**立即**通过 SSE `snapshot` 事件推送一份当前完整状态作为首帧。

#### Scenario: 首次订阅获得 snapshot
GIVEN 前端 React Query cache 中无任何数据
WHEN 前端 `useTypedEventSource` 建立 SSE 连接
THEN 服务端推送的第一帧是 `snapshot` 事件，payload 是当前完整状态列表
AND 前端 `snapshot` handler 用此 payload 调用 `setQueryData` 覆盖 cache
AND 之后服务端才开始推送 `delta` 事件

#### Scenario: 重连后重新获得 snapshot
GIVEN 前端 SSE 连接因网络中断断开
WHEN 网络恢复，浏览器 EventSource 自动重连
THEN 服务端重新执行 `subscribe()` 并立即推送一份新的 `snapshot` 事件
AND 前端 cache 被新的 snapshot 覆盖
AND 客户端不会看到「重连后短暂空窗」

#### Scenario: subscribe 与 snapshot 的顺序
GIVEN 服务端 SSE handler 收到客户端连接
WHEN handler 执行流程
THEN handler 必须**先**调用 `manager.subscribe()` 拿到 receiver，**再** emit snapshot
AND 颠倒此顺序会导致 subscribe 之前发生的事件丢失（不可恢复），必须避免

---

### Requirement: Manager 内部封装 broadcast

WHEN 任意 Manager（`ActionRunManager`、`Pm2Manager`、`TermGridManager`）的 mutate 方法修改了持久状态，
系统 SHALL 在状态修改成功后、对外返回之前，调用该 Manager 内部的 `broadcast::Sender::send` 推送一条事件，且事件载荷为**完整状态字段**（而非 patch 或 ID 引用）。

#### Scenario: mutate 后 broadcast 触发
GIVEN 客户端调用 `Pm2Manager::start_process(req)`
WHEN 后端 pm2 命令成功执行，进程被启动
THEN `Pm2Manager` 内部调用 `self.sender.send(Pm2Event::Added(process))`，载荷为完整的 `Pm2Process`
AND send 失败（Lagged / 无人订阅）时记录 `tracing::warn!`，**不阻塞**主业务（mutate 仍返回成功响应）

#### Scenario: per-run 与 all sender 的双 send
GIVEN `ActionRunManager::ManagedActionRun` 在其 spawn 的 task 内 send 一个状态变更事件
WHEN send 触发
THEN 同时调用该 run 自己的 `sender.send(event)` 与 `ActionRunManager::all_sender.send(event)`
AND 这两次 send 的开销可忽略（`broadcast::Sender` 内部 Arc 共享，send 为 O(1)）

---

### Requirement: 外部变化兜底

WHERE Manager 管理的状态可能被**外部因素**修改（PM2 进程被外部 kill / OOM / 系统重启；`.tg` 文件被外部编辑器修改），
系统 SHALL 在 Manager 内部 spawn 一个 tokio interval task，定时拉取权威源、与 in-memory 缓存 diff，有变化就通过 broadcast::Sender 推送 delta 事件。

#### Scenario: Pm2 进程被外部 kill
GIVEN 一个由 aione-cli 启动的 PM2 进程被外部 `kill -9` 杀掉
WHEN Pm2Manager 内部的 30s interval 触发
THEN task 调用 `pm2 jlist` 拉取最新进程列表
AND 与 in-memory 缓存 diff，发现某进程状态从 `online` 变为其他状态
AND `Pm2Manager` 内部 send 一条 `Pm2Event::Updated(process)` 事件
AND 前端在 30s 内 cache 更新

#### Scenario: .tg 文件被外部编辑器修改
GIVEN TermGrid 的某个 link path 下的 `.tg` 文件被用户在 VSCode 中修改并保存
WHEN TermGridManager 内部的 10s interval 触发
THEN task 对该 link path 调用 `actions_for_link`，得到新的 `Vec<CommandDefinition>`
AND 与 in-memory 缓存 diff，发现 actions 列表发生变化
AND TermGridManager send 一条 `TermGridEvent::ActionsSnapshot(actions)` 或对应 delta 事件
AND 前端在 10s 内 cache 更新

#### Scenario: interval 间隔可配置
GIVEN 用户在 settings UI 修改 Pm2 poll interval 为 60s
WHEN 用户保存设置
THEN AppSettings 持久化新值
AND Pm2Manager 内部 interval 在下次启动（或下次重建 Manager 时）使用新值
AND 默认值为 30s（Pm2）/ 10s（TermGrid）

---

### Requirement: 前端 useTypedEventSource hook

WHERE 前端 React 应用订阅任意 SSE 端点，
系统 SHALL 通过 `useTypedEventSource<T>(url, handlers)` 自定义 hook 统一封装：
- EventSource 创建（`{ withCredentials: true }`）；
- `snapshot` / `delta` typed event listener 注册；
- useEffect cleanup 在组件 unmount 时调用 `eventSource.close()`；
- 返回 `{ snapshot, delta, connectionState }`，其中 `connectionState: 'connecting' | 'open' | 'closed'`。

#### Scenario: hook 签名与泛型
GIVEN 调用方使用 `useTypedEventSource<Pm2Process[]>('/api/pm2/processes/stream', { snapshot: (data) => ..., delta: (data) => ... })`
WHEN hook 内部运行
THEN 泛型 T 约束 snapshot 与 delta handler 的参数类型一致
AND handler 内部通过 `queryClient.setQueryData(...)` 覆盖或合并 React Query cache

#### Scenario: 组件 unmount 清理连接
GIVEN App.tsx 顶层调用了 4 个 useTypedEventSource（actionRuns / pm2 / termGridActions / runs）
WHEN App.tsx 组件 unmount（理论上极少发生）
THEN 4 个 EventSource 都被 close()
AND 不留任何泄漏的连接或 listener

#### Scenario: 连接状态可观察
GIVEN useTypedEventSource 内部订阅 EventSource 的 onopen / onerror / onclose
WHEN SSE 连接状态变化
THEN hook 返回的 connectionState 更新为 'connecting' / 'open' / 'closed'
AND 调用方可在 UI 中基于此状态显示反馈

---

### Requirement: 前端 SSE 连接状态指示器

WHEN 用户登录后打开 web UI，
系统 SHALL 在顶部导航栏右侧显示一个 SSE 全局连接状态指示器：所有 4 个 SSE 均 `open` 时显示绿点（可隐藏），任一非 `open` 时显示红点。

#### Scenario: 指示器聚合状态
GIVEN App.tsx 收集了 4 个 useTypedEventSource 返回的 connectionState
WHEN 4 个状态均为 'open'
THEN 指示器显示绿点（或隐藏）
WHEN 任一状态为 'connecting' 或 'closed'
THEN 指示器显示红点 + 悬浮提示「实时连接断开，正在重试…」

#### Scenario: 点击指示器展开详情
GIVEN 用户点击导航栏 SSE 状态指示器
WHEN 点击事件触发
THEN 弹出一个 popover，列出 4 个 SSE 各自的：
- 端点 URL
- 当前 connectionState
- lastError（如果有）

#### Scenario: 网络中断与恢复
GIVEN 用户正常使用 UI，所有 SSE 连接 open
WHEN 用户网络中断超过几秒
THEN 浏览器 EventSource 自动尝试重连
AND connectionState 变为 'closed' / 'connecting'
AND 指示器变为红点
WHEN 网络恢复
THEN EventSource 重连成功
AND 服务端在重连时重新 push 一份 snapshot
AND 指示器自动回绿

---

### Requirement: 设置化 Pm2 / TermGrid poll interval

WHERE 用户希望调整外部变化兜底的轮询频率，
系统 SHALL 在 `AppSettings` 暴露两个可配置字段：
- `pm2_poll_interval_secs: u64`，默认 30
- `term_grid_poll_interval_secs: u64`，默认 10

且前端 settings UI 暴露对应输入项允许修改，持久化走现有 settings API。

#### Scenario: 默认值生效
GIVEN 用户首次安装 aione-cli，settings 配置文件不存在
WHEN Pm2Manager / TermGridManager 启动
THEN 使用默认值 30s / 10s

#### Scenario: 用户调整 interval
GIVEN 用户在 settings UI 输入 `pm2_poll_interval_secs = 60`
WHEN 用户保存设置
THEN AppSettings 持久化新值
AND 后端 Pm2Manager 在下次启动（或下次重建时）使用新值 60s

#### Scenario: 输入校验
GIVEN 用户在 settings UI 输入 0 或负数
WHEN 用户尝试保存
THEN 输入校验拒绝该值，提示「间隔必须 > 0」
AND 已有值不被覆盖

---

### Requirement: 失败处理三层防御

WHEN SSE 系统的任一层发生异常，
系统 SHALL 按以下三层原则处理：
1. 后端 `manager.sender.send(event)` 返回 Err（Lagged / 无人订阅）→ log `tracing::warn!`，**不阻塞**主业务（mutate 仍返回成功）。
2. SSE handler 内部 `async_stream!` 出错 → stream 关闭 → 浏览器 EventSource 自动重连 → 重连时服务端重新 push snapshot 覆盖 cache（最终一致）。
3. 前端 SSE 连接错误 → useTypedEventSource 暴露 connectionState='closed' → 导航栏指示器显示红点 + popover 列出错误，**不影响** GET 首屏数据（React Query 仍能渲染）。

#### Scenario: broadcast Lagged
GIVEN Pm2Manager 短时间内产生超过 broadcast channel 容量（1024）的事件
WHEN `self.sender.send(event)` 返回 `RecvError::Lagged(skipped)`
THEN `tracing::warn!` 记录 `pm2 broadcast lagged: skipped N events`
AND 主业务（pm2 mutate）仍返回成功响应给客户端
AND 下次 30s interval 触发时，jlist diff 会补齐漏掉的事件

#### Scenario: SSE handler 内部异常
GIVEN action_runs_stream handler 的 async_stream 在某次 recv 抛出非预期错误
WHEN stream 关闭
THEN axum 给客户端发送 end 帧
AND 浏览器 EventSource 自动重连
AND 重连时服务端重新 subscribe + push snapshot
AND 前端 cache 被新 snapshot 覆盖，最终一致

#### Scenario: 前端 SSE 错误不影响 GET 首屏
GIVEN 用户首次打开 web UI，React Query 已通过 GET endpoint 拿到初始数据渲染了页面
WHEN useTypedEventSource 试图建立 SSE 连接但网络异常导致持续 failed
THEN connectionState 持续为 'closed'
AND 指示器显示红点
AND 页面仍基于 GET 首屏数据正常渲染（用户可读、只是不实时）