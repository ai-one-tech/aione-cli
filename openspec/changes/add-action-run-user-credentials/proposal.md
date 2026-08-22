# 提案：Action 运行用户与系统凭据管理

## Why

当前 aione-cli 通过 `tokio::process::Command` 直接 spawn Action（`src/shell.rs:6`、
`src/command.rs:100`、`src/action.rs:303`），整条链上没有任何 `setuid` / `setgid`
调用。Action 进程始终以 **启动 `aione serve` 的 OS 用户** 身份运行。

在 root 部署场景下，运维希望 Action 可以用**普通应用账号**（如 `deploy`、`ops-alice`）
运行，避免每次都跑成 root、产生大量 root-owned 文件、扩大爆炸半径。同时，运维需要
一种简单方式：在一个 Action 上"绑定"一个身份，跑的时候自动切过去；并且在 Web UI 里
可以**验证这套凭据是否仍然有效**（如发现账号被禁用 / 密码过期 / 用户不存在）。

本次变更提供：

1. **凭据条目管理**：在 aione 自己的配置目录里单独维护一份「凭据条目列表」，每个条目
   包含 OS 用户名 + 密码（明文）。凭据条目 ID 用 UUID v4 解耦，方便以后扩展（多密码、
   备注、轮转历史等），不污染 Action / 命令定义。
2. **Action 关联用户**：`CommandDefinition.user_credential_id: Option<String>` 关联到
   凭据条目；运行时如果该字段不为空，且解析到凭据，服务进程在 spawn 前把 child 切换
   到凭据里的 OS 用户身份（`setgroups` → `setgid` → `setuid`）。
3. **凭据验证 API**：在 OS 层面校验用户名 + 密码是否仍然有效（POSIX 上调 `su -c 'true'` /
   `getpwnam`；具体方案在 D2 决策里展开）。
4. **运行安全门**：服务以 root 启动 + credentials 文件存在时才能使用 user 切换。
   非 root + credentials 文件存在 → panic，附带明确错误信息；非 root + 文件不存在 →
   warning，不破坏现有用户级 systemd unit 的部署。

**当前状态**：
- Action / Session 都以服务进程用户身份运行；
- 没有"运行身份"概念；
- 没有任何"凭据管理 / 验证"页面或 API。

**期望状态**：
- 设置页能管理若干凭据条目（增删 + 验证）；
- Action 表单里能选择"运行用户"（下拉，选项 = 已配置凭据）；
- 跑 Action 时，如果绑定了凭据，spawn 出的进程以凭据里的 OS 用户身份运行；
- 切换失败 / 用户不存在 / 密码错误有明确报错；
- Windows 平台下整套功能**完全隐藏**（不在 API、UI、设置里出现）。

## What Changes

### 配置：独立凭据文件

- 新增 `src/credentials.rs`：定义 `Credential { id: String, username: String, password: String }`
  和 `CredentialsFile { version: u32, credentials: Vec<Credential> }`。
- 凭据文件路径：`<config_dir>/credentials.json`，**与 settings 平级**（沿用
  `dirs::config_dir() + "aione/credentials.json"` 或 `~/.aione-cli/credentials.json`，
  与现有 `config.yaml` 解析路径保持一致，详见 D1）。
- 文件权限：`fs::write` 后 `set_permissions(0o600)`；加载时若权限 > 0o600 则强制收紧
  并 warning（避免明文密码被同机其他用户读）。
- 写策略：每次 PUT 全量覆盖；写前先写到 `credentials.json.tmp` 再 rename，避免并发
  写坏文件。

### 启动期 root 检查（仅 POSIX 启用）

- 在 `src/main.rs` 的 `serve(...)` 入口、`AppConfig` 加载完之后：
  - 若 `cfg!(unix)` 且 `credentials.json` 存在：必须 `libc::geteuid() == 0`，否则
    panic 并打印「aione serve must run as root when credentials file exists at
    <path>; remove the file or run as root」。
  - 若 `cfg!(unix)` 且 `credentials.json` 不存在：warning「user credential feature
    disabled (no credentials file)」。
  - 非 POSIX（Windows）：credentials.json **不被读取**；user 字段相关的 API /
    Action 字段一律按"未配置"处理。
