# Action 运行用户：系统凭据管理

本文档说明 aione-cli 新增的「Action 以其他 OS 用户身份运行」能力的部署、配置、安全边界。

## 能力概览

- 在「设置」页管理一组**凭据条目**（OS 用户名 + 密码 + 可选显示名）。
- 在 Action 表单中关联到一条凭据。
- 跑 Action 时，aione 服务进程在 spawn 子进程前调用 `setgroups → setgid → setuid`，把子进程切到凭据里指定的 OS 用户。
- 提供 Web UI 上的「验证密码」按钮（OS 层面校验：Linux 走 `su --login`，macOS 走 `dscl . -authonly`）。

## 部署要求

**aione 服务必须以 root 身份运行**才能使用本功能。当前默认安装（Linux systemd user instance / macOS LaunchAgent）下不会启用本功能。

要让本功能工作：

1. 用 root 启动 `aione serve`（或通过 systemd system unit / macOS LaunchDaemon 启动为 root）。
2. aione 启动时会**自动**在 `<home>/credentials.json` 维护凭据文件。
3. 写入凭据文件时强制设置权限 `0o600`；如果文件已存在且权限更宽，会自动收紧并打印 warning。

启动期检查：

- `credentials.json` 不存在 → 服务正常启动，凭据功能**禁用**，日志一行 warning。
- `credentials.json` 存在但凭据列表为空 → 服务正常启动，凭据功能**禁用**，日志一行 warning。
- `credentials.json` 包含凭据 + 服务以 root 启动 → 服务正常启动，凭据功能启用。
- `credentials.json` 包含凭据 + 服务以非 root 启动 → 服务 **panic**，并打印明确错误：
  ```
  aione serve must run as root when credentials are configured in <path>; remove the credentials or run as root (current euid = <uid>)
  ```
  这一行为防止「配置文件存在但 setuid 静默失效」的隐患。
- 非 root 服务不能通过 API 新增凭据；需以 root 启动后再配置。

## 文件位置与权限

`<home>` 沿用现有 `Paths::resolve`，与 `config.yaml` 同级：

- Linux 默认：`/root/.aione-cli/credentials.json`（root 跑时）
- macOS 默认：`/var/root/.aione-cli/credentials.json`

每次写入后权限强制为 `0o600`；读取时若权限 > `0o600`（更宽松），自动收紧并 warning。

## 平台支持

- **Linux**：完整支持。验证走 `su --login <user> -c 'echo AIONE_OK_<nonce>'` + piped stdin；setuid 走 `setgroups → setgid → setuid`。
- **macOS**：完整支持。验证走 `dscl . -authonly <user> <password>`；setuid 同上。
- **Windows**：**整块隐藏**——API 返回 404 / UI 不渲染 / Action 上的 `user_credential_id` 字段被忽略并打 warning。文档与代码同步：`SwitchUser` 模块在非 unix 下为 stub。

## 安全边界

1. **明文密码**：凭据条目中的 `password` 字段是明文。文件 `0o600` 是**唯一**防线。文档要求：部署方必须保证只有 root 可读 `<home>/credentials.json`。
2. **拒绝切到 root**：`user_credential_id` 指向 `username = "root"` 的凭据时，spawn 直接拒绝并返回「switching to root is not allowed」。这是一条硬性约束，覆盖所有调用方。
3. **拒绝静默回退**：任何 setuid 失败（用户不存在、setgroups 失败、`setuid` 系统调用失败、`geteuid` sanity check 失败）都会让 run 进入 `failed` 状态，不会静默回退到服务进程用户身份。
4. **last_verified_at 服务端写入**：客户端 PUT 时设置的 `last_verified_at` 会被服务端强制清空；只有 `verify` 接口成功时才会写回。
5. **凭据列表响应不回显密码**：GET `/api/settings/users` 把密码替换为 `password_set: bool`，原始密码不出现在任何 API 响应里。

## 常见错误

| 错误信息 | 含义 | 排查 |
| --- | --- | --- |
| `user credential not found: <uuid>` | Action 引用的 credential id 在 credentials.json 中不存在 | 编辑 Action 重新选择凭据；或重新添加凭据 |
| `user <name> not found` | 凭据里的 OS 用户名在本机不存在 | 确认 `getent passwd <name>` 能查到 |
| `switching to root is not allowed` | username 配置成了 `root` | 改用应用账号；root 跑 Action 的全部收益（避免 root-owned 文件）都会丧失 |
| `setuid requires root` | 服务不是 root 启动 | 见上「部署要求」 |
| `failed to switch to user <name>: <reason>` | `setuid`/`setgroups` 等系统调用失败 | 检查服务进程的 capability（容器内需要 `CAP_SETUID`+`CAP_SETGID`） |
| `verification timeout` | `su`/`dscl` 5 秒内未返回 | 检查 PAM/OpenDirectory 是否健康 |
| `Authentication failed: <reason>` | OS 拒绝密码 | 在终端用 `su <user>` 验证一遍 |

## API 速览

| Method | Path | 用途 |
| --- | --- | --- |
| GET | `/api/settings/platform` | 返回 `{platform, runtime_uid}`，UI 用来决定是否渲染本功能 |
| GET | `/api/settings/users` | 列出凭据，密码不回显 |
| PUT | `/api/settings/users` | 全量覆盖；body 必须含完整 `credentials` 列表 |
| DELETE | `/api/settings/users/:id` | 删除单条 |
| POST | `/api/settings/users/verify` | body：`{id?, username?, password}`；OS 层面校验 |

所有上述端点都走现有 auth middleware（`auth_token` 配置时需要 Bearer token）。

## 数据模型

`CommandDefinition.user_credential_id: Option<String>` —— UUID v4 引用一条凭据。`ActionRunRequest` **不**新增 user 字段（采用方案 A：Action 定义本身决定运行身份，运行时不可覆盖）。

`runs` 表新增 `user_username TEXT` 列，记录**实际**用到的 OS 用户名（不存密码、不存 UUID）。

## 未来扩展

- **system unit 安装支持**：`aione install --system` 写 `/etc/systemd/system/aione-cli.service`，免去手写 unit。
- **PAM 直连**：`/etc/shadow` 不可读的环境下用 `pam` crate 直接调 `pam_unix.so`，绕开 `su` 限制。
- **凭据轮转历史**：拆分 `password` 为 `password_history`，切换时优先选最新且通过验证的。
- **凭据分组 / 标签**：Action 下拉按 tag 过滤。
- **per-call 覆盖身份**：在 `ActionRunRequest` 加可选 `user_credential_id_override`，API 层做严格鉴权。
