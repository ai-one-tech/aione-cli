## Context

`POST /api/agent-provider/agents/refresh` 当前调用 `agents::sync_registry_to_db`（仅写 `ap_agents`）+ `agents::scan_agents`（probe binary version）。`ap_agent_configs` 表已存在且 `bindings::apply_binding` 在切换 provider 时会调 `configs::upsert_config` 把渲染后的成品内容写回 DB，但**首次**调用 refresh 时 `ap_agent_configs` 是空的——`apply_binding` 走的是「读 DB → 模板渲染」链路，没有 seed 行就没有模板内容，`render` 出来的占位符替换目标（`{{BASE_URL}}` 等）就无处安放。

更进一步的限制：用户**从未有办法**把设置面板里编辑过的内容落到磁盘——`update_agent_config`（PUT configs/:role）只写 DB，磁盘文件只能通过「切换 provider」这条副作用路径触发（且切换 provider 会替换占位符，副作用是「替换 BASE_URL 等三类字段」——这恰好是用户期望的「切 provider」语义）。

我们要让 refresh 真正承担起「让 builtin agent 起步」的责任，并让设置面板成为该 agent 的全局配置管理界面。动机参见 `proposal.md - Why`。

## Goals / Non-Goals

**Goals:**

- refresh 时按 `builtin_roles_for_agent` 把官方默认配置 seed 到 `ap_agent_configs`（只 seed 不存在行，用户的编辑是 source of truth）
- `PUT /configs/:role` 写 DB 同时落 builtin 磁盘文件；custom agent 不落盘
- 切换 provider 时只重写 `{{BASE_URL}} / {{API_KEY}} / {{MODEL}}` 三类占位符，不破坏用户的非模型编辑
- 失败路径有清晰行为（DB 失败 → 不写盘；磁盘失败 → 回滚 DB）

**Non-Goals:**

- 不改 `ap_agents` / `ap_agent_configs` 表结构
- 不改 `AGENT_REGISTRY` / `OFFICIAL_PROVIDER_REGISTRY` / `builtin_target_paths` 的静态表
- 不引入新端点；`refresh_agents` 与 `update_agent_config` 仅扩展语义
- 不动官方 provider 切换（仍走 `official::render_official_config` 渲染策略覆盖文件）
- 不实现「检测到官方默认有更新时提示用户重置」——v1 不需要

## Decisions

### Decision 1: refresh 末尾追加 seed 步骤，而非把 seed 嵌进 `sync_registry_to_db`

**理由：** `sync_registry_to_db` 当前职责单一——只写 `ap_agents`。把 seed 放进同一函数会让它职责膨胀且无法单独测试。拆成独立函数 `seed_builtin_configs(db: &Database) -> anyhow::Result<usize>`，由 `api::refresh_agents` 在 `sync_registry_to_db` 之后调用。返回值为成功 seed 的行数（log + 不返回给前端）。

**备选：** 把 seed 逻辑内联到 `sync_registry_to_db`。被否决——前者职责会变成「写 ap_agents + 写 ap_agent_configs」，且 seed 失败会让 ap_agents 同步一并回滚（事务级联），不符合「seed 失败不回滚主流程」的目标。

### Decision 2: seed 内容来源：新建 `builtin_default_content` 函数（与 `render_official_config` 共享字符串字面量）

**理由：** `official::render_official_config` 已有官方策略表，但它返回的是 `OfficialRender` 枚举（Write / Delete / Unsupported），不直接给字符串。refresh seed 需要的是「字符串 + format」二元组，因此新建 `agents::builtin_default_content(agent_id: &str, role: &str) -> Option<(String, ConfigFormat)>`，与 `official::render_official_config` 的字面量保持一致。**单一字符串字面量原则**：通过 `const &str` 在一处定义，两个函数都引用它，避免两处漂移。

**备选：** 让 `render_official_config` 直接返回 `Option<(String, ConfigFormat)>`，refresh 调用它。否决——这会让官方语义从「策略枚举」退化为「裸字符串」，破坏 `apply_binding` 的 Delete / Unsupported 分支。

### Decision 3: `upsert_config` 内嵌磁盘写入（不开新 API）

**理由：** 「写 DB + 落盘」是一个原子语义；放在调用层（api handler）会让每个调用方都得记得「写完 DB 还要写盘」，容易遗漏。让 `configs::upsert_config` 接收新参数 `write_to_disk: bool`（默认 `true` 用于 API 路径；preview / backup 路径传 `false`），在内部事务完成后调 `bindings::target_path_for`，命中则 `std::fs::write`，未命中则跳过。这样所有调用 `upsert_config` 的地方都自动获得落盘语义。

**备选：** 在 `upsert_config` 之后再起一个新函数 `upsert_config_and_write_disk`，由 `update_agent_config` handler 调用。否决——多走一步路由反而容易在重构时遗漏。

**事务边界：** `upsert_config` 当前已经完成「DB 写入 + SELECT」两步，但并未显式包事务（单连接串行执行即可）。磁盘写失败时执行 `DELETE FROM ap_agent_configs WHERE id = ?` 回滚（同步降低 version），或更简单的方案——把磁盘写在 DB 前：先写盘成功再写 DB，避免回滚。**采用「先磁盘后 DB」**：磁盘失败 → 不动 DB；DB 失败 → 磁盘已写的内容会在下次 refresh 时被 seed 行覆盖（保护用户编辑这条要求只对 DB 行生效，磁盘未持久化就回到 seed 默认是可接受的）。

### Decision 4: 切换 provider 时不再把 seed 默认作为「基线」——使用 DB 当前 content 作为模板