- 这一行为**只**影响本次新增的 user 切换功能；现有"以服务进程用户跑 Action"的
  行为不变。

### Action 模型变更

- `src/config.rs:220` 的 `CommandDefinition` 新增字段：
  ```rust
  #[serde(default)]
  pub user_credential_id: Option<String>,
  ```
- `src/command.rs:14` 的 `ActionRunRequest` **不新增 user 字段**（采用方案 A：
  `CommandDefinition.user_credential_id` 直接生效，run-time 不覆盖）。
- DB schema（`runs` 表）新增 `user_username TEXT NULL` 列，记录**实际**用到的
  OS 用户名（脱敏：不存密码、不存 UUID）；历史查询时只看 `user_username`。
- 加载时若 `user_credential_id` 指向不存在的凭据（文件被改过），启动期 warning，
  Action 跑的时候返回 `user credential not found: <id>`。

### 进程身份切换（spawn 前 setuid）

- 在 `src/action.rs:303`（spawn shell 子进程处）前置一步：
  1. 拿到 `CommandDefinition.user_credential_id` 对应的 `Credential`；
  2. 通过 `nix::unistd::User::from_name(&cred.username)` 拿到目标 uid/gid；
  3. 用 `nix::unistd::getgrouplist(&cred.username, gid)` 拿到目标补充组列表；
  4. 通过 `std::os::unix::process::CommandExt::pre_exec` 注册一个闭包，在 child
     exec 前依次 `setgroups` → `setgid(gid)` → `setuid(uid)`；
  5. 顺序必须为 setgroups → setgid → setuid，否则 EAGAIN；
  6. 若 uid == 0：**显式拒绝**（不允许切到 root，防误操作 + 防前端被 XSS 后滥用）；
  7. 若 setuid 失败：返回 `failed` 状态、错误信息「failed to switch to user
     <name>: <reason>」，不静默回退；
  8. 环境变量 `HOME` / `USER` / `LOGNAME` 覆盖为目标用户的（从 `User::from_name`
     的 `dir` / `shell` 拿），`SHELL` 同理；其余 env 透传。
- Windows：不实现 setuid；`user_credential_id` 在 Windows 上**不生效**（spawn 仍
  按当前用户运行）+ warning 一行「user switching is not supported on Windows」。

### 新增 API（全部需鉴权，复用现有 auth middleware）

| Method | Path | 作用 | 平台 |
| --- | --- | --- | --- |
| GET | `/api/settings/users` | 列出凭据条目；密码不回显（`password_set: bool`） | POSIX only |
| PUT | `/api/settings/users` | 全量覆盖条目列表；body 须含明文密码 | POSIX only |
| DELETE | `/api/settings/users/:id` | 删除单条 | POSIX only |
| POST | `/api/settings/users/verify` | body `{id?, username?, password?}`：在 OS 层面校验 | POSIX only |
| GET | `/api/settings/platform` | 返回 `{platform: "linux"\|"macos"\|"windows", runtime_uid: u32}` | 全部 |

- 在 Windows 上，前 4 个路由返回 `404` 或 `501`；前端用 `/api/settings/platform`
  决定是否渲染用户管理区块。
- 验证 API（`/verify`）的实现见 D2。

### Web UI 改动

- `web/src/components/SettingsPanel.tsx`（或类似文件）新增"用户管理"区块：
  - 仅在 `GET /api/settings/platform` 返回 linux/macos 时渲染；
  - 列表：用户名 / 密码 input（带"显示密码"切换）/ 验证按钮 / 删除按钮 / 新增按钮；
  - 顶部一行 status banner：如果 `runtime_uid != 0` 显示「凭据管理不可用：aione
    不是 root 启动」（即便 credentials 文件不存在 / 已配置，都提示），保证用户
    能立刻看出为什么 user 切换没生效。
- `web/src/features/actions/ActionFormDialog.tsx`：新增"运行用户"下拉，选项 =
  `GET /api/settings/users` 的列表 + "（默认 = 服务进程用户）"；空选项代表不
  切换（保持现状）。
