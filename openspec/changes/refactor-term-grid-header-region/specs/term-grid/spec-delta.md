# 规范差异：term-grid

本文件包含对 `spec/specs/term-grid/spec.md` 的规范变更。
这是首次为 `term-grid` 能力建立常驻规范，因此采用 `## ADDED Requirements` 描述目标行为，并附带被替代的旧行为说明以便归档与回溯。

---

## ADDED 需求

### Requirement: TermGrid 页面标题展示

TermGrid 模块的页面顶部 SHALL 显示该能力的固定标题 `TermGrid` 与一个简要的功能介绍，且不随当前激活项目变化。

#### Scenario: 进入 TermGrid 模块
GIVEN 用户进入 TermGrid 模块，无论是否已经关联项目
WHEN 页面首次渲染
THEN 页面标题显示 `TermGrid`
AND 标题下方显示功能介绍（例如：`集中管理与运行已关联项目中的 .term-grid / metaq 脚本。`）
AND 标题与功能介绍区域不包含具体的项目名、项目路径或解绑按钮

#### Scenario: 在多个关联项目之间切换
GIVEN 用户在 TermGrid 模块中切换了不同的项目 Tab
WHEN 当前激活项目发生变化
THEN 页面标题仍为 `TermGrid`
AND 功能介绍文本不变

---

### Requirement: TermGrid 搜索框位置

WHEN TermGrid 模块显示其搜索框，
系统 SHALL 将搜索框渲染在项目 Tab 列表的上方，以明确表达"跨多个项目搜索"的语义。

#### Scenario: 默认入口（多个已关联项目）
GIVEN TermGrid 模块下存在至少一个已关联项目
WHEN 页面渲染
THEN 自上而下依次为：页面标题与功能介绍 → 搜索框 → 项目 Tab 列表 → 当前项目信息块 → 分组与运行状态筛选区 → 卡片网格
AND 搜索关键字可作用于所有已关联项目，而不仅限于当前激活 Tab 对应的项目

#### Scenario: 无任何已关联项目
GIVEN TermGrid 模块下没有任何项目
WHEN 页面渲染
THEN 显示原有的空状态卡片（提示用户点击关联 TermGrid 项目按钮）
AND 不显示搜索框、项目 Tab、当前项目信息块

---

### Requirement: TermGrid 当前项目信息块

WHEN TermGrid 模块存在当前激活的项目，
系统 SHALL 在"分组"与"运行状态"两个筛选区域上方渲染一个信息块，包含项目名、项目路径以及该项目的解绑按钮。

#### Scenario: 显示当前激活项目信息
GIVEN 用户在 TermGrid 模块中选中了某个项目 Tab
WHEN 页面渲染
THEN 在"分组"筛选区上方显示一条信息块，包含：项目名（来自 `TermGridLink.name`）、项目路径（来自 `TermGridLink.path`）、解除关联按钮
AND 该信息块整体上紧邻"分组"筛选区

#### Scenario: 点击解除关联按钮
GIVEN 当前激活项目信息块已渲染
WHEN 用户点击解除关联按钮
THEN 弹出原有的解除 TermGrid 关联确认对话框
AND 解除成功后信息块随 Tab 列表同步更新或消失

#### Scenario: 切换项目 Tab 后信息块内容更新
GIVEN TermGrid 模块下存在多个已关联项目
WHEN 用户切换 Tab
THEN 信息块中的项目名与路径同步反映新激活的项目
AND 解除关联按钮也指向新激活的项目

---

### Requirement: ActionsPanel 通用 slot 与位置扩展

WHEN `ActionsPanel` 被任一功能模块复用，
系统 SHALL 支持调用方通过可选 props 注入自定义内容块并控制搜索框相对位置，且在不传新 props 时不得改变既有渲染顺序。

#### Scenario: actions 模块沿用默认行为
GIVEN `ActionsPanel` 被 actions 模块复用
WHEN 调用方未传入 `beforeGroups` 且未指定新的 `searchPosition`
THEN 渲染顺序为：title/description → headerSlot → searchInput → 分组/运行状态 → 卡片网格（与变更前一致）

#### Scenario: term-grid 模块使用 beforeGroups 与 before-tabs 位置
GIVEN `ActionsPanel` 被 term-grid 模块复用
WHEN 调用方传入 `beforeGroups` 内容块与 `searchPosition='before-tabs'`
THEN 渲染顺序为：title/description → searchInput → headerSlot → beforeGroups 内容块 → 分组/运行状态 → 卡片网格
AND 不破坏其他模块的默认渲染行为

---

## 备注

- 本次变更为首次为 `term-grid` 能力建立常驻规范；变更落地后归档时需把 `spec-delta.md` 内容合并进 `openspec/specs/term-grid/spec.md`。
- 被替代的旧行为仅作为本次变更的语境说明（在提案的 `Why` 中已详述），不需要作为需求迁入；旧实现由本次新增需求取代。
- 任何新增项目级操作（例如未来在信息块中加入项目配置入口）需独立提交新的提案，不在本变更范围内。
