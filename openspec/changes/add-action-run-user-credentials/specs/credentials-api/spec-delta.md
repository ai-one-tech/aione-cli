# 规范差异：用户凭据 API 与文件

本文件包含对 `spec/specs/settings-api/spec.md` 的规范变更。本次变更仅影响
POSIX 平台（Linux / macOS）。

## ADDED 需求

### Requirement: 凭据文件路径与权限

系统 SHALL 在以下路径维护 `credentials.json`：

```
<home>/credentials.json
```

其中 `<home>` 与 `config.yaml` 的解析路径一致（即 `dirs::home_dir() + ".aione-cli"`，参见 `src/config.rs::Paths`）。

文件 SHALL 在每次写入后具备 `0o600` 权限。
加载时若权限 > `0o600`（更宽松），系统 SHALL 收紧到 `0o600` 并记录 warning。

#### Scenario: 写入后权限为 0o600
GIVEN 服务进程以 root 运行
WHEN 客户端调 `PUT /api/settings/users` 成功
THEN 文件 `credentials.json` 权限 = `0o600`

#### Scenario: 加载时收紧权限
GIVEN `credentials.json` 当前权限 = `0o644`
WHEN 服务启动并加载该文件
THEN 文件权限被改为 `0o600`
AND warning 日志：`credentials file had mode 0o644; tightened to 0600`

---

### Requirement: 启动期 root 检查（仅 POSIX）

WHEN 服务以 POSIX 平台启动,
系统 SHALL 检查 `<home>/credentials.json` 是否存在：

- **存在 + 非 root (uid ≠ 0)** → 服务 SHALL panic 并打印明确错误：
  `aione serve must run as root when credentials file exists at <path>; remove the file or run as root`。
- **存在 + root** → 继续启动；
- **不存在（任何 uid）** → 继续启动，记录一条 warning
  `user credential feature disabled (no credentials file)`。

#### Scenario: 非 root + 文件存在 → panic
GIVEN 服务以 uid=1000 启动
AND `<home>/credentials.json` 存在
WHEN `aione serve` 启动
THEN 进程 panic + 退出码非 0
AND stderr 包含上述明确错误

#### Scenario: 非 root + 文件不存在 → warning 但启动
GIVEN 服务以 uid=1000 启动
AND `<home>/credentials.json` 不存在
WHEN `aione serve` 启动
THEN 服务正常启动
AND stderr 包含 warning

#### Scenario: root + 文件存在 → 正常启动
GIVEN 服务以 uid=0 启动
AND `<home>/credentials.json` 存在
WHEN `aione serve` 启动
THEN 服务正常启动
AND 用户管理 API 全部可用

#### Scenario: root + 文件不存在 → warning 但启动
GIVEN 服务以 uid=0 启动
AND `<home>/credentials.json` 不存在
WHEN `aione serve` 启动
THEN 服务正常启动
AND 用户管理 API 返回 `404`（按"未配置"处理）

---

### Requirement: 凭据条目结构

每条凭据 SHALL 符合：

```
{
  "id":          string  // UUID v4
  "username":    string  // OS 用户名
  "password":    string  // 明文
}
```

文件整体结构：

```
{
  "version":     u32     // 当前为 1
  "credentials": [Credential, ...]
}
```

#### Scenario: PUT 拒绝重复 id
GIVEN 客户端 PUT body 含两条凭据 `id = "相同的 uuid"`
WHEN 服务校验
THEN 返回 400
AND 错误信息 `duplicate credential id: <id>`

#### Scenario: username 为空
GIVEN 客户端 PUT body 含 `username = ""`
WHEN 服务校验
THEN 返回 400
AND 错误信息 `username must not be empty`

---

### Requirement: 列出凭据（密码不回显）

WHEN 客户端调 `GET /api/settings/users`,
系统 SHALL 返回所有凭据条目，但每条的 `password` 字段 SHALL 替换为 `password_set: boolean`：

```
{
  "credentials": [
    { "id": "...", "username": "...", "password_set": true },
    ...
  ]
}
```

#### Scenario: GET 不回显密码
GIVEN credentials.json 含 1 条凭据 `password = "secret"`
WHEN 客户端调 `GET /api/settings/users`
THEN 响应 body **不**含 `"password": "secret"`
AND 含 `"password_set": true`

#### Scenario: GET 列出空列表
GIVEN credentials.json 不存在
WHEN 客户端调 `GET /api/settings/users`
THEN 响应 `credentials = []`

---

### Requirement: PUT 全量覆盖

WHEN 客户端调 `PUT /api/settings/users` body 含完整 `credentials` 数组,
系统 SHALL 校验后**全量替换** credentials.json 内容。

- 写入前校验：id 唯一、username 非空、password 非空；
- 写入采用「写临时文件 + rename」原子策略；
- 写入后强制 `0o600` 权限；
- 写入失败 → 旧文件**不**被覆盖（rename 失败自动回滚）。

#### Scenario: PUT 成功
GIVEN credentials.json 当前不存在
WHEN 客户端 PUT body 含 1 条有效凭据
THEN 返回 200 + 新文件存在
AND 文件权限 = `0o600`

#### Scenario: PUT 校验失败 → 文件不变
GIVEN credentials.json 当前含 1 条凭据
WHEN 客户端 PUT body 含重复 id
THEN 返回 400
AND credentials.json 内容未变（仍含原 1 条）

---

### Requirement: DELETE 单条