**理由：** 既有 `apply_binding` 在 custom 路径下会读 `ap_agent_configs.content` 作为模板，然后 `render` 替换占位符，落盘后**还**调 `upsert_config` 把渲染后成品写回 DB。这条路径已正确实现「切 provider 只动三类占位符」——**只是 seed 行不存在时这条路径会失败**（因为 DB 里没模板）。本变更让 refresh seed 出模板，**apply_binding 主体逻辑不动**，只在新 seed 行保证存在时自动生效。

**风险：** 既有 `apply_binding` 在官方路径下读的是空字符串（`builtin_roles_for_agent` 构造的 `content=""` 内存行），不读 DB。本变更不动官方路径——官方策略仍覆盖文件。

### Decision 5: `apply_binding` 写盘后 `upsert_config` 的语义现在是「同步 DB 与磁盘」

**理由：** 既有 `apply_binding` 在 custom 路径末尾会 `upsert_config(content = rendered.content)`，把渲染后成品写回 DB。这条让「用户在设置面板里看到的配置 = 当前生效的磁盘内容」。本变更不破坏这条语义——`upsert_config` 的双写扩展让它「写 DB → 写盘」（其中写盘会用渲染后成品覆盖磁盘文件）。**问题**：这会让磁盘上非占位符字段如果与渲染后成品不一致时被覆盖——但既然成品是「render(基线, ctx)」的结果，基线里的非占位符字段**已经在成品里**，所以无副作用。

**核验路径：** `render_for_apply(provider, cfg, resolved_model)` 接受 `cfg.content`（DB 当前内容），返回 `rendered.content`（替换占位符后的成品）。`rendered.content` 包含 `cfg.content` 里的所有非占位符字段（`render` 函数只在命中 `{{KEY}}` 时替换，保留其它字面量）。所以 `upsert_config(rendered.content)` 不会破坏用户的非模型编辑。

### Decision 6: i18n key 命名沿用 `agentProvider.*` 平铺风格

**理由：** 项目既有 i18n 文件 `web/src/i18n/locales/zh-CN/agent-provider.json` 采用 `agentProvider.{module}.{key}` 平铺（如 `agentProvider.settings.*`）。本变更新增 `agentProvider.settings.configEdit.savedWithDisk`，沿用既有约定。

## Risks / Trade-offs

- **[Risk] 用户在设置面板里改的内容覆盖了「敏感但必要」的官方默认（如 `claude-code/settings` 的 `env.ANTHROPIC_AUTH_TOKEN`）** → 缓解：refresh seed 永不覆盖既有行；用户编辑即生效；官方「恢复官方」按钮是另一条独立路径（不影响）。

- **[Risk] 磁盘写入失败 → DB 已写入 → 「DB 与磁盘不一致」** → 缓解：采用「先磁盘后 DB」顺序；磁盘失败时不写 DB，DB 维持 seed 默认；磁盘已写但 DB 未写时，下次 refresh 不会覆盖既有磁盘内容（refresh 不读磁盘写 DB），下次 apply 仍会读 DB 当前行 → 渲染 → 写盘时把 DB seed 默认套上去会**覆盖磁盘**——为避免这种静默覆盖，**采用「DB 已写但磁盘未写」时立刻返回 5xx 并把 DB 回滚（DELETE 行）」**，让用户重试看到一致结果。

- **[Risk] `mkdir -p` 在多用户环境（`multi_user_apply`）下不能用调用方进程的 home 目录** → 缓解：本变更**仅**让 `upsert_config` 单用户路径落盘（`target_path_for` 走 `dirs::home_dir()`）；multi-user apply 不动 `upsert_config`，multi-user 的落盘逻辑已有自己的 home 解析（`target_path_for_user`）。两者职责分离。

- **[Risk] `ap_agent_configs.content` 在切 provider 时被替换为「渲染后成品」（包含 BASE_URL 等实际值），而不是「基线 + 占位符」** → 这是**有意为之**——DB 里存的是「当前生效内容」，磁盘也是它，前端在 `AgentConfigEditor` 里看到的就是它。切完 provider 后用户想再加非模型字段，编辑就以当前生效内容为底。要回退到「基线 + 占位符」的可视化体验需要单独的「显示原始模板」开关，本变更不做。

- **[Risk] `builtin_target_paths` 返回的路径可能与 `multi_user_apply` 的 per-user 路径不一致** → 缓解：本变更不动 multi-user apply 的路径解析；单用户 PUT 路径走 `target_path_for(agent_id, role)`，行为与 multi-user 一致。

- **[Trade-off] 既有 `apply_binding` 在 custom 路径写 `upsert_config(rendered.content)` 会**触发新的「写盘」副作用**——即「切 provider 同时把磁盘文件也覆盖一次」** → 这正是用户期望的（见 spec 「Switching provider only rewrites the three placeholders」场景）；但要保证切 provider 不会破坏用户的非模型编辑——`rendered.content` 已经包含非占位符字段（render 函数保留非 `{{KEY}}` 字面量），所以无副作用。

## Migration Plan

- **无需 schema 迁移**：`ap_agents` / `ap_agent_configs` 结构不变。
- **行为迁移**：升级后**首次 refresh**会自动 seed 5 行官方默认（无破坏性，因为只对不存在的行 INSERT）。老库已存在的 (agent_id, role) 行不会被覆盖。
- **回滚策略**：若新行为引发问题，revert 该 PR 即可；DB schema 未变，不会留下遗留表/列。
- **部署顺序**：单 PR；先后端 `cargo build` 通过 → 前端 `pnpm typecheck` 通过 → 手动冒烟（refresh + 编辑 + 切 provider 三步验证）。

## Open Questions

- 是否需要在「设置」面板加一个「重置为官方默认」按钮（区别于「恢复官方」切换路径）？v1 不做（可通过删 `ap_agent_configs` 行 + 再次 refresh 实现）；未来如发现频繁需求再加。