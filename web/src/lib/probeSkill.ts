/**
 * Coding Tools 对接文档的内容源。
 *
 * 这份内容同时被两处用到：
 * 1. UI 弹窗（ProbeIntegrationDialog）—— 给人看，带一键复制、代码段复制。
 * 2. aione-cli/skills/coding-tools-integration/SKILL.md —— 给 AI 看，作为标准 skill 文件。
 *
 * 两边的内容必须严格保持一致；当一方修改时，请同步另一方（SKILL.md 是
 * 这份内容编译后的 Markdown 视图）。
 *
 * 「Coding Tools」是控制中心对外的模块名；底层 HTTP 接口仍然是
 * `/api/probe/*`，因此内部代码仍然使用 `probe` 命名。
 */

import { apiUrl } from './api'

export type ProbeIntegrationParam = {
  name: string
  type: string
  required: boolean
  description: string
  notes?: string
}

export type ProbeIntegrationCodeSample = {
  id: string
  language: 'bash' | 'typescript' | 'javascript' | 'python' | 'go' | 'java'
  label: string
  filename?: string
  /** 模板代码，可以使用 `__PROBE_BASE_URL__` 占位符，会在渲染时被替换为动态生成的上报地址。 */
  code: string
}

export type ProbeIntegrationSection = {
  id: string
  title: string
  body: string
  bullets?: string[]
  params?: ProbeIntegrationParam[]
  codeSamples?: ProbeIntegrationCodeSample[]
}

export type ProbeIntegrationEndpoint = {
  id: string
  method: 'GET' | 'POST' | 'WS'
  path: string
  summary: string
  auth: string
  requestParams?: ProbeIntegrationParam[]
  responseShape?: string
  exampleResponse?: { language: 'json'; code: string }
}

export const probeSkillTitle = 'Coding Tools 对接指南'
export const probeSkillSubtitle =
  'AI Agent / 后端服务通过 HTTP 上报调试事件，并在「控制中心 → Coding Tools」实时看到'

/** 模板里出现的上报地址占位符，会在渲染时被替换为动态生成的真实地址。 */
export const PROBE_BASE_URL_PLACEHOLDER = '__PROBE_BASE_URL__'

/** 开发模式下后端 API 的默认端口（与 src/main.rs 中的 default_value 保持一致）。 */
const DEV_API_DEFAULT_PORT = '37891'

/**
 * 从当前页面的 origin 推断上报地址。
 * - 生产构建：前端与 API 同源，直接使用 `window.location.origin`。
 * - 开发模式：Vite 服务在另一个端口（默认 5173），需要把端口替换为 API 端口。
 *   API 端口优先取 `VITE_API_BASE_URL` 中显式声明的端口；否则用默认端口 37891。
 *
 * 这样无论用户通过 `127.0.0.1`、`localhost` 还是局域网 IP（如 `192.168.1.100`）
 * 访问页面，接入文档里展示的上报地址都能与当前访问入口一致。
 */
