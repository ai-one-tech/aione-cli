# 设计文档：Action 运行用户与系统凭据管理

## D1. 凭据文件路径

**选择**：`credentials.json` 与 `config.yaml` 同级，复用现有 `Paths` 解析逻辑。

```
~/.aione-cli/
  config.yaml
  credentials.json   ← 新增
  aione.sqlite
```

**理由**：
- `src/config.rs:18` 的 `Paths::resolve` 已经把 `home = dirs::home_dir() + ".aione-cli"`，
  `config = home.join("config.yaml")`。新加 `credentials = home.join("credentials.json")`，
  零新增依赖；
- 服务以 root 跑时，`home = /root/.aione-cli`，权限自然收紧到 root-only；
- 服务以非 root 跑时，`home = <user>/.aione-cli`，自然落在用户家目录里——但因为
  D4 的"非 root + 文件存在 → panic"，这条路径不会真的工作，符合预期。

**实现**：
```rust
pub struct Paths {
    pub home: PathBuf,
    pub config: PathBuf,
    pub database: PathBuf,
    pub credentials: PathBuf,   // 新增
}

impl Paths {
    pub fn resolve(...) -> anyhow::Result<Self> {
        Ok(Self {
            // ...
            credentials: home.join("credentials.json"),
        })
    }
}
```

写文件后立即 `fs::set_permissions(&path, 0o600)`；启动加载时若权限不是 0o600 收紧 +
warning「credentials file had mode <orig>; tightened to 0600」。

## D2. 凭据验证：POSIX

**Linux**：用 `su --login <user> -c 'echo AIONE_OK_<nonce>'` 调系统认证。

```
Command::new("su")
    .args(["--login", "<user>", "-c", "echo AIONE_OK_<random>"])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
```

- 通过 `ChildStdin` 写密码（`su` 会从 tty 读密码，piped stdin 时 `su` 自动切到
  非交互模式从 stdin 读）；
- 设 timeout 5s（`tokio::time::timeout`），超时 = 失败；
- 期望 stdout 含 `AIONE_OK_<nonce>`：含 → ok，否则失败；
- 不在 stderr 里返回密码原文，只返回 exit code + stderr 第一行（≤ 256 字节）。

**Linux 备选（`/etc/shadow` 不可读时回退）**：用 `pam` crate 直接调 `pam_unix.so`。
本次先实现 `su` 这条路径；如果未来 `su` 被锁定再切 PAM。

**macOS**：用 `dscl . -authonly <user> <password>`：
- `dscl` exit 0 → 凭据有效；
- exit 256 + stderr 含「Authentication failed」 → 凭据无效；
- exit 69 / 其他 → 错误（带 stderr）。

**为什么不直接读 `/etc/shadow`**：
- `/etc/shadow` 通常 0640 + `root:shadow`，aione 服务是 root 可以读；
- 但比对 hash 的代码复杂（要重新实现 crypt(3)）；`su` 一行命令搞定且 100% 复用
  系统 PAM 配置（密码过期 / 锁定 / nsswitch 都自然处理）。

**为什么不直接 `unix::unistd::auth::authenticate`**：
- 当前 tokio / nix 没暴露稳定的 PAM 绑定；调 `su` 是最简单且 100% 走系统策略的路径。

## D3. id 格式：UUID v4

**选择**：`uuid::Uuid::new_v4()` 生成，序列化为 hyphenated string。

**理由**：
- 用户明确选 UUID；
- 与数据库其他 id 风格一致（避免引入新编码规则）；
- 调试 / log 时容易识别（"cred-001" vs "550e..."）。

**依赖**：`uuid` crate 加 `v4` feature；如果项目里已有 `uuid` 依赖则复用。

**边界**：
- PUT 时去重（同 id 出现两次返回 400）；
- DB / Action 关联存的就是这个 string，跨重启稳定。

## D4. 拒绝切到 root

**选择**：`nix::unistd::Uid::from_name(...).is_root()` 显式拒绝。

**理由**：
- 用户明确不要 `allowed_users` 白名单 → 前端 XSS 后能让服务切到 root 是真的风险；
- 切换到 root 等价于放弃本次变更的全部安全收益（"用普通账号跑 Action"）；
- 即便误配 `user_credential_id` 指向 `username="root"`，也要 fail-fast。

**实现**：spawn 前 if `target_uid == 0` → 返回 `failed` 状态 + 错误信息
「switching to root is not allowed」。

## D5. 不加 `allowed_users` 白名单

**理由**：用户明确不要。

**残留风险**：见 Risks 表。前端 XSS 后可以让服务切到任意**非 root** OS 用户（如
`daemon`、`nobody`）。这通常不是大问题（这些账号权限有限），文档里会说明。

## D6. API 鉴权

**选择**：复用现有 `auth_middleware`（基于 `auth_token`）。本次不加新鉴权机制。

**理由**：
- 现有所有 `/api/*` 端点（除少数显式公开的）都走 auth；
- 新增的 5 个端点自动跟随——配置了 `auth_token` 时必须带 Bearer；
- 凭据本身能切到 root 才有杀伤力，本次变更**显式拒绝切到 root**，所以"未鉴权的
  凭据查看"风险主要是密码泄漏（密码不回显，只回 `password_set: bool`），可控。

## D7. setuid 顺序与异常路径

**顺序**（必须在 `pre_exec` 闭包内，exec 之前）：

