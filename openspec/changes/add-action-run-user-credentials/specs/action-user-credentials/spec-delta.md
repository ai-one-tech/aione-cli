# 规范差异：Action 运行用户（POSIX）

本文件包含对 `spec/specs/action-run/spec.md` 与 `spec/specs/action-config/spec.md`
的规范变更。本次变更仅影响 POSIX 平台（Linux / macOS）。

## ADDED 需求

### Requirement: Action 关联凭据条目（POSIX）

`CommandDefinition` SHALL 支持一个可选字段：

```
user_credential_id: Option<String>  // 凭据条目 UUID v4
```

WHEN `user_credential_id` 指向一个**已存在**的凭据条目,
且服务进程以 root (uid 0) 运行,
且目标 uid **不为 0**,
THEN 系统 SHALL 在 spawn Action shell 子进程前，把子进程切换为该凭据里
`username` 对应的 OS 用户身份（`setgroups` → `setgid` → `setuid` 顺序），
并覆盖环境变量 `HOME` / `USER` / `LOGNAME` / `SHELL` 为该用户的值。

#### Scenario: 绑定有效凭据，正常切换
GIVEN `CommandDefinition.user_credential_id = "<uuid-of-cred-for-deploy>"`
AND 该凭据条目存在且 `username = "deploy"`、`password = "..."`
AND 系统上有 OS 用户 `deploy`
AND 服务以 root 运行
WHEN 用户触发 Action run
THEN 子进程以 uid = deploy 运行（可通过 `id -u` 或 `whoami` 在 stdout 验证）
AND 子进程 `HOME` = `deploy` 的家目录

#### Scenario: 凭据 id 不存在
GIVEN `CommandDefinition.user_credential_id = "<missing-uuid>"`
AND credentials.json 中无该 id
WHEN 用户触发 Action run
THEN run 状态进入 `failed`
AND 错误信息含 `user credential not found: <id>`
AND **不**静默回退到服务进程用户身份

#### Scenario: 目标 uid = 0
GIVEN `CommandDefinition.user_credential_id` 指向凭据 `username = "root"`
WHEN 用户触发 Action run
THEN run 状态进入 `failed`
AND 错误信息含 `switching to root is not allowed`
AND **不**执行 setuid

#### Scenario: 服务以非 root 运行
GIVEN 服务以非 root (uid ≠ 0) 启动
AND credentials.json 存在
WHEN 服务尝试 spawn 该 Action
THEN run 状态进入 `failed`
AND 错误信息含 `setuid requires root`

#### Scenario: Windows 平台
GIVEN 服务运行在 Windows
AND `CommandDefinition.user_credential_id` 已设置
WHEN 用户触发 Action run
THEN 子进程仍以服务进程用户身份运行（不变更）
AND 服务日志中记录一行 warning：`user switching is not supported on Windows`

---

### Requirement: 拒绝静默回退

WHEN 服务在 spawn 前尝试切换用户身份时遇到任何错误（`getpwnam` 失败、
`getgrouplist` 失败、`setuid` 失败、`geteuid` sanity check 失败），
系统 SHALL **不**静默回退到服务进程用户身份。

#### Scenario: getpwnam 失败
GIVEN `user_credential_id` 指向凭据 `username = "ghost-user"`
AND 系统上不存在该 OS 用户
WHEN 用户触发 Action run
THEN run 状态进入 `failed`
AND 错误信息含 `user <ghost-user> not found`

#### Scenario: setuid 失败
GIVEN 服务以 root 运行
AND `user_credential_id` 指向有效凭据
WHEN `setuid` 系统调用失败（沙箱 / seccomp 限制等）
THEN run 状态进入 `failed`
AND 错误信息含 `failed to switch to user <name>: <errno reason>`

---

### Requirement: 补充组加载失败时的降级

WHEN 服务尝试为目标用户加载 supplementary groups（`getgrouplist`）失败，
系统 SHALL 仅 setprimary gid（`setgid(primary_gid)`），并记录一条 warning
`failed to load supplementary groups for <user>: <reason>`。

#### Scenario: 无补充组的用户
GIVEN 凭据 `username = "nobody"`
AND 该用户在系统上无 supplementary groups
WHEN 用户触发 Action run
THEN 子进程仍能正常启动（仅 setprimary gid 即可）
AND warning 日志 1 行

---

### Requirement: 环境变量改写（仅这 4 个）

WHEN 服务在 setuid 之前,
系统 SHALL 改写以下 4 个环境变量为目标用户的值（来自 `User::from_name`）：

- `HOME` ← `User.dir`
- `USER` ← `username`
- `LOGNAME` ← `username`
- `SHELL` ← `User.shell`

其他环境变量（Action 自己的 env / cwd / 服务启动时设置的 env）按现状透传。

#### Scenario: HOME 改写
GIVEN 凭据 `username = "deploy"`
AND `deploy` 家目录 = `/home/deploy`
WHEN Action run 启动
THEN 子进程 `$HOME` = `/home/deploy`
AND 不影响 Action 显式设置的其它 env 键

---

### Requirement: ActionRunRequest 不携带 user 覆盖字段

`ActionRunRequest` SHALL **不**新增 user 字段。
本次采用"CommandDefinition.user_credential_id 直接生效"的方案 A，
运行时**不**允许通过 API 覆盖身份。

#### Scenario: API 不接受 user 字段
WHEN 客户端 POST `PUT /api/action-runs` body 含 `user: "..."`
THEN 该字段被忽略（按方案 A 行为）

---

### Requirement: Action 表单的非 root banner

WHEN 客户端（Web UI）渲染 Action 表单的「运行用户」下拉,
系统 SHALL 先调 `GET /api/settings/platform` 决定下方的渲染：

- `platform = "windows"` → 整个「运行用户」区块不渲染；
- `platform ∈ {linux, macos}` 且 `runtime_uid = 0` → 正常渲染下拉，无 banner；
- `platform ∈ {linux, macos}` 且 `runtime_uid ≠ 0` → 下拉**上方**显示 banner
  `凭据功能不可用：aione 不是 root 启动（当前 uid = <n>）`，
  AND 下拉**禁用** + 灰显。

#### Scenario: Windows 下不渲染区块
GIVEN `platform = "windows"`
WHEN 客户端渲染 Action 表单
THEN 表单不含「运行用户」区块

#### Scenario: 非 root 启动时下拉禁用
GIVEN `platform = "linux"`、`runtime_uid = 1000`
WHEN 客户端渲染 Action 表单
THEN banner 显示「aione 不是 root 启动（当前 uid = 1000）」
AND 下拉 disabled + 灰显
