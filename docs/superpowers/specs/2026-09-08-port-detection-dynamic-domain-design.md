# 端口探测 + 动态域名（localtunnel）设计

日期：2026-09-08
分支：develop

## 目标

为运行中的终端卡片（action run / term-grid 单元格 / pm2 进程）探测其监听的 TCP
端口并显示在卡片上；对指定端口分配动态域名，通过 `localtunnel`（`lt`）把公网
子域名映射到本地端口。lt 服务器地址、域名后缀由 settings 配置切换（自建服务器 /
lt 默认服务器）。

## 关键决策（已与用户确认）

1. **探测范围**：action runs（含 term-grid 单元格，二者同为 action run）+ pm2 进程。
2. **lt 调用**：仅使用全局 `lt`；缺失时该端口隧道置错误态并提示"未安装 localtunnel"，
   不影响端口显示。
3. **生命周期**：映射存库。卡片运行后由探测循环充当"钩子"——探测到端口即查
   `port_tunnels`，命中且 `enabled` 的端口自动拉起 lt；未配置的端口只显示、不起 lt。
   lt 子进程绑定 aione 生命周期，aione 重启后靠探测循环自动重连（隧道自身不做
   detached 跨重启存活）。
4. **自定义域名 = 子域名标签**：`myapp` → `myapp.<lt_domain_suffix>`，走 `lt --subdomain`。
   留空 = 服务器随机分配。

## 统一目标寻址

沿用 `auto_start_entries` 的 `(target_kind, target_id)` 模式：
- `action`：`target_id = command_id`（action_id）
- `pm2`：`target_id = pm2 进程 name`

映射按 `(target_kind, target_id, port)` 存储，跨 run 重启稳定。

## 数据库：新表 `port_tunnels`（加入 `MIGRATION_SQL`）

```sql
create table if not exists port_tunnels (
    target_kind text not null,      -- 'action' | 'pm2'
    target_id   text not null,
    port        integer not null,
    subdomain   text,               -- 子域名标签；null = 随机
    last_url    text,               -- 上次分配 URL（展示用）
    enabled     integer not null default 1,
    created_at  text not null,
    updated_at  text not null,
    primary key (target_kind, target_id, port)
);
```

DB 方法：`upsert_port_tunnel` / `get_port_tunnel` / `list_port_tunnels_for_target` /
`list_all_port_tunnels` / `update_port_tunnel_url` / `delete_port_tunnel`。

## 配置：`AppSettings` 新增

```rust
pub lt_host: String,               // 传给 --host，如 http://lt.cloudfame.com；空=lt 默认服务器
pub lt_domain_suffix: String,      // 如 lt.cloudfame.com，仅供前台预览 <label>.<suffix>
pub port_probe_interval_secs: u64, // 端口探测间隔，默认 5
```

## 后端模块

### `src/port_probe.rs`
- `listening_ports_by_pid()`：`ss -ltnpH` 解析 `pid -> Vec<u16>`（LISTEN 态 TCP）。
- `pgrp_of(pid)`：读 `/proc/<pid>/stat` 第 5 字段。
- `ports_for_roots(roots, &pid_ports, &pid_pgrp)`：端口归属 = 拥有 pid ∈ roots 或其
  pgrp ∈ roots（覆盖 setsid 进程组下的子进程）。
- 非 Linux：返回空，不报错。

### `src/tunnel.rs`（`PortManager`）
- 持有 `Arc<RwLock<AppConfig>>`、`Database`、`ActionRunManager`、`Pm2Manager` 克隆；
  `broadcast::Sender<PortsEvent>`；活跃 lt 子进程表 `(kind,id,port) -> child+state`。
- 探测循环（间隔取 settings）：收集运行中目标及其 root pids → 全局探测 → 每目标算端口
  → diff 后 per-target 广播 → 对配置端口起/停 lt。
- 起 lt：`lt --port P [--host H] [--subdomain S]`，解析 stdout `https?://\S+` 得 URL，
  写回 `last_url` 并广播。`lt` 不在 PATH → 错误态。
- 目标停止 / 端口消失 → 关对应 lt。

### `src/realtime.rs`
- 新增 topic `ports`。snapshot = 遍历运行目标产端口列表；delta = `PortsEvent`。

### `src/api.rs`
- `AppStateInner` 新增 `ports: PortManager`。
- 路由：
  - `GET  /api/port-tunnels?target_kind&target_id` 列配置
  - `PUT  /api/port-tunnels`（body: target_kind,target_id,port,subdomain?）设置/更新+起隧道
  - `DELETE /api/port-tunnels`（body 同上，不含 subdomain）取消+关隧道

## 前端

- `types.ts`：`PortTunnelState`、`PortInfo`、`TargetPorts`。
- `useRealtime.ts`：订阅 `ports` topic，按 target_id 建 map。
- `ActionCard`：端口徽章区。未配隧道端口带"分配域名"弹窗（实时预览
  `<label>.<lt_domain_suffix>`）；已起隧道端口显示可点 URL + 停止；错误态红色提示。
- pm2 卡片：同样的端口徽章区。
- settings 面板：`lt_host` / `lt_domain_suffix` / `port_probe_interval_secs` 输入。
- i18n：`web/src/i18n` 补中英文案。

## 非目标（v1）

- Windows 端口探测（降级为空）。
- UDP / 已连接态 socket。
- 完整自定义域名（仅子域名标签）。
- 隧道 detached 跨 aione 重启存活（改为重启后探测循环重连）。
