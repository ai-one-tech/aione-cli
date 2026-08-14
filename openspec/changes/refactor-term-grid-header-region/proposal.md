# 提案：重构 TermGrid 页面顶部的区域布局

## Why

TermGrid 模块是 Aione CLI 控制中心中用于跨多个本地项目统一管理 `.term-grid`/`metaq` 脚本的视图。当前页面顶部的区域把“页面级信息” 和“当前激活项目的信息”混在了一起，导致交互不清晰：

- 标题区写着 `TermGrid: cloudfame-wedoc-app` 并把项目绝对路径 `/Volumes/MDISK/SourceCode/cloudfame/cloudfame-wedoc-app` 直接放在页面标题下面，看起来像是页面本身的元信息，但实际上是“当前激活的项目”。
- 解绑按钮作为 `headerAction` 远离了它真正作用的对象（项目和路径），位于标题行右侧，视觉上像页面级操作。
- 搜索框位于项目 Tab 下方，但搜索语义是“跨多个项目搜索”，位置应该高于 Tab 才符合心智模型。
- 标题/描述区域本应是“页面功能介绍”的位置，被项目上下文占用。

页面顶部的信息层级与用户的操作意图不一致，需要重新组织。

**背景**：

- 在 `web/src/App.tsx:1105-1158`，`TermGridModulePage` 调用时传入了：
  - `title={activeTermGridLink ? \`TermGrid: ${activeTermGridLink.name}\` : 'TermGrid'}`
  - `description={activeTermGridLink ? activeTermGridLink.path : t('app.linkedScripts')}`
  - `headerAction={...解除关联按钮...}`
- 在 `web/src/features/actions/ActionsPanel.tsx`，渲染顺序固定为：`title/description` → `headerSlot`（项目 Tab）→ `searchInput`（默认位置）→ 分组+状态 → 卡片网格；其中 `searchPosition` 仅支持隐式默认值和 `'after'`。
- `TermGridModulePage.tsx` 没有自己的页面结构，仅作为 `ActionsPanel` 的壳，并通过 `headerSlot`/`searchInput` slot 注入。

**当前状态**：
- 标题区显示了“当前激活的项目名 + 项目路径”，看起来像页面元信息。
- 解绑按钮作为头部操作放在标题右侧，与所作用的对象（项目名）距离较远。
- 搜索框在 Tab 下方、Tab 之后渲染。

**期望状态**：
- 标题区仅显示页面固定标题 `TermGrid` 与其功能介绍，与项目无关。
- 搜索框放在项目 Tab 上方，UI 上明确表达“跨项目搜索”语义。
- “当前激活的项目名 + 路径 + 解除关联按钮”整体作为一组信息块，渲染在“分组”与“运行状态”筛选器上方，与它真正作用的对象紧挨在一起。
- 空状态（没有关联任何项目）保持原有行为不变。

## What Changes

- 在 `ActionsPanel` 中新增 `beforeGroups?: ReactNode` slot，渲染在“分组”与“运行状态”两个筛选区域上方，使调用方可在筛选区之前插入自定义内容块。
- 在 `ActionsPanel.searchPosition` 新增 `'before-tabs'` 取值：渲染顺序改为 `before-tabs → headerSlot → (默认) → 分组/状态 → (after) → ...`，使调用方可在 Tab 上方渲染搜索框。
- 在 `i18n.tsx` 中新增页面级文案 `termGrid.pageTitle` 与 `termGrid.pageDescription`，用于描述该页面能做什么；中英文都增加对应键值。
- 在 `TermGridModulePage` 中移除对 `title` / `description` / `headerAction` 的透传，改为在内部固定渲染 `TermGrid` 页面标题与功能介绍，并把项目 Tab、搜索框、活动项目信息块按目标顺序组合：
  1. 页面标题 + 功能介绍
  2. 搜索框（`searchPosition='before-tabs'`）
  3. 项目 Tab 列表（`headerSlot`）
  4. 当前项目信息块（项目名 + 路径 + 解除关联按钮，注入 `beforeGroups`）
  5. 分组 + 运行状态 + 卡片网格（仍由 `ActionsPanel` 负责）
- 在 `App.tsx` 调用 `TermGridModulePage` 处删除 `title` / `description` / `headerAction` props 传递，相应逻辑由 `TermGridModulePage` 内部自行承担。
- 不修改后端 API、不修改 `TermGridLink` 数据模型、不修改空状态文案（`termGrid.emptyState`）。

## Impact

### 受影响的规范

- 新增 `openspec/specs/term-grid/spec.md`（首次写入该能力的常驻规范）。
- 在本次变更中以 `## ADDED Requirements` 描述新的页面顶部信息层级与行为。

### 受影响的代码

- `web/src/features/actions/ActionsPanel.tsx`
  - 新增 `beforeGroups?: ReactNode` props
  - `searchPosition` 类型扩展，接受 `'before-tabs'`
  - 调整 JSX 渲染顺序以支持新位置
- `web/src/features/term-grid/TermGridModulePage.tsx`
  - 移除从 `ActionsPanel` 透传 `title` / `description` / `headerAction`
  - 在组件内部固定渲染页面标题与功能介绍
  - 把搜索框传入 `searchInput` 并使用 `searchPosition='before-tabs'`
  - 把当前激活项目信息块通过 `beforeGroups` 注入 `ActionsPanel`
- `web/src/App.tsx`
  - 移除 `TermGridModulePage` 调用处的 `title` / `description` / `headerAction` props
- `web/src/i18n.tsx`
  - 新增键：`termGrid.pageTitle`、`termGrid.pageDescription`（中文 + 英文两套）

### 用户影响

- 现有用户进入 TermGrid 模块后，页面顶部布局会发生变化（属可见的 UI 重构），但所有现有功能不变：项目切换、搜索、运行、解除关联都保留。
- 无破坏性 API 变更，无后端变化，无数据迁移。

### API 变更

- 无后端 API 变更。
- 前端 props 变化：`ActionsPanel` 新增可选 prop；`TermGridModulePage` 不再接受原 `title` / `description` / `headerAction` 透传，但这些 props 原本就是由 `App.tsx` 传入的“页面级”字段，移除后用户视角没有缺失。

### 需要迁移

- [ ] 数据库迁移
- [x] 前端组件 props 调整（`App.tsx` 调用处需同步清理）
- [ ] 用户沟通（无需公告，UI 局部重构）
- [x] 文档更新（无外部文档变更；本提案本身即为规范落点）

## 时间线评估

小型。可在 1 个工作日内完成（前端组件重构 + i18n 文案 + 样式验证）。

## 风险

- **风险 1：`ActionsPanel` 同时被 actions 模块与 term-grid 模块复用，新增 `beforeGroups` / `searchPosition='before-tabs'` 不能破坏 actions 模块。**
  - 缓解：两个 prop 均设计为可选；不传时保持原渲染顺序与位置。
- **风险 2：解除关联按钮从标题右侧迁到“当前项目信息块”后，初期用户可能不习惯。**
  - 缓解：按钮紧贴项目名 + 路径，与作用对象距离更近，符合就近原则；视觉上仍使用 `variant="destructive"` 红色按钮以保持识别。
- **风险 3：新增页面级文案 `termGrid.pageDescription` 的描述可能与功能迭代脱节。**
  - 缓解：i18n 文案集中维护，文案聚焦“TermGrid 能做什么”而非具体实现细节，未来增删功能时同步更新。
