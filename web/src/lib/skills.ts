/**
 * Skills 元数据 + 安装 / 使用示例展示
 *
 * 这是 SkillsDialog 的数据源。每一条 `SkillDefinition` 对应仓库
 * `skills/<name>/SKILL.md` 里的一项。开发者在这里登记的：
 *   - summary：1-2 句「这是什么 skill / 解决什么问题」
 *   - installSteps：「我该把什么贴到哪里」的步骤
 *   - usage：「OK 接好了之后我怎么和 AI 说」的对话样例
 *
 * 设计原则：与 probeSkill.ts 一致 —— 通用配置（mcpServers JSON 等）
 * 通过函数动态计算带 baseUrl 的代码块；具体 skill 内的逻辑文本写死。
 */

export type SkillCodeLanguage = 'bash' | 'json' | 'text'

export interface SkillCodeSample {
  /** 'bash' / 'json' / 'text' —— 与 CodeBlock 组件约定一致 */
  language: SkillCodeLanguage
  /** 纯文本代码 */
  code: string
}

export interface SkillInstallStep {
  /** 步骤标题（如「1. 把 mcpServers 配置贴到客户端」） */
  title: string
  /** 1-2 行解释，跟 step 配套的说明 */
  description: string
  /** 可选：展示用的代码片段 */
  code?: SkillCodeSample
}

export interface SkillUsageExample {
  /** 用户对 AI 说的话原样 */
  prompt: string
  /** AI 会自己做什么的简要说明 */
  agentBehavior: string
}

export interface SkillDefinition {
  /** 内部 id，与仓库目录名一致 */
  id: string
  /** 人类可读标题（中文） */
  name: string
  /** 1-2 句「这个 skill 解决什么问题」 */
  summary: string
  /** 安装步骤 */
  installSteps: SkillInstallStep[]
  /** 使用示例对话 */
  usage: SkillUsageExample[]
  /** 仓库内 SKILL.md 路径，弹窗里给一个「完整文档」指针 */
  sourcePath: string
}

/**
 * 拼接 MCP 客户端用的 mcpServers JSON。
 * 同一段配置对仓库内全部 skill 都成立 —— 全部走 aione-cli 的 /mcp 端点。
 */
export function buildMcpServersSnippet(baseUrl: string): string {
  return JSON.stringify(
    {
      mcpServers: {
        'aione-cli': {
          url: `${baseUrl}/mcp`,
        },
      },
    },
    null,
    2,
  )
}

/** 与 probeSkill 的占位符风格保持一致 */
export const SKILL_MCP_BASE_URL_PLACEHOLDER = '__AIONE_MCP_BASE_URL__'

/**
 * 与 probeSkill.ts 的运行时 URL 解算行为保持一致：尽量用后端配置，没拿到
 * 就回退到当前 origin。如果客户端将来支持读 settings.* 也可扩展。
 */
export function resolveSkillMcpBaseUrl(): string {
  if (typeof window !== 'undefined') {
    const envBase =
      (window as unknown as { __AIONE_CLI_BASE_URL?: string }).__AIONE_CLI_BASE_URL ?? ''
    if (envBase) return envBase.replace(/\/$/, '')
    const { protocol, hostname, port } = window.location
    return `${protocol}//${hostname}${port ? `:${port}` : ''}`
  }
  return 'http://127.0.0.1:37891'
}

/** 把 snippet 里的占位符替换为运行时 baseUrl */
export function applySkillMcpBaseUrl(template: string, baseUrl: string): string {
  return template.split(SKILL_MCP_BASE_URL_PLACEHOLDER).join(baseUrl)
}

