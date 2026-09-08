# Anthropic 角色模型映射 Design Spec

> 在「设置 Claude Code」弹窗中，为 anthropic 协议服务商增加**按角色的模型映射**：把 Sonnet / Opus / Fable / Haiku / Subagent 各自映射到当前服务商已启用的某个模型，并支持逐角色声明 1M 上下文；右上角「模型」升级为「默认模型 + 是否 1M」，作为所有角色的兜底。切换服务商时按新服务商的模型列表逐项保留或清空映射。

## 1. 背景与动机

现状（`src/agent_provider/merge.rs`）：claude-code 的 `settings` 角色把用户选的**单个**「默认模型」同时写进 4 个 env：

```
ANTHROPIC_MODEL
ANTHROPIC_DEFAULT_HAIKU_MODEL
ANTHROPIC_DEFAULT_SONNET_MODEL
ANTHROPIC_DEFAULT_OPUS_MODEL
```

`merge::ProviderFieldPaths.extra_env` 是一组 JSON Pointer，全部写同一个 `resolved_model`。映射编辑器（`AgentMappingsEditor`）在 UI 上被一段「模型映射暂未启用」提示占位，后端 `ap_agent_model_mappings` 表 + `list_mappings/replace_mappings` HTTP 端点已存在但**渲染路径不消费**（`bindings.rs` / `preview.rs` 都是 `resolved_model = default_model_id` 原样落盘）。

需求：不同角色能指向不同模型，并逐角色声明 1M；默认模型独立声明 1M；切服务商时智能保留/清空。

## 2. 用户故事

- 管理员在「设置 Claude Code」选中一个 anthropic 服务商后，看到「模型映射」表：Sonnet/Opus/Fable/Haiku/Subagent 五行，每行可选一个「实际请求模型」（只列该服务商已启用的 anthropic 模型）、填「显示名称」、勾「声明支持 1M」。
- 右上角原「模型」下拉改名「默认模型」，后面加「1M」勾选框；它是所有角色留空时的兜底。
- 某角色「实际请求模型」留空 → 该角色 env 全部继承「默认模型 + 默认模型的 1M」。
- 用户把服务商从 A 切到 B：默认模型 / 各角色映射模型若在 B 的已启用列表中存在则**保留**，不存在则**清空**。
- 点「应用」→ 映射持久化 + 按映射渲染 5 组 env 落盘到目标用户的 `settings.json`。

## 3. 渲染目标（settings.json `env` 家族）

命名角色写**两个** env（`_MODEL` 带可选 `[1m]` 后缀，`_MODEL_NAME` 纯名字）；Subagent 与默认兜底只写一个、无 `_NAME`：

| UI 角色 | `_MODEL`（= 实际请求模型，勾 1M 追加 `[1m]`） | `_MODEL_NAME`（= 显示名称） |
|---|---|---|
| Sonnet | `ANTHROPIC_DEFAULT_SONNET_MODEL` | `ANTHROPIC_DEFAULT_SONNET_MODEL_NAME` |
| Opus | `ANTHROPIC_DEFAULT_OPUS_MODEL` | `ANTHROPIC_DEFAULT_OPUS_MODEL_NAME` |
| Fable | `ANTHROPIC_DEFAULT_FABLE_MODEL` | `ANTHROPIC_DEFAULT_FABLE_MODEL_NAME` |
| Haiku | `ANTHROPIC_DEFAULT_HAIKU_MODEL` | `ANTHROPIC_DEFAULT_HAIKU_MODEL_NAME` |
| Subagent | `CLAUDE_CODE_SUBAGENT_MODEL` | —（无 `_NAME`） |
| 默认兜底 | `ANTHROPIC_MODEL` | —（无 `_NAME`） |

示例（默认模型 `MiniMax-M3`+1M，各角色继承）：

```json
"env": {
  "ANTHROPIC_MODEL": "MiniMax-M3[1m]",
  "ANTHROPIC_DEFAULT_SONNET_MODEL": "MiniMax-M3[1m]",
  "ANTHROPIC_DEFAULT_SONNET_MODEL_NAME": "MiniMax-M3",
  "ANTHROPIC_DEFAULT_OPUS_MODEL": "MiniMax-M3[1m]",
  "ANTHROPIC_DEFAULT_OPUS_MODEL_NAME": "MiniMax-M3",
  "ANTHROPIC_DEFAULT_FABLE_MODEL": "MiniMax-M3[1m]",
  "ANTHROPIC_DEFAULT_FABLE_MODEL_NAME": "MiniMax-M3",
  "ANTHROPIC_DEFAULT_HAIKU_MODEL": "MiniMax-M3[1m]",
  "ANTHROPIC_DEFAULT_HAIKU_MODEL_NAME": "MiniMax-M3"
}
```

### 3.1 关键规则