WHEN 客户端调 `DELETE /api/settings/users/:id`,
系统 SHALL 从 credentials.json 中删除该 id 对应的凭据。
若 id 不存在 → 返回 404。

#### Scenario: 删除存在的凭据
GIVEN credentials.json 含 id = "abc-uuid"
WHEN 客户端调 `DELETE /api/settings/users/abc-uuid`
THEN 返回 200
AND 后续 `GET /api/settings/users` 不再包含该条

#### Scenario: 删除不存在的凭据
GIVEN credentials.json 不含 id = "missing"
WHEN 客户端调 `DELETE /api/settings/users/missing`
THEN 返回 404

---

### Requirement: 凭据验证（POSIX）

WHEN 客户端调 `POST /api/settings/users/verify`,
body SHALL 接受以下任一形式：

```
{ "id": "<uuid>", "password": "<plaintext>" }
```

或：

```
{ "username": "<os-user>", "password": "<plaintext>" }
```

系统 SHALL 在 OS 层面校验密码是否正确，并返回：

```
{ "ok": boolean, "reason": string | null }
```

#### Scenario: 验证成功（Linux）
GIVEN 凭据 `username = "deploy"`, `password = "correct-horse"`
AND 该 OS 用户存在且密码正确
WHEN 客户端调 verify 接口
THEN 响应 `ok = true`，`reason = null`

#### Scenario: 验证失败（密码错误）
GIVEN 凭据 `username = "deploy"`, `password = "wrong"`
WHEN 客户端调 verify 接口
THEN 响应 `ok = false`
AND `reason` 含 `Authentication failed`

#### Scenario: 验证失败（用户不存在）
GIVEN 凭据 `username = "ghost-user"`
WHEN 客户端调 verify 接口
THEN 响应 `ok = false`
AND `reason` 含 `no such user`

#### Scenario: 验证超时
GIVEN 系统 `su` 挂起（极端情况）
WHEN 客户端调 verify 接口
THEN 服务 5 秒内返回 `ok = false`
AND `reason` = `verification timeout`

#### Scenario: macOS 走 dscl
GIVEN 服务运行在 macOS
WHEN 客户端调 verify 接口
THEN 服务 SHALL 用 `dscl . -authonly <user> <password>` 校验
AND 行为与 Linux 一致（成功/失败 reason 文案）

---

### Requirement: 平台探测端点

WHEN 客户端调 `GET /api/settings/platform`,
系统 SHALL 返回：

```
{
  "platform":    "linux" | "macos" | "windows" | "other",
  "runtime_uid": u32
}
```

#### Scenario: Linux root
GIVEN 服务以 uid=0 运行在 Linux
WHEN 客户端调 `GET /api/settings/platform`
THEN 响应 `platform = "linux"`、`runtime_uid = 0`

#### Scenario: macOS 用户级
GIVEN 服务以 uid=501 运行在 macOS
WHEN 客户端调 `GET /api/settings/platform`
THEN 响应 `platform = "macos"`、`runtime_uid = 501`

#### Scenario: Windows
GIVEN 服务运行在 Windows
WHEN 客户端调 `GET /api/settings/platform`
THEN 响应 `platform = "windows"`
AND 凭据相关 API（GET/PUT/DELETE/verify users）全部返回 404

---

### Requirement: 鉴权

凭据相关 5 个端点（`/api/settings/users`、`/api/settings/users/:id`、
`/api/settings/users/verify`、`/api/settings/platform`） SHALL 复用现有
auth middleware：配置了 `auth_token` 时必须带 `Authorization: Bearer <token>`，
未配置时与其它公开端点行为一致。

#### Scenario: 未鉴权被拒
GIVEN `auth.enabled = true`
WHEN 客户端调 `GET /api/settings/users` 不带 token
THEN 返回 401

#### Scenario: 鉴权通过
GIVEN `auth.enabled = true`
WHEN 客户端调 `GET /api/settings/users` 带正确 Bearer token
THEN 返回 200

---

### Requirement: 凭据条目扩展字段

每条凭据 SHALL 支持以下两个**可选**字段：

```
display_name:     Option<String>  // 可读标签
last_verified_at: Option<u64>     // Unix 秒，由服务端写入
```

#### Scenario: 缺字段视为 None
GIVEN credentials.json 中某条凭据缺 `display_name` / `last_verified_at`
WHEN 服务加载该文件
THEN 解析成功，两字段均视为 `None`

#### Scenario: display_name 显示优先级
GIVEN 凭据 `display_name = "生产-部署"`、`username = "deploy"`
WHEN 客户端调 `GET /api/settings/users`
THEN 该条响应 body 含 `display_name = "生产-部署"`
AND UI 列表优先展示 `display_name`，未设置时 fallback 到 `username`

#### Scenario: PUT 不允许直接写 last_verified_at
GIVEN 客户端 PUT body 中某条凭据 `last_verified_at = 1700000000`
WHEN 服务处理
THEN 该字段被服务端**忽略**（强制置 `None`）
AND 服务端下次 verify 成功后才会更新该字段

#### Scenario: verify 成功后更新 last_verified_at
GIVEN 凭据 `username = "deploy"`、`password = "correct"`
WHEN 服务侧 verify 接口确认 `ok = true`
THEN 服务端将该凭据 `last_verified_at` 写为当前 Unix 秒
AND credentials.json 被原子重写
AND 下一次 `GET /api/settings/users` 返回该字段已更新
