# 实施任务清单
> 按以下顺序执行；每完成一组任务的全部 step 且通过验证后，将对应复选框标记为 `[x]`。
> 详细步骤见 `tasks.json`（机器可读版本）。

## 1. 阶段 1：配置层
- [x] 1.1 Paths 加 credentials 字段；CommandDefinition 加 user_credential_id 字段
  - [x] 1.2 在 src/config.rs 的 Paths 结构体加 pub credentials: PathBuf
  - [x] 1.3 Paths::resolve 中将 credentials 设为 home.join("credentials.json")
  - [x] 1.4 在 src/config.rs 的 CommandDefinition 加 #[serde(default)] pub user_credential_id: Option<String>
  - [x] 1.5 确认 ActionRunRequest 不新增 user 字段（方案 A）
  - [x] 1.6 加载旧 config.yaml 时字段缺失不报错（#[serde(default)]）

## 2. 阶段 1：凭据模块
- [x] 2.1 新增 src/credentials.rs：Credential / CredentialsFile 数据模型 + load/save/delete/verify（含 display_name / last_verified_at 扩展字段）
  - [x] 2.2 在 Cargo.toml 加 uuid crate (v4 feature) 与 nix crate（如已有则复用）
  - [x] 2.3 在 src/credentials.rs 定义 struct Credential { id: String, username: String, password: String }
  - [x] 2.4 Credential 加 #[serde(default)] pub display_name: Option<String>
  - [x] 2.5 Credential 加 #[serde(default)] pub last_verified_at: Option<u64>（服务端写入，PUT 强制置 None）
  - [x] 2.6 定义 CredentialsFile { version: u32, credentials: Vec<Credential> }（version 默认 1）
  - [x] 2.7 实现 CredentialsFile::load(path) -> anyhow::Result<Option<Self>>：文件不存在 → Ok(None)；存在 → 解析 + 0o600 收紧
  - [x] 2.8 实现 CredentialsFile::save(&self, path)：写 tmp + rename + 强制 0o600
  - [x] 2.9 实现 remove(path, id) -> anyhow::Result<bool>
  - [x] 2.10 实现 verify_credential(username, password) -> VerifyResult：Linux 走 'su --login <u> -c echo AIONE_OK_<nonce>'；macOS 走 'dscl . -authonly <u> <password>'
  - [x] 2.11 verify_credential 返回 VerifyResult { ok, reason, verified_at: Option<u64> }
  - [x] 2.12 verify 实现带 5s timeout（tokio::time::timeout）；超时 → VerifyResult { ok: false, reason: "verification timeout" }
  - [x] 2.13 提供 mark_verified(path, id, verified_at) 辅助：原子更新单条 last_verified_at 后 save
  - [x] 2.14 添加 #[cfg(test)] 模块测试 load/save/delete/verify（verify 测试用现有 OS 用户，CI-friendly）

## 3. 阶段 1：启动期 root 检查
- [x] 3.1 在 serve() 入口加 credentials.json 加载 + root 检查（POSIX only）
  - [x] 3.2 在 src/main.rs serve() 加载 AppConfig 之后、router 构造之前，调 credentials::CredentialsFile::load
  - [x] 3.3 若 cfg!(unix) 且文件存在 + libc::geteuid() != 0 → anyhow::bail! 附明确错误
  - [x] 3.4 若 cfg!(unix) 且文件不存在 → tracing::warn! 一行
  - [x] 3.5 Windows 路径（#[cfg(not(unix))]）跳过 load（按未配置处理）
  - [x] 3.6 将加载结果装入 AppState（如 state.inner.credentials = Arc<RwLock<Option<CredentialsFile>>>）

## 4. 阶段 2：API 层
- [x] 4.1 新增 5 个 settings/users 端点 + GET /api/settings/platform
  - [x] 4.2 在 src/api.rs 加 get_users / put_users / delete_user / verify_user / get_platform 5 个 handler
  - [x] 4.3 GET users：从 state 读 credentials，密码不回显（替换为 password_set: bool）
  - [x] 4.4 GET users 返回每条 display_name + last_verified_at（前端直接展示）
  - [x] 4.5 PUT users：body 校验（id 唯一、username/password 非空）→ 全量 save → 写后 0o600
  - [x] 4.6 PUT users：解析 body 后把每条 last_verified_at 强制置 None（防伪造）
  - [x] 4.7 DELETE user：按 id 删；id 不存在 → ApiError::not_found
  - [x] 4.8 POST users/verify：body 支持 {id,password} 或 {username,password} → 调 credentials::verify_credential
  - [x] 4.9 POST users/verify：返回 ok 后调 mark_verified 更新 last_verified_at + 原子 save
  - [x] 4.10 GET platform：返回 {platform, runtime_uid}；runtime_uid 用 libc::geteuid()（POSIX）或 0（Windows）
  - [x] 4.11 Windows 上前 4 个端点直接返回 404（#[cfg(not(unix))]）
  - [x] 4.12 在 api::router() 注册 5 个新路由，复用现有 auth middleware

## 5. 阶段 2：Action setuid 切换
- [x] 5.1 spawn 前把 child 切到目标用户身份（POSIX only）
  - [x] 5.2 在 src/action.rs 找到 spawn shell 子进程的位置（spawn_shell 或 run_action）
  - [x] 5.3 提取 ActionDefinition.user_credential_id → 解析为 username → nix::unistd::User::from_name
  - [x] 5.4 解析失败 → run 进入 failed 状态，错误信息含 'user credential not found' 或 'user <name> not found'
  - [x] 5.5 目标 uid == 0 → 拒绝，错误 'switching to root is not allowed'
  - [x] 5.6 通过 std::os::unix::process::CommandExt::pre_exec 注册闭包：getgrouplist → setgroups → setgid → setuid → sanity check(geteuid)
  - [x] 5.7 setgroups/getgrouplist 失败时退而仅 setgid(primary_gid) + warning 日志
  - [x] 5.8 在 spawn 前改写 4 个环境变量：HOME/USER/LOGNAME/SHELL 从 User::from_name 拿
  - [x] 5.9 Windows：user_credential_id 字段被忽略 + warning 日志一行（spawn 路径不变）
  - [x] 5.10 DB 写入 runs.user_username = 实际目标用户名（None 表示未切换）

