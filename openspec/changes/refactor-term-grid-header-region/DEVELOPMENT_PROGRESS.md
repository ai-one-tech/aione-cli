# 开发进度跟踪

按 tasks.json 顺序执行；每完成一个 task 的所有 step 并通过验证，更新 tasks.json 状态。

## 任务清单

| Task | 阶段 | 状态 |
| --- | --- | --- |
| 1 | i18n 文案 | ✅ 完成 |
| 2 | ActionsPanel 能力扩展 | ✅ 完成（增量加入 `hidePanelHeader`，见下） |
| 3 | TermGridModulePage 内部重排 | ✅ 完成 |
| 4 | App.tsx 调用方适配 | ✅ 完成 |
| 5 | 质量与验证 | 🟡 进行中（静态通过；浏览器手测中发现细节问题，详见下方"实施调整日志"） |

## 实施调整日志

记录实施期间相对于初始 proposal / spec-delta 的差异。归档阶段统一合并到常驻文档。

### 调整 1：ActionsPanel 新增 `hidePanelHeader` 开关

**触发**：用户浏览器实测截图反馈。在 actions 模块之外，`ActionsPanel` 自带的"标题 + 描述 + 头部操作按钮"区块会与外部传入的页头并存，造成视觉冗余（截图显示多出了"快捷指令"标题 + "已配置的 Shell Action..."描述）。

**改动**：
- `ActionsPanel.props` 新增 `hidePanelHeader?: boolean`（默认 `false`，保持其他模块不变）
- `ActionsPanel` 函数参数解构增加 `hidePanelHeader = false`
- 面板"标题 + 描述 + headerAction + 新建按钮"的整块 `<div>` 用 `{!hidePanelHeader && (<div>…</div>)}` 包裹
- `TermGridModulePage` 在 `<ActionsPanel>` 调用处传入 `hidePanelHeader`

**为什么不是新增方案**：原本考虑给 `title`/`description` 改 `string | null` 表达隐藏，但语义不够清晰，单独新增语义明确的 `hidePanelHeader` 更安全。

**对其他模块的影响**：`ActionsModulePage` / `Pm2ModulePage` 等不传 `hidePanelHeader`，行为完全不变。

**归档处理**：spec-delta.md 的 `Requirement: ActionsPanel 通用 slot 与位置扩展` 应增加场景 "调用方使用 hidePanelHeader 隐藏面板标题块"。

### 调整 2：实施阶段发现的 `beforeGroups` 解构漏加

**触发**：浏览器运行时 `ActionsPanel.tsx:110 Uncaught ReferenceError: beforeGroups is not defined`。

**修复**：在 ActionsPanel 函数参数解构列表中加入 `beforeGroups,`（与类型定义保持一致）。

**归档处理**：纯实施缺陷，无规范变化，不需合并到常驻文档。