export function resolveProbeBaseUrl(): string {
  if (typeof window === 'undefined') return apiUrl('')

  const origin = window.location.origin
  // 生产构建：前端与 API 同源
  if (!import.meta.env.DEV) return origin.replace(/\/$/, '')

  // 开发模式：保留页面 host，仅替换端口
  let port = DEV_API_DEFAULT_PORT
  const apiBaseUrl = import.meta.env.VITE_API_BASE_URL
  if (apiBaseUrl) {
    try {
      const parsed = new URL(/^https?:\/\//.test(apiBaseUrl) ? apiBaseUrl : `http://${apiBaseUrl}`)
      if (parsed.port) port = parsed.port
    } catch {
      // ignore: 使用默认端口
    }
  }

  try {
    const url = new URL(origin)
    url.port = port
    return url.toString().replace(/\/$/, '')
  } catch {
    return origin.replace(/\/$/, '')
  }
}

/** 把模板中的占位符替换为真实的上报地址。 */
export function applyProbeBaseUrl(template: string, baseUrl: string): string {
  if (!template) return template
  return template.split(PROBE_BASE_URL_PLACEHOLDER).join(baseUrl)
}

export const probeSkillAuthNote =
  '如果当前 aione-cli 服务启用了身份认证（设置中的 token），所有 `/api/probe/*` 接口都必须在请求头中携带 `Authorization: Bearer <token>`。'

export const probeSkillEndpoints: ProbeIntegrationEndpoint[] = [
  {
    id: 'ingest',
    method: 'POST',
    path: '/api/probe/ingest',
    summary: '上报一条调试事件',
    auth: '需要鉴权时：Authorization: Bearer <token>',
    requestParams: [
      { name: 'app_id', type: 'string', required: true, description: '上报方应用标识（用于在 UI 上分组展示）' },
      { name: 'session_id', type: 'string', required: true, description: '调试会话标识（一次调试任务/一次 Agent run 共享同一 id）' },
      {
        name: 'type',
        type: 'string',
        required: false,
        description: '事件类型，默认 log',
        notes: '当前内置：`log`（日志）、`metric`（指标）、`checkpoint`（检查点），可自由扩展字符串',
      },
      { name: 'source', type: 'string', required: false, description: '事件来源（如 `claude-code`、`cline`、自定义工具名）' },
      {
        name: 'level',
        type: 'string',
        required: false,
        description: '事件级别',
        notes: '推荐：`debug` / `info` / `warn` / `warning` / `error` / `fatal`，UI 会按此染色',
      },
      {
        name: 'message',
        type: 'string',
        required: false,
        description: '主消息文本',
        notes: '当 type=log 时必填；其它类型可省略',
      },
      {
        name: 'location',
        type: 'string',
        required: false,
        description: '定位信息',
        notes: '例如 `src/foo.ts:line:col`、`agent:tool-name`',
      },
      {
        name: 'payload',
        type: 'any (JSON)',
        required: false,
        description: '任意附加结构化数据，会原样保存在 UI 的「附加数据」面板',
      },
    ],
    responseShape:
      '{ id: string, app_id: string, session_id: string, type: string, level?: string, source?: string, message?: string, location?: string, payload: any, created_at: string /* RFC3339 */ }',
    exampleResponse: {
      language: 'json',
      code: `{
  "id": "0c1b3f0e-2c1b-4f7a-9c4a-1e9e2b6a9f4d",
  "app_id": "demo-agent",
  "session_id": "run-2026-01-15-001",
  "type": "log",
  "level": "info",
  "source": "manual",
  "message": "hello",
  "location": null,
  "payload": null,
  "created_at": "2026-01-15T03:21:44.123Z"
}`,
    },
  },
  {
    id: 'ingest-batch',
    method: 'POST',
    path: '/api/probe/ingest/batch',
    summary: '批量上报事件（数组请求体）',
    auth: '需要鉴权时：Authorization: Bearer <token>',
    requestParams: [
      { name: 'body', type: 'ProbeEvent[]', required: true, description: '事件数组，每一项与 `/api/probe/ingest` 请求体一致' },
    ],
    responseShape: 'ProbeEvent[]',
  },
  {
    id: 'list',
    method: 'GET',
    path: '/api/probe/events',
    summary: '查询历史事件',
    auth: '需要鉴权时：Authorization: Bearer <token>',
    requestParams: [
      { name: 'app_id', type: 'string', required: false, description: '按应用过滤' },
      { name: 'session_id', type: 'string', required: false, description: '按调试会话过滤' },
      { name: 'type', type: 'string', required: false, description: '按事件类型过滤' },
      { name: 'level', type: 'string', required: false, description: '按级别过滤' },
      { name: 'since', type: 'string (RFC3339)', required: false, description: '起始时间' },
      { name: 'until', type: 'string (RFC3339)', required: false, description: '截止时间' },
      { name: 'q', type: 'string', required: false, description: '自由文本查询（在 message/location/source 中模糊匹配）' },
      { name: 'limit', type: 'integer', required: false, description: '返回条数，默认 100，上限 1000' },
    ],
    responseShape: 'ProbeEvent[]',
  },
  {
    id: 'get',
    method: 'GET',
    path: '/api/probe/events/:id',
    summary: '按 id 查询单条事件',
    auth: '需要鉴权时：Authorization: Bearer <token>',
    responseShape: 'ProbeEvent | 404',
  },
  {
    id: 'apps',
    method: 'GET',
    path: '/api/probe/apps',
    summary: '列出所有出现过的 app_id',
    auth: '需要鉴权时：Authorization: Bearer <token>',
    responseShape: 'string[]',
  },
  {
    id: 'sessions',
    method: 'GET',
    path: '/api/probe/sessions',
    summary: '列出所有调试会话（可按 app_id 过滤）',
    auth: '需要鉴权时：Authorization: Bearer <token>',
    requestParams: [
      { name: 'app_id', type: 'string', required: false, description: '按应用过滤' },
    ],
    responseShape:
      '{ app_id: string, session_id: string, event_count: number, first_at: string, last_at: string }[]',
  },
  {
    id: 'stream',
    method: 'WS',
    path: '/api/realtime（topic: probe_events）',
    summary: 'WebSocket 实时订阅（snapshot + delta）',
    auth: '握手阶段同其他 /api/* 一致，浏览器会自动带上凭证；curl/wscat 等需要 `-H "Authorization: Bearer <token>"`',
    requestParams: [
      { name: 'topic', type: 'string', required: true, description: '订阅 topic，固定传 `probe_events`' },
      { name: 'app_id', type: 'string', required: false, description: 'snapshot 帧中按应用预过滤（前端客户端二次过滤）' },
      { name: 'session_id', type: 'string', required: false, description: 'snapshot 帧中按会话预过滤' },
      { name: 'type', type: 'string', required: false, description: 'snapshot 帧中按事件类型预过滤' },
      { name: 'level', type: 'string', required: false, description: 'snapshot 帧中按级别预过滤' },
    ],
    responseShape: 'WS 文本帧；首帧为该 topic 的 snapshot，后续为 delta；payload 结构同 ProbeEvent',
  },
]

export const probeSkillSections: ProbeIntegrationSection[] = [
  {
    id: 'overview',
    title: '概述',
    body:
      'Coding Tools 是 aione-cli 控制中心内的一个模块，用来在 AI Agent / 后端服务运行时把调试事件（log、metric、checkpoint 等）实时上报到本机，并在控制中心按「应用 / 调试会话 / 级别」聚合展示。前端负责展示，后端只负责上报 —— 任何能发 HTTP 请求的环境都能集成。',
    bullets: [
      '走 HTTP，无需任何额外 SDK；任何能发 HTTP 请求的环境都能上报。',
      '上报完即在「Coding Tools」页面看到，无需手动刷新（前端走 WebSocket 实时订阅）。',
      '事件会按 `app_id` + `session_id` 自然聚合，方便回看一整轮调试。',
      '后端只需 POST 一条 JSON，前端会自动渲染、按级别染色、按应用/会话聚合。',
    ],
  },
  {
    id: 'data-flow',
    title: '前后端如何上报数据',
    body:
      '整体数据流：你的应用（前端 / 后端 / Agent）通过 HTTP POST 把事件发到 aione-cli 内置的 HTTP 服务，服务把事件写入 SQLite 并通过 WebSocket（/api/realtime，topic `probe_events`）推送给当前打开「Coding Tools」页面的浏览器。前端永远不需要知道上报地址以外的细节 —— 一切由控制中心提供。',
    bullets: [
      '① 上报端：浏览器 / Node / Python / Go / Java …… 任何能 `fetch` 或 `curl` 的进程都可以。',
      '② aione-cli：内置 HTTP 服务（默认 `127.0.0.1:37891`），接收 `POST /api/probe/ingest` 后落库并广播。',
      '③ 前端：当前打开「Coding Tools」标签的浏览器通过 WebSocket 连接 `/api/realtime`（订阅 topic `probe_events`）拿到实时增量，新事件实时出现在面板上。',
      '④ 历史回看：通过 `GET /api/probe/events` 按 app/session/level/time 过滤，分页拉取历史。',
    ],
  },
  {
    id: 'report-params',
    title: '上报参数详解',
    body:
      '一次上报对应 `POST /api/probe/ingest` 的 JSON 请求体。下面是全部字段 —— 标 * 的为常用必填字段，其余都是可选但强烈建议带上：',
    bullets: [
      '* `app_id`（string，必填）：上报方应用标识，用于在 UI 上分组。整轮任务建议保持不变。',
      '* `session_id`（string，必填）：一次调试任务 / 一次 Agent run 共享同一个 id，便于按会话聚合。',
      '* `type`（string，默认 `log`）：事件类型。当前内置 `log` / `metric` / `checkpoint`，可自定义字符串。',
      '`source`（string）：事件来源，例如 `claude-code` / `cline` / 自定义工具名，会显示在 UI 上。',
      '`level`（string）：`debug` / `info` / `warn` / `warning` / `error` / `fatal`，UI 按此染色。',
      '`message`（string）：主消息文本。`type=log` 时必填，其它类型可省略。',
      '`location`（string）：定位信息，例如 `src/foo.ts:42:1` 或 `agent:tool-name`。',
      '`payload`（任意 JSON）：附加结构化数据，会原样显示在 UI 的「附加数据」面板。',
    ],
  },
  {
    id: 'base-url',
    title: '上报地址（动态生成）',
    body:
      'Coding Tools 的上报地址由当前 aione-cli 服务动态决定。弹窗顶部会实时显示当前服务的 Base URL（通常是 `http://127.0.0.1:37891`），复制下来即可在你的 Agent / 后端中使用。如果你在远端部署或修改了启动端口，Base URL 会自动跟随变化。',
  },
  {
    id: 'auth',
    title: '鉴权',
    body:
      '如果当前 aione-cli 服务没有启用 token（默认本地开发），所有 `/api/probe/*` 接口可直接调用。如果启用了 token（生产或多人共享环境），所有请求都必须在请求头中携带 `Authorization: Bearer <token>`，否则会被 401 拒绝。',
    codeSamples: [
      {
        id: 'auth-curl',
        language: 'bash',
        label: '携带 token 调用',
        code: `curl -X POST "__PROBE_BASE_URL__/api/probe/ingest" \\
  -H "Content-Type: application/json" \\
  -H "Authorization: Bearer $AIONE_TOKEN" \\
  -d '{
    "app_id": "demo-agent",
    "session_id": "run-2026-01-15-001",
    "type": "log",
    "level": "info",
    "message": "hello from agent"
  }'`,
      },
    ],
  },
  {
    id: 'ingest-detail',
    title: '上报事件（POST /api/probe/ingest）',
    body:
      '最简单的接入方式：每次你想在 UI 上看到一条事件时，调一次 `/api/probe/ingest` 即可。`message` 是必填（当 `type` 为 `log`），其它字段都可选。建议至少带上 `app_id` + `session_id` + `level`，否则事件虽然会上来，但 UI 上的分组会很难看。',
    codeSamples: [
      {
        id: 'ingest-curl',
        language: 'bash',
        label: 'curl',
        code: `curl -X POST "__PROBE_BASE_URL__/api/probe/ingest" \\
  -H "Content-Type: application/json" \\
  -d '{
    "app_id": "demo-agent",
    "session_id": "run-2026-01-15-001",
    "type": "log",
    "level": "info",
    "source": "manual",
    "message": "agent started",
    "location": "agent/main.ts:42:1",
    "payload": { "model": "claude-3-7", "tools": ["bash", "edit"] }
  }'`,
      },
      {
        id: 'ingest-ts',
        language: 'typescript',
        label: 'TypeScript (fetch)',
        filename: 'probe-client.ts',
        code: `export type ProbeLevel = 'debug' | 'info' | 'warn' | 'warning' | 'error' | 'fatal'

export interface ProbeEventInput {
  app_id: string
  session_id: string
  type?: string
  level?: ProbeLevel | string
  source?: string
  message?: string
  location?: string
  payload?: unknown
}

export async function reportProbe(
  baseUrl: string,
  event: ProbeEventInput,
  token?: string,
): Promise<void> {
  const headers: Record<string, string> = { 'content-type': 'application/json' }
  if (token) headers['authorization'] = \`Bearer \${token}\`
  const res = await fetch(\`\${baseUrl.replace(/\\/$/, '')}/api/probe/ingest\`, {
    method: 'POST',
    headers,
    body: JSON.stringify(event),
  })
  if (!res.ok) {
    throw new Error(\`probe ingest failed: \${res.status} \${await res.text()}\`)
  }
}

// 用法
await reportProbe('__PROBE_BASE_URL__', {
  app_id: 'demo-agent',
  session_id: 'run-2026-01-15-001',
  level: 'info',
  message: 'agent finished in 1.4s',
  payload: { tokens: 1284 },
})`,
      },
      {
        id: 'ingest-py',
        language: 'python',
        label: 'Python (urllib)',
        filename: 'probe_client.py',
        code: `import json
import urllib.request
from typing import Any, Optional

def report_probe(base_url: str, event: dict[str, Any], token: Optional[str] = None) -> dict[str, Any]:
    body = json.dumps(event).encode("utf-8")
    req = urllib.request.Request(
        f"{base_url.rstrip('/')}/api/probe/ingest",
        data=body,
        method="POST",
    )
    req.add_header("Content-Type", "application/json")
    if token:
        req.add_header("Authorization", f"Bearer {token}")
    with urllib.request.urlopen(req) as resp:
        return json.loads(resp.read().decode("utf-8"))


report_probe(
    "__PROBE_BASE_URL__",
    {
        "app_id": "demo-agent",
        "session_id": "run-2026-01-15-001",
        "type": "log",
        "level": "info",
        "message": "agent started",
        "payload": {"model": "claude-3-7"},
    },
)`,
      },
      {
        id: 'ingest-go',
        language: 'go',
        label: 'Go (net/http)',
        filename: 'probe.go',
        code: `package probe

import (
  "bytes"
  "encoding/json"
  "fmt"
  "net/http"
  "strings"
)

type Event struct {
  AppID     string                 \`json:"app_id"\`
  SessionID string                 \`json:"session_id"\`
  Type      string                 \`json:"type,omitempty"\`
  Level     string                 \`json:"level,omitempty"\`
  Source    string                 \`json:"source,omitempty"\`
  Message   string                 \`json:"message,omitempty"\`
  Location  string                 \`json:"location,omitempty"\`
  Payload   map[string]interface{} \`json:"payload,omitempty"\`
}

func Report(baseURL, token string, e Event) error {
  buf, _ := json.Marshal(e)
  req, _ := http.NewRequest("POST",
    strings.TrimRight(baseURL, "/")+"/api/probe/ingest",
    bytes.NewReader(buf))
  req.Header.Set("Content-Type", "application/json")
  if token != "" {
    req.Header.Set("Authorization", "Bearer "+token)
  }
  resp, err := http.DefaultClient.Do(req)
  if err != nil {
    return err
  }
  defer resp.Body.Close()
  if resp.StatusCode >= 300 {
    return fmt.Errorf("probe ingest: %s", resp.Status)
  }
  return nil
}`,
      },
      {
        id: 'ingest-java',
        language: 'java',
        label: 'Java (HttpClient)',
        filename: 'ProbeClient.java',
        code: `import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpRequest.BodyPublishers;
import java.net.http.HttpResponse.BodyHandlers;
import java.time.Duration;

public class ProbeClient {
  private final String baseUrl;
  private final String token;

  public ProbeClient(String baseUrl, String token) {
    this.baseUrl = baseUrl;
    this.token = token;
  }

  public void report(String jsonBody) throws Exception {
    HttpRequest.Builder b = HttpRequest.newBuilder()
      .uri(URI.create(baseUrl.replaceAll("/$", "") + "/api/probe/ingest"))
      .timeout(Duration.ofSeconds(5))
      .header("Content-Type", "application/json")
      .POST(BodyPublishers.ofString(jsonBody));
    if (token != null && !token.isBlank()) {
      b.header("Authorization", "Bearer " + token);
    }
    HttpClient.newHttpClient().send(b.build(), BodyHandlers.discarding());
  }

  public static void main(String[] args) throws Exception {
    new ProbeClient("__PROBE_BASE_URL__", System.getenv("AIONE_TOKEN"))
      .report("{\\"app_id\\":\\"demo-agent\\",\\"session_id\\":\\"r1\\",\\"level\\":\\"info\\",\\"message\\":\\"hi\\"}");
  }
}`,
      },
    ],
  },
  {
    id: 'ingest-batch-detail',
    title: '批量上报（POST /api/probe/ingest/batch）',
    body:
      '一次性上报多条事件，请求体是 `ProbeEvent[]`。适合在 Agent 一次执行结束时把整段日志 flush 出去；接口会按顺序逐条写入，全部成功才返回成功。',
    codeSamples: [
      {
        id: 'batch-curl',
        language: 'bash',
        label: 'curl',
        code: `curl -X POST "__PROBE_BASE_URL__/api/probe/ingest/batch" \\
  -H "Content-Type: application/json" \\
  -d '[
    {"app_id":"demo-agent","session_id":"r1","level":"info","message":"step 1"},
    {"app_id":"demo-agent","session_id":"r1","level":"info","message":"step 2"},
    {"app_id":"demo-agent","session_id":"r1","level":"warn","message":"retry needed"}
  ]'`,
      },
    ],
  },
  {
    id: 'query-detail',
    title: '查询事件（GET /api/probe/events）',
    body:
      '所有筛选条件都是「可选、AND 关系」。`since` / `until` 使用 RFC3339（带时区）。`q` 会在 `message` / `location` / `source` 中做大小写不敏感的子串匹配。',
    codeSamples: [
      {
        id: 'query-curl',
        language: 'bash',
        label: '查询最近 50 条 demo-agent 的 error 事件',
        code: `curl -G "__PROBE_BASE_URL__/api/probe/events" \\
  --data-urlencode "app_id=demo-agent" \\
  --data-urlencode "level=error" \\
  --data-urlencode "limit=50"`,
      },
      {
        id: 'query-ts',
        language: 'typescript',
        label: 'TypeScript',
        filename: 'probe-query.ts',
        code: `const params = new URLSearchParams({
  app_id: 'demo-agent',
  level: 'error',
  since: '2026-01-15T00:00:00Z',
  limit: '100',
})
const res = await fetch(\`__PROBE_BASE_URL__/api/probe/events?\${params}\`)
const events = await res.json()`,
      },
      {
        id: 'query-py',
        language: 'python',
        label: 'Python',
        filename: 'probe_query.py',
        code: `import urllib.parse, urllib.request, json

params = urllib.parse.urlencode({
    "app_id": "demo-agent",
    "level": "error",
    "limit": 100,
})
with urllib.request.urlopen(f"__PROBE_BASE_URL__/api/probe/events?{params}") as r:
    events = json.load(r)
print(len(events), "events")`,
      },
    ],
  },
  {
    id: 'stream-detail',
    title: '实时订阅（WebSocket /api/realtime，topic: probe_events）',
    body:
      '服务端通过统一的 WebSocket 端点 /api/realtime 推送实时事件。连接成功后首帧是各 topic 的 snapshot，订阅 topic `probe_events` 即可增量接收 Coding Tools 事件，结构与 `ProbeEvent` 一致。可通过 WS 协议层携带的 metadata 做按 app_id / level / session_id 的客户端过滤。控制中心前端就走的这条通道。',
    codeSamples: [
      {
        id: 'stream-curl',
        language: 'bash',
        label: 'curl（WebSocket 握手）',
        code: `curl --include \
  --no-buffer \
  -H "Connection: Upgrade" \
  -H "Upgrade: websocket" \
  -H "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==" \
  -H "Sec-WebSocket-Version: 13" \
  "__PROBE_BASE_URL__/api/realtime"`,
      },
      {
        id: 'stream-ts',
        language: 'typescript',
        label: 'TypeScript（浏览器 WebSocket）',
        filename: 'probe-stream.ts',
        code: `const ws = new WebSocket(
  "__PROBE_BASE_URL__/api/realtime".replace(/^http/, "ws"),
  { withCredentials: true },
)
ws.onmessage = (evt) => {
  const frame = JSON.parse(evt.data)
  if (frame.topic !== "probe_events" || frame.kind !== "delta") return
  const event = frame.data
  console.log(event.level, event.message)
}
ws.onclose = () => { /* 重连逻辑见前端 useRealtimeTopic */ }`,
      },
    ],
  },
  {
    id: 'best-practices',
    title: '最佳实践（给 AI Agent 使用）',
    body: '当 AI Agent 接到「接入 Coding Tools」这类任务时，建议按下面这套流程实施，可以一次性通过：',
    bullets: [
      '1. 先决定 `app_id` 命名（建议用稳定的小写短横线字符串，如 `demo-agent`），整轮任务保持不变。',
      '2. 每次任务开始生成一个新的 `session_id`（如 `run-2026-01-15-001`），同一 session 内所有事件共享。',
      '3. 至少在三个时点上报：`info` 开始、`info` / `warn` 关键步骤、`info` 结束；失败用 `error` / `fatal`。',
      '4. 关键步骤把上下文塞到 `payload`（JSON），不要拼字符串塞进 `message`。',
      '5. 生产环境记得带上 `Authorization: Bearer <token>`；token 在 aione-cli「设置」中可以查看。',
      '6. 上报地址永远从当前 aione-cli 服务的控制中心复制，不要硬编码；服务重启 / 改端口后会变。',
    ],
  },
]

/** 渲染后的代码片段（占位符已被替换为真实上报地址）。 */
export type RenderedProbeIntegrationCodeSample = Omit<ProbeIntegrationCodeSample, 'code'> & { code: string }

/** 给定动态生成的上报地址，渲染一份带真实地址的 sections 列表（供 UI 与 Markdown 复用）。 */
export function renderProbeSkillSections(baseUrl: string): (Omit<ProbeIntegrationSection, 'codeSamples'> & {
  codeSamples?: RenderedProbeIntegrationCodeSample[]
})[] {
  return probeSkillSections.map((section) => ({
    ...section,
    codeSamples: section.codeSamples?.map((sample) => ({
      ...sample,
      code: applyProbeBaseUrl(sample.code, baseUrl),
    })),
  }))
}

/** 给定动态生成的上报地址，渲染一份带真实地址的 endpoints 列表。 */
export function renderProbeSkillEndpoints(baseUrl: string) {
  return probeSkillEndpoints.map((endpoint) => ({
    ...endpoint,
    fullUrl: `${baseUrl}${endpoint.path}`,
  }))
}

/**
 * 把整份内容序列化成纯 Markdown，并替换 `__PROBE_BASE_URL__` 占位符为真实上报地址。
 * 这一份 Markdown 同时被：
 *   - ProbeIntegrationDialog 的「一键复制」按钮使用
 *   - skills/coding-tools-integration/SKILL.md 的人工编辑视图参考
 */
export function probeSkillToMarkdown(baseUrl: string): string {
  const lines: string[] = []
  lines.push(`# ${probeSkillTitle}`)
  lines.push('')
  lines.push(`> ${probeSkillSubtitle}`)
  lines.push('')
  lines.push('## 上报地址（Base URL）')
  lines.push('')
  lines.push(`当前 aione-cli 服务地址：\`${baseUrl}\``)
  lines.push('')
  lines.push('所有 `/api/probe/*` 端点都基于该地址拼接。下面示例中的 `__PROBE_BASE_URL__` 占位符在实际使用时请替换为上面的真实地址。')
  lines.push('')
  lines.push('## 端点速览')
  lines.push('')
  lines.push('| Method | Path | 说明 |')
  lines.push('| --- | --- | --- |')
  for (const ep of probeSkillEndpoints) {
    lines.push(`| ${ep.method} | \`${ep.path}\` | ${ep.summary} |`)
  }
  lines.push('')

  for (const section of probeSkillSections) {
    lines.push(`## ${section.title}`)
    lines.push('')
    lines.push(section.body)
    lines.push('')
    if (section.bullets?.length) {
      for (const bullet of section.bullets) lines.push(`- ${bullet}`)
      lines.push('')
    }
    if (section.params?.length) {
      lines.push('| 参数 | 类型 | 必填 | 说明 |')
      lines.push('| --- | --- | --- | --- |')
      for (const param of section.params) {
        const notes = param.notes ? ` — ${param.notes}` : ''
        lines.push(`| \`${param.name}\` | ${param.type} | ${param.required ? '是' : '否'} | ${param.description}${notes} |`)
      }
      lines.push('')
    }
    if (section.codeSamples?.length) {
      for (const sample of section.codeSamples) {
        const lang = sample.language === 'bash' ? 'bash' : sample.language
        const title = sample.filename ? `${sample.label} (\`${sample.filename}\`)` : sample.label
        lines.push(`### ${title}`)
        lines.push('')
        lines.push('```' + lang)
        lines.push(applyProbeBaseUrl(sample.code, baseUrl))
        lines.push('```')
        lines.push('')
      }
    }
  }

  lines.push('## 端点详细说明')
  lines.push('')
  for (const ep of probeSkillEndpoints) {
    lines.push(`### ${ep.method} ${ep.path}`)
    lines.push('')
    lines.push(`- 用途：${ep.summary}`)
    lines.push(`- 完整 URL：\`${baseUrl}${ep.path}\``)
    lines.push(`- 鉴权：${ep.auth}`)
    if (ep.requestParams?.length) {
      lines.push('- 请求参数：')
      lines.push('')
      lines.push('  | 参数 | 类型 | 必填 | 说明 |')
      lines.push('  | --- | --- | --- | --- |')
      for (const param of ep.requestParams) {
        const notes = param.notes ? ` — ${param.notes}` : ''
        lines.push(`  | \`${param.name}\` | ${param.type} | ${param.required ? '是' : '否'} | ${param.description}${notes} |`)
      }
      lines.push('')
    }
    if (ep.responseShape) {
      lines.push(`- 响应：\`${ep.responseShape}\``)
    }
    if (ep.exampleResponse) {
      lines.push('')
      lines.push('```json')
      lines.push(ep.exampleResponse.code)
      lines.push('```')
    }
    lines.push('')
  }

  lines.push('---')
  lines.push('')
  lines.push(`Base URL（动态生成）：\`${baseUrl}\`。请始终从当前「Coding Tools」控制中心复制，不要硬编码。`)
  lines.push('')
  return lines.join('\n')
}