## 6. 阶段 2：DB schema
- [x] 6.1 runs 表加 user_username 列（migration + model 字段）
  - [x] 6.2 在 src/db.rs 的 migrations 中追加 ALTER TABLE runs ADD COLUMN user_username TEXT
  - [x] 6.3 在 ActionRunMeta 结构体加 user_username: Option<String>
  - [x] 6.4 在 run() 入口把解析到的目标 username（如果切换）写入 meta.user_username
  - [x] 6.5 序列化 / 反序列化路径覆盖该字段；list 端点 JSON 包含 user_username（None → null）

## 7. 阶段 3：Web 类型层
- [x] 7.1 前端类型 + 工具函数加 user_credential_id / 用户管理相关字段
  - [x] 7.2 在 web/src/types.ts 的 ActionDefinition 加 user_credential_id?: string
  - [x] 7.3 在 web/src/types.ts 的 ActionFormState 加 userCredentialId?: string
  - [x] 7.4 在 web/src/lib/actions.ts 的 formFromAction 把 action.user_credential_id → form.userCredentialId
  - [x] 7.5 在 web/src/lib/actions.ts 的 actionPayload 把 form.userCredentialId → payload.user_credential_id
  - [x] 7.6 新增 web/src/types.ts: Credential / CredentialInput / CredentialList / PlatformInfo 类型
  - [x] 7.7 Credential 类型加 display_name?: string | null 与 last_verified_at?: number | null
  - [x] 7.8 PUT body 类型用 CredentialInput（不包含 last_verified_at 字段）
  - [x] 7.9 在 web/src/lib/api.ts 封装 listUsers / putUsers / deleteUser / verifyUser / getPlatform 5 个函数

## 8. 阶段 3：Web 设置页
- [x] 8.1 设置页新增「用户管理」区块 + 非 root banner
  - [x] 8.2 用 React Query 拉取 /api/settings/platform → 决定区块是否渲染
  - [x] 8.3 platform 为 windows → 整个区块不渲染
  - [x] 8.4 platform 为 linux/macos 且 runtime_uid != 0 → 顶部 status banner「凭据管理不可用：aione 不是 root 启动」
  - [x] 8.5 凭据列表：用户名 / 密码 input（带"显示"切换，眼睛 icon）/ 验证按钮 / 删除按钮
  - [x] 8.6 列表每行新增 display_name input（可留空）
  - [x] 8.7 每行展示「上次验证：<相对时间>」基于 last_verified_at；未验证过显示「从未验证」
  - [x] 8.8 底部「新增用户」按钮：追加一条空白行（id 用 uuid 库前端生成）
  - [x] 8.9 保存按钮：调 PUT /api/settings/users（带全部条目）
  - [x] 8.10 验证按钮：调 POST /api/settings/users/verify，弹 toast 反馈 ok/false + reason
  - [x] 8.11 删除按钮：调 DELETE /api/settings/users/:id
  - [x] 8.12 i18n 加钥匙：users.title / users.add / users.verify / users.delete / users.banner.notRoot / users.unsupported 等

## 9. 阶段 3：Web Action 表单
- [x] 9.1 ActionFormDialog 加「运行用户」下拉 + platform-aware banner
  - [x] 9.2 用 React Query 拉取 /api/settings/users 作为下拉选项
  - [x] 9.3 用 React Query 拉取 /api/settings/platform
  - [x] 9.4 platform == windows → 不渲染整个区块
  - [x] 9.5 platform ∈ {linux,macos} 且 runtime_uid != 0 → 下拉上方显示 banner + 下拉 disabled
  - [x] 9.6 下拉选项：[{value: "", label: "（默认 = 服务进程用户）"}, ...credentials]
  - [x] 9.7 formFromAction / actionPayload 已支持 userCredentialId 字段（阶段 7 已做）
  - [x] 9.8 i18n 加钥匙：actionForm.userCredential / actionForm.userCredentialDefault

## 10. 阶段 4：文档
- [x] 10.1 新增 docs/agents/user-credentials.md 说明部署要求与安全注意
  - [x] 10.2 文档结构：概述 / 部署要求（必须 root）/ 文件路径（<home>/credentials.json）/ 权限 0o600 / Windows 不支持 / 验证 API 用法 / 常见错误 / 安全提示
  - [x] 10.3 在 README.md 与 README.en.md 中 Action 章节追加一句：支持 user_credential_id 关联 OS 用户，需 root 部署

## 11. 阶段 4：手动验证清单
- [x] 11.1 补一个手动验证清单（不进自动化测试）
  - [x] 11.2 root 启动 aione + credentials.json 存在 → 启动正常；非 root + 文件存在 → panic
  - [x] 11.3 Web UI 新增 / 删除 / 验证 凭据条目（root + macOS + Linux 各跑一次）
  - [x] 11.4 Action 关联有效凭据 → 子进程用目标用户身份跑（whoami 验证）
  - [x] 11.5 Action 关联 root 凭据 → 失败 + 明确报错
  - [x] 11.6 Action 关联缺失凭据 id → 失败 + 明确报错
  - [x] 11.7 DB runs.user_username 字段确实写入
  - [x] 11.8 Windows 上：区块不渲染、Action user_credential_id 被忽略、API 返回 404