- i18n：新增几把钥匙复用现有 `t()`，文案集中在 `web/src/i18n/zh.ts` / `en.ts`。

### 文档

- `docs/agents/` 下新增 `user-credentials.md`：说明 root 部署要求、credentials.json
  路径、`0o600` 权限含义、Windows 隐藏行为、如何验证凭据。
- README 不强求（只更新英文 / 中文 README 里关于 Action 那一段，简短一句）。

## Design 决策摘要

（详见 `design.md`）

- D1. 凭据文件路径：与 settings 同级，复用 `Paths::resolve` 已有的 `home` 派生态。
- D2. 凭据验证：用 `su --login <user> -c 'echo AIONE_OK'` + timeout，配合
  `/etc/shadow` 不可读时回退到 PAM（`pam_unix.so` via `libpam`）。macOS 用
  `dscl . -authonly <user> <password>` 走 DirectoryServices。
- D3. id 格式：UUID v4（`uuid` crate 已有依赖可能，没有则加）。
- D4. 拒绝切到 root：uid == 0 → 拒绝。
- D5. 不加 `allowed_users` 白名单（用户明确不要）。
- D6. API 鉴权：复用现有 auth middleware，不单独加。

## 非目标

- 不在本次实现"按调用方身份运行 Action"（即不引入 sudo token / per-user auth）；
- 不做密码轮转 / 历史 / 多密码；
- 不做 GUI 之外的"远程用户管理"（不做 LDAP / 集中凭据）；
- 不改 Linux systemd unit 安装路径（不引入 system unit 的 `--system` flag），
  本次仅在文档里说明"要使用 user 切换，请用 root 启动 `aione serve`"。

## Risks / Trade-offs

| 风险 | 缓解 |
|---|---|
| 凭据明文落盘 → 同机其他用户可读 | `chmod 0o600` + 启动期权限收紧 + 文档提醒 |
| 前端 XSS 后可让服务 setuid 到任意非 root OS 用户 | 仅暴露"已配置凭据"下拉，不接受任意字符串；新加 user 必须调 PUT，且密码需重新输入 |
| 服务以非 root 启动但 credentials.json 存在 | 启动期 panic + 明确报错；不静默回退 |
| macOS 上 `dscl` 行为差异（旧版本 OpenDirectory 配置） | verify 接口返回详细 reason（exit code / stderr 摘要），UI 弹错误 |
| `setuid` 后进程无法再回到 root 调诊断 / DB | spawn 前切换；服务进程的"主流程"路径不变（仍以 root 跑 axum） |
| `getgrouplist` 失败 | 退而只 setprimary gid（warning 一条），不阻塞 run |
| UUID 重复（极小概率） | PUT 时去重检查；冲突时返回 400 |
| Credentials 文件被并发写损坏 | 写前 tmp + rename；启动期加载若解析失败报错但服务继续运行（按"未配置"处理 + warning） |

## Future Work

以下能力本次**不**实现，但为未来变更留好接口：

- **system unit 安装支持**：`aione install` 加 `--system` flag，写 `/etc/systemd/system/aione-cli.service`，
  方便不愿手动编写 unit 的运维者。当前文档里已说明"要使用 user 切换，请用 root 启动 `aione serve`"。
- **PAM 直连**：`/etc/shadow` 不可读的环境（如容器 / 受限 shell）下，`su` 路径不可用；
  未来可引入 `pam` crate 直接调 `pam_unix.so` 做兜底。当前仅 `su` + `dscl` 两路。
- **凭据轮转历史**：当前 `Credential.password` 单字段；未来可拆为 `password_history: Vec<PasswordEntry>`
  + 主用 `password`，并在切换时优先选最新且验证通过的。
- **凭据分组 / 标签**：未来可加 `tags: Vec<String>`，Action 下拉支持按 tag 过滤。
- **per-call 覆盖身份**：本次采用方案 A（Action 自己决定身份），未来如需"调试时临时换身份"，
  可在 `ActionRunRequest` 加可选 `user_credential_id_override` 字段并在 API 上做严格鉴权。