- **1M 后缀**：小写 `[1m]`（Claude Code 会剥掉 `[1m]` 并自动加 `anthropic-beta: context-1m-2025-08-07` 头，并在 `/model` 菜单显示 1M 版本；大写 `[1M]` 有被当字面量发出去的风险，故统一小写）。
- **`_MODEL_NAME`** 恒为不含 `[1m]` 的纯「显示名称」。
- **继承（4 个命名角色）**：`actual_model` 为空 → 该角色 `_MODEL`/`_MODEL_NAME`/1M 全部取「默认模型 + 默认模型的 1M」。因此无任何映射时 Sonnet/Opus/Fable/Haiku 四组 + `ANTHROPIC_MODEL` 都指向默认模型（现有行为的超集，只是新增 Fable、`_NAME`、`[1m]`）。
- **Subagent 例外**：`actual_model` 为空 → **不写** `CLAUDE_CODE_SUBAGENT_MODEL`（不继承默认，opt-in），也不写 `_NAME`；勾 1M 时值追加 `[1m]`。
- **默认兜底**：`ANTHROPIC_MODEL` = 默认模型（+ `[1m]` 若默认 1M 勾选），无 `_NAME`。
- **仅 anthropic**：整套逻辑只作用于 claude-code / anthropic 协议服务商；codex / gemini / 官方 provider 渲染路径不变。

## 4. 数据模型

### 4.1 复用 `ap_agent_model_mappings` 承载角色表

该表现有 schema 已够用（`unique(agent_id, source_model)` 天然保证一角色一行）：

```sql
-- 复用现有列，语义重定义（渲染路径此前不消费，可安全改语义）
source_model  = 角色键：'sonnet' | 'opus' | 'fable' | 'haiku' | 'subagent'
target_model  = 实际请求模型（不含 [1m]；空字符串表示"该角色继承默认"）
extra_params  = {"display_name": "<显示名称>", "supports_1m": <bool>}
```

`extra_params` 复用现有 JSON 列；`ModelMapping.extra_params` 类型不变。旧的 `source_model → target_model` 请求改写语义正式废弃（渲染层从未接线）。

### 4.2 `ap_agent_provider_bindings` 加 `default_model_1m` 列

默认模型的 1M 标记随 binding 走：

```sql
ALTER TABLE ap_agent_provider_bindings ADD COLUMN default_model_1m INTEGER NOT NULL DEFAULT 0;
```

迁移复用 `db.rs` 的 `ensure_*_column` 套路（`pragma table_info` 缺失再 `ALTER`，失败 `tracing::warn` 不致命）。新增 `ensure_ap_bindings_default_model_1m_column`。`Binding` 结构体 + wire 类型加 `default_model_1m: bool`。

## 5. 渲染层改动（Rust）

### 5.1 `ModelResolution` 取代 `resolved_model: &str`

新增结构，贯穿 `render_for_apply` / `multi_user_apply` / `preview::render_configs`：

```rust
pub struct RoleModel {
    pub role: String,          // sonnet|opus|fable|haiku|subagent
    pub actual_model: String,  // 空 = 继承默认
    pub display_name: String,
    pub supports_1m: bool,
}

pub struct ModelResolution {
    pub default_model: String,
    pub default_1m: bool,
    pub roles: Vec<RoleModel>,
}
```

- 非 claude-code 路径：只用 `default_model` + `default_1m`（是否给 codex TOML 顶层 model 追加 `[1m]` 视上游支持而定——本次**不给** codex 加 `[1m]`，保持现状，仅用 `default_model`）。为最小化改动，`render_for_apply` 对 non-claude-code 仍等价于原 `resolved_model = default_model`。
- 兼容性：内部把老 `resolved_model` 参数替换为 `&ModelResolution`；所有调用点（`bindings::apply_binding`、`multi_user_apply`、`preview`）同步改造。

### 5.2 `merge` 的 `extra_env` 由「指针列表」改为「(指针, 值) 列表」

- `ProviderFieldPaths.extra_env: Vec<String>` → `Vec<(String, String)>`（pointer → value）。
- `merge_into_baseline_json` 不再从 `resolved_model` 扇出，改为直接遍历写入 `extra_env` 里的 (pointer, value) 对。`base_url` / `api_key` / 顶层 `model` 逻辑不变；`resolved_model` 仅保留给顶层 `model` 指针（claude-code 为 `None`，codex TOML 走另一函数）。
- 新增 `pub fn claude_code_model_env(res: &ModelResolution) -> Vec<(String, String)>`：按 §3 表 + §3.1 规则展开所有 (pointer, value) 对（含继承、Subagent 例外、`[1m]` 后缀、`_NAME`）。`render_for_apply` 在 `(claude-code, settings)` 分支用它构造 `extra_env`。

### 5.3 官方 provider