/** 仓库里全部 skills 的展示数据（与 SKILL.md 一一对应） */
export const SKILLS: SkillDefinition[] = [
  {
    id: 'coding-tools-integration',
    name: 'Coding Tools 对接',
    summary:
      '让 AI Agent / 后端服务把调试事件 HTTP 上报到 aione-cli 的 Coding Tools，并通过 MCP 反查这些日志做调试。',
    sourcePath: 'skills/coding-tools-integration/SKILL.md',
    installSteps: [
      {
        title: '1. 让应用能把事件上报上来',
        description:
          '在支持 HTTP 请求的环境里 POST 到 aione-cli 的 `/api/probe/ingest`，带上 `app_id` + `session_id` + `message`，可选 `level` / `location` / `payload`。详细参数与多语言示例见上方来源路径指向的 SKILL.md。',
      },
      {
        title: '2. 把 aione-cli MCP 配到客户端',
        description:
          '把下面这段加到客户端（Claude Code / Codex / Cursor 等）的 `mcpServers` 配置里，让 AI 能发现本服务暴露的 MCP 工具。',
        code: {
          language: 'json',
          code: applySkillMcpBaseUrl(buildMcpServersSnippet(SKILL_MCP_BASE_URL_PLACEHOLDER), SKILL_MCP_BASE_URL_PLACEHOLDER),
        },
      },
    ],
    usage: [
      {
        prompt: '帮我看看 demo-agent 这一轮所有 error 级别的日志。',
        agentBehavior:
          '调用 `probe_session_list({ app_id: "demo-agent" })` 拿到 session，再调 `probe_event_query({ app_id, session_id, level: "error" })` 反查。',
      },
      {
        prompt: '我刚跑的那个 run 一共报了多少条事件？',
        agentBehavior:
          '调 `probe_session_list` 拿 event_count / first_at / last_at；如需细节再调 `probe_event_query`。',
      },
      {
        prompt: '查最近 5 分钟内所有含 "timeout" 关键字的 debug 日志。',
        agentBehavior:
          '先 `tools/list` 验证连通，再 `probe_event_query({ q: "timeout", since: <5 分钟前 RFC3339>, level: "debug" })`。',
      },
    ],
  },
  {
    id: 'manage-dev-services-via-mcp',
    name: '通过 MCP 远程控制开发服务',
    summary:
      'AI Agent 改完一轮代码后，按 `claude.md` / `agent.md` / `AGENTS.md` 中登记的运行方式（pm2 / aione-cli action / term-grid grid）通过 MCP 自动重启 / 启动 / 停止目标服务。',
    sourcePath: 'skills/manage-dev-services-via-mcp/SKILL.md',
    installSteps: [
      {
        title: '1. 把项目接进 aione-cli 的三种运行机制之一',
        description:
          '提前在 pm2 / aione-cli action / term-grid grid 中至少一种方式下，能看到这个项目的目标进程（pm2 进程名、aione-cli action 的 id、或 `term-grid:{link}:{file_stem}:{cell}`）。这条 skill 不替你 create 这些项，写动作一律去 aione-cli 控制台。',
      },
      {
        title: '2. 在项目约定文件里登记运行方式',
        description:
          '在目标项目的 `AGENTS.md` / `CLAUDE.md` / `agent.md` / `claude.md` 任一文件里追加这一节（skill 只识别这种固定 section）：',
        code: {
          language: 'text',
          code: '## Run（aione-cli 接管）\n\n- mode: pm2 | action | term-grid\n- target: <pm2 进程名 | action id | term-grid:{link_id}:{file_stem}:{cell_id}>\n- description: <一行话描述这个服务>',
        },
      },
      {
        title: '3. 把 aione-cli MCP 配到客户端',
        description:
          '同 Coding Tools 那条，把下面这段加到客户端的 `mcpServers` 配置里：',
        code: {
          language: 'json',
          code: applySkillMcpBaseUrl(buildMcpServersSnippet(SKILL_MCP_BASE_URL_PLACEHOLDER), SKILL_MCP_BASE_URL_PLACEHOLDER),
        },
      },
    ],
    usage: [
      {
        prompt: '代码改完了，帮我把后端 dev 重启一下。',
        agentBehavior:
          '读项目 AGENTS.md 的 `## Run（aione-cli 接管）` 节 → 列当前状态 → 输出 summary 走 user-confirm gate → 用对应 family（`pm2_restart` / `action_run_restart` / `term_grid_run_grid`）执行 → 再读一次状态校验。',
      },
      {
        prompt: '把 dev 先停掉。',
        agentBehavior:
          '同上三步，但最后是 `pm2_stop` / `action_run_stop` / 网格版的 stop。',
      },
      {
        prompt: '起一下前台，那台有点不对劲。',
        agentBehavior:
          '同上三步，若没有在跑的 run 就直接 `pm2_start` / `action_run` / `term_grid_run_grid` 启动一次。',
      },
    ],
  },
]

/**
 * 渲染时把 `__AIONE_MCP_BASE_URL__` 占位符替换为实际运行时地址。
 * 直接复用即可，避免每个 dialog 都重新做一遍。
 */
export function renderSkills(baseUrl: string): SkillDefinition[] {
  return SKILLS.map((skill) => ({
    ...skill,
    installSteps: skill.installSteps.map((step) => ({
      ...step,
      code: step.code
        ? { ...step.code, code: applySkillMcpBaseUrl(step.code.code, baseUrl) }
        : undefined,
    })),
  }))
}