```rust
#[cfg(unix)]
unsafe {
    // 1. setgroups (drop 所有 supplementary groups)
    let groups = getgrouplist_for(username)?;
    libc::setgroups(groups.len(), groups.as_ptr());
    // 2. setgid
    libc::setgid(gid);
    // 3. setuid
    libc::setuid(uid);
    // 4. sanity check: getuid() 应当返回 uid
    if libc::geteuid() != uid { return Err(...); }
}
```

- 顺序错了会 EAGAIN（man credentials(7)）；
- sanity check 在 child 里，失败返回 `errno`-mapped error，spawn 失败；
- `getgrouplist_for` 失败（用户没有 supplementary groups）→ 退而仅
  `setgid(primary_gid)`，warning 一行 `failed to load supplementary groups: <e>`。

## D8. 环境变量改写

**只改这 4 个**（避免大改）：
- `HOME` = `User::from_name(user).dir`；
- `USER` = `user`；
- `LOGNAME` = `user`；
- `SHELL` = `User::from_name(user).shell`。

其余 env（cwd / Action 自己的 env / 服务启动时设置的 env）按现状透传。

**理由**：下游 shell / 脚本依赖 HOME 找 `~/.bashrc`、`~/.profile`，不覆盖会拿到
root 的 home，所有相对路径错乱。

## D9. Windows 行为

- `credentials.json` **不被读取**（即不存在也无影响，存在也忽略 + warning 一行）；
- `CommandDefinition.user_credential_id` 字段在 Windows 上**不生效**（spawn 仍
  按服务进程用户跑）+ warning 一行；
- 5 个新增 API 在 Windows 上返回 `404`；
- 前端 `GET /api/settings/platform` 返回 `windows` → 用户管理区块不渲染。

## D10. 加载顺序与服务启动流程

```
serve() 入口
  ↓
加载 config.yaml
  ↓
加载 credentials.json (POSIX only)
  - 不存在 → warning, runtime_uid_is_root = None
  - 存在但 !root → panic
  - 存在且 root → 0o600 收紧 (warn), runtime_uid_is_root = Some(true)
  ↓
axum 启动，router 注册 5 个新端点（POSIX only）
```

## D11. 现有代码改动面

| 文件 | 改动 |
|---|---|
| `src/config.rs` | `Paths` 加 `credentials` 字段 |
| `src/main.rs` | 启动期加载 + root 检查 |
| `src/credentials.rs` | **新增模块**：`Credential`、`CredentialsFile`、load/save/verify |
| `src/action.rs` | spawn 前 setuid（POSIX cfg gate） |
| `src/api.rs` | 5 个新 handler + router 注册 |
| `src/db.rs` | `runs` 表加 `user_username` 列 + migration |
| `web/src/types.ts` | `ActionDefinition` 加 `user_credential_id` |
| `web/src/lib/actions.ts` | `actionPayload` / `formFromAction` 加该字段 |
| `web/src/features/actions/ActionFormDialog.tsx` | 用户下拉 |
| `web/src/features/settings/SettingsPanel.tsx` | 用户管理区块 |
| `web/src/lib/api.ts` | 5 个新 API 封装 |
| `web/src/i18n/zh.ts` / `en.ts` | 新文案钥匙 |
| `Cargo.toml` | `nix`、`uuid`（如有缺）、`tokio` 已有 |
| `docs/agents/user-credentials.md` | **新增文档** |

---

## D12. Credential 扩展字段

**选择**：在 `Credential` 结构体上加两个可选字段：

```rust
pub struct Credential {
    pub id: String,                       // UUID v4
    pub username: String,                 // OS 用户名
    pub password: String,                 // 明文
    pub display_name: Option<String>,     // 新增：可读标签（Web UI 显示用）
    pub last_verified_at: Option<u64>,    // 新增：上一次 verify 成功的时间戳（Unix 秒）
}
```

**理由**：
- `display_name`：运维可能同时管多台机器的 deploy 账号；用 `display_name = "生产-部署"`
  比直接展示 OS 用户名可读。Web UI 列表里**优先**显示 `display_name`，未设置时 fallback
  到 `username`。
- `last_verified_at`：每次 `verify_credential` 返回 ok 时更新；UI 显示成"上次验证：2 分钟前"。
  字段是 **server-managed** —— 客户端 PUT 不能直接改这个字段（PUT 时强制置 None，
  再由下一次 verify 写入），避免前端伪造。

**实现**：
- `CredentialsFile` 序列化时这两个字段都 `#[serde(default)]`，缺字段视作 None；
- `verify_credential` 返回 `VerifyResult { ok, reason, verified_at: Option<u64> }`，
  调用方（API handler）拿到后遍历该凭据，把 `last_verified_at = Some(verified_at)` 写回磁盘；
- GET `/api/settings/users` 返回每条带 `display_name`、`last_verified_at`，UI 直接展示。

---

## D13. Action 表单的非 root banner

**选择**：在 Action 表单的"运行用户"下拉**正上方**也加一个状态 banner，复用 `GET /api/settings/platform`：

- `platform ∈ {linux, macos}` 且 `runtime_uid == 0` → 不显示 banner；
- `platform ∈ {linux, macos}` 且 `runtime_uid != 0` → 显示 banner「凭据功能不可用：aione 不是
  root 启动（当前 uid = <n>）」，下拉**禁用** + 灰显；
- `platform == windows` → 整个"运行用户"区块不渲染（保持 D9 行为）。

**理由**：用户管理页加 banner 是一半，Action 表单加另一半是另一半——否则用户在 Action 表单里
看到一个空下拉，跑去用户管理页发现没法操作，体验割裂。