官方渲染策略（清空 env / OAuth 接管）不受影响：`ModelResolution` 在官方路径不产出角色 env（沿用现有 `OfficialRender` 分支）。

## 6. 传递 / API

映射 + 默认 1M **随 preview 与 apply 内联传递**（保证预览反映未保存的实时编辑），apply 时一并持久化。

### 6.1 请求体扩展

```ts
interface RoleMappingInput {
  role: 'sonnet' | 'opus' | 'fable' | 'haiku' | 'subagent'
  actual_model: string      // 空 = 继承默认
  display_name: string
  supports_1m: boolean
}

// PreviewRequest / MultiApplyRequest 新增：
role_mappings: RoleMappingInput[]
default_model_1m: boolean
```

Rust 侧 `PreviewRequest`（`preview.rs`）、`MultiApplyRequest`（`multi_user_apply.rs`）、`ApplyBindingRequest`（`bindings.rs`）同步加这两个字段（`#[serde(default)]` 兜底旧客户端）。

### 6.2 apply-multi 持久化

apply 落盘前，在同一事务/顺序里：

1. `replace_mappings(db, agent_id, role_mappings 转 NewMapping)` —— 写 0~5 行（`actual_model` 为空的命名角色可不落行，渲染时按继承处理；落行与否不影响渲染，以「空即继承」为准）。
2. binding UPSERT 时写入 `default_model_1m`。

### 6.3 打开弹窗预填

- `GET /mappings`（已存在）→ 角色表初值。
- `useBinding` 返回值加 `default_model_1m` → 默认模型 1M 勾选初值。

## 7. 前端 UI

### 7.1 `AgentMappingsEditor`（新组件，替换「暂未启用」提示块）

仅当选中服务商协议含 `anthropic` 时渲染（`supportedProtocols(selectedProvider).includes('anthropic')`；官方 provider 不显示）。表格五行：

| 列 | 控件 | 说明 |
|---|---|---|
| 模型角色 | 只读标签 | Sonnet / Opus / Fable / Haiku / Subagent |
| 显示名称 | 文本输入 | Subagent 行禁用，placeholder「不显示在 /model 菜单」 |
| 实际请求模型 | `<select>` | 只列当前服务商 `enabled && protocol==anthropic` 的模型；空选项 =「继承默认」；保留当前值即使不在列表（同现有 model 下拉兜底） |
| 声明支持 1M | 复选框 | 逐角色 |

状态：`roleMappings: Record<role, {actual, display, m1}>`，随 dialog 生命周期管理（复用现有 open/reset effect 模式）。

### 7.2 右上角「模型」→「默认模型」+ 1M

- label `agentProvider.settings.model` 文案改为「默认模型」（i18n key 沿用，改 value；或新增 `settings.defaultModel`）。
- 下拉后面加「1M」复选框，绑定 `defaultModel1m` 状态。
- mockup 底部的「默认兜底模型」即此控件，**不重复渲染**。

### 7.3 切换服务商保留/清空

改造现有「切 provider 清空 model」的 effect（`AgentSettingsDialog.tsx:191-198`）：

- 依赖新服务商的 `useProviderModels(providerId)` 结果 `models`。
- 服务商变化且新列表到位后：
  - 默认模型：`models` 含当前值 → 保留；否则清空。（改掉现有无条件清空。）
  - 每个角色 `actual_model`：`models` 含之 → 保留；否则清空该角色（display/1M 一并复位）。
- 注意与 `useBinding` 回填 effect 的时序：仅在「用户主动切 provider」（`providerId !== binding.provider_id`）时执行剪枝，避免首次回填被误清。

### 7.4 类型 / hooks

- `types.ts`：`Binding` 加 `default_model_1m`；新增 `RoleMappingInput`；`PreviewRequest`/`MultiApplyRequest` 加两字段。
- `usePreview` / `useMultiUserApply`：透传新字段。

## 8. 非目标（本次不做）

- mockup 右上角「一键设置 / 获取模型列表」两个按钮。
- codex / gemini 的 `[1m]` 或多角色映射。
- 旧 `source_model → target_model` 请求改写语义的恢复。
- 映射的独立「保存」按钮（映射随 apply 一起持久化；`GET /mappings` 仅用于回填）。

## 9. 测试要点

- `merge::claude_code_model_env`：无映射（全继承）、部分角色映射、Subagent 空/非空、默认 1M 开/关、逐角色 1M 开/关 → 断言 (pointer, value) 集合。
- `merge_into_baseline_json`：新 `extra_env` 形态下基线非 provider 键保留。
- 迁移：老库无 `default_model_1m` 列 → `ensure_*_column` 补列，默认 0。
- 切服务商剪枝：默认 / 角色模型在新列表存在→保留、不存在→清空。

（遵循用户约定：本仓库不跑自动化测试 / 编译验证命令；测试要点仅作实现自检清单。）
