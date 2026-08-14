---
name: coding-tools-integration
description: >
  如何把 AI Agent 或后端服务的调试事件通过 HTTP 上报到 aione-cli 的
  Coding Tools（控制中心 → Coding Tools）。覆盖上报、批量上报、按应用/会话/
  级别/时间窗口查询、SSE 实时订阅、端点速览与参数定义，并给出 curl、
  TypeScript、Python、Go、Java 多语言示例。当用户要求「接入 Coding Tools」、
  「把日志发到控制中心」、「通过 HTTP 上报调试事件」、「订阅 Coding Tools 事件流」时使用。
---

# Coding Tools 对接指南

> AI Agent / 后端服务通过 HTTP 上报调试事件，并在「控制中心 → Coding Tools」实时看到

## 上报地址（Base URL）

当前 aione-cli 服务地址：`__PROBE_BASE_URL__`

所有 `/api/probe/*` 端点都基于该地址拼接。下面示例中的 `__PROBE_BASE_URL__` 占位符在实际使用时请替换为上面的真实地址。

## 端点速览

| Method | Path | 说明 |
| --- | --- | --- |
| POST | `/api/probe/ingest` | 上报一条调试事件 |
| POST | `/api/probe/ingest/batch` | 批量上报事件（数组请求体） |
| GET | `/api/probe/events` | 查询历史事件（支持 app/session/type/level/since/until/q/limit） |
| GET | `/api/probe/events/:id` | 按 id 查询单条事件 |
| GET | `/api/probe/apps` | 列出所有出现过的 app_id |
| GET | `/api/probe/sessions` | 列出所有调试会话（可按 app_id 过滤） |
| GET | `/api/probe/events/stream` | SSE 实时订阅（每条新事件推一次） |

## 概述

Coding Tools 是 aione-cli 控制中心内的一个模块，用来在 AI Agent / 后端服务运行时把调试事件（log、metric、checkpoint 等）实时上报到本机，并在控制中心按「应用 / 调试会话 / 级别」聚合展示。前端负责展示，后端只负责上报 —— 任何能发 HTTP 请求的环境都能集成。

- 走 HTTP，无需任何额外 SDK；任何能发 HTTP 请求的环境都能上报。
- 上报完即在「Coding Tools」页面看到，无需手动刷新（前端走 SSE 实时订阅）。
- 事件会按 `app_id` + `session_id` 自然聚合，方便回看一整轮调试。
- 后端只需 POST 一条 JSON，前端会自动渲染、按级别染色、按应用/会话聚合。

## 前后端如何上报数据

整体数据流：你的应用（前端 / 后端 / Agent）通过 HTTP POST 把事件发到 aione-cli 内置的 HTTP 服务，服务把事件写入 SQLite 并通过 SSE 推送给当前打开「Coding Tools」页面的浏览器。前端永远不需要知道上报地址以外的细节 —— 一切由控制中心提供。

- ① 上报端：浏览器 / Node / Python / Go / Java …… 任何能 `fetch` 或 `curl` 的进程都可以。
- ② aione-cli：内置 HTTP 服务（默认 `127.0.0.1:37891`），接收 `POST /api/probe/ingest` 后落库并广播。
- ③ 前端：当前打开「Coding Tools」标签的浏览器通过 `GET /api/probe/events/stream`（SSE）订阅，新事件实时出现在面板上。
- ④ 历史回看：通过 `GET /api/probe/events` 按 app/session/level/time 过滤，分页拉取历史。

## 上报参数详解

一次上报对应 `POST /api/probe/ingest` 的 JSON 请求体。下面是全部字段 —— 标 * 的为常用必填字段，其余都是可选但强烈建议带上：

- * `app_id`（string，必填）：上报方应用标识，用于在 UI 上分组。整轮任务建议保持不变。
- * `session_id`（string，必填）：一次调试任务 / 一次 Agent run 共享同一个 id，便于按会话聚合。
- * `type`（string，默认 `log`）：事件类型。当前内置 `log` / `metric` / `checkpoint`，可自定义字符串。
- `source`（string）：事件来源，例如 `claude-code` / `cline` / 自定义工具名，会显示在 UI 上。
- `level`（string）：`debug` / `info` / `warn` / `warning` / `error` / `fatal`，UI 按此染色。
- `message`（string）：主消息文本。`type=log` 时必填，其它类型可省略。
- `location`（string）：定位信息，例如 `src/foo.ts:42:1` 或 `agent:tool-name`。
- `payload`（任意 JSON）：附加结构化数据，会原样显示在 UI 的「附加数据」面板。

## 上报地址（动态生成）

Coding Tools 的上报地址由当前 aione-cli 服务动态决定。弹窗顶部会实时显示当前服务的 Base URL（通常是 `http://127.0.0.1:37891`），复制下来即可在你的 Agent / 后端中使用。如果你在远端部署或修改了启动端口，Base URL 会自动跟随变化。

## 鉴权

如果当前 aione-cli 服务没有启用 token（默认本地开发），所有 `/api/probe/*` 接口可直接调用。如果启用了 token（生产或多人共享环境），所有请求都必须在请求头中携带 `Authorization: Bearer <token>`，否则会被 401 拒绝。

### 携带 token 调用

```bash
curl -X POST "__PROBE_BASE_URL__/api/probe/ingest" \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer $AIONE_TOKEN" \
  -d '{
    "app_id": "demo-agent",
    "session_id": "run-2026-01-15-001",
    "type": "log",
    "level": "info",
    "message": "hello from agent"
  }'
```

## 上报事件（POST /api/probe/ingest）

最简单的接入方式：每次你想在 UI 上看到一条事件时，调一次 `/api/probe/ingest` 即可。`message` 是必填（当 `type` 为 `log`），其它字段都可选。建议至少带上 `app_id` + `session_id` + `level`，否则事件虽然会上来，但 UI 上的分组会很难看。

### curl

```bash
curl -X POST "__PROBE_BASE_URL__/api/probe/ingest" \
  -H "Content-Type: application/json" \
  -d '{
    "app_id": "demo-agent",
    "session_id": "run-2026-01-15-001",
    "type": "log",
    "level": "info",
    "source": "manual",
    "message": "agent started",
    "location": "agent/main.ts:42:1",
    "payload": { "model": "claude-3-7", "tools": ["bash", "edit"] }
  }'
```

### TypeScript (fetch) (`probe-client.ts`)

```typescript
export type ProbeLevel = 'debug' | 'info' | 'warn' | 'warning' | 'error' | 'fatal'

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
  if (token) headers['authorization'] = `Bearer ${token}`
  const res = await fetch(`${baseUrl.replace(/\/$/, '')}/api/probe/ingest`, {
    method: 'POST',
    headers,
    body: JSON.stringify(event),
  })
  if (!res.ok) {
    throw new Error(`probe ingest failed: ${res.status} ${await res.text()}`)
  }
}

// 用法
await reportProbe('__PROBE_BASE_URL__', {
  app_id: 'demo-agent',
  session_id: 'run-2026-01-15-001',
  level: 'info',
  message: 'agent finished in 1.4s',
  payload: { tokens: 1284 },
})
```

### Python (urllib) (`probe_client.py`)

```python
import json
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
)
```

### Go (net/http) (`probe.go`)

```go
package probe

import (
  "bytes"
  "encoding/json"
  "fmt"
  "net/http"
  "strings"
)

type Event struct {
  AppID     string                 `json:"app_id"`
  SessionID string                 `json:"session_id"`
  Type      string                 `json:"type,omitempty"`
  Level     string                 `json:"level,omitempty"`
  Source    string                 `json:"source,omitempty"`
  Message   string                 `json:"message,omitempty"`
  Location  string                 `json:"location,omitempty"`
  Payload   map[string]interface{} `json:"payload,omitempty"`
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
}
```

### Java (HttpClient) (`ProbeClient.java`)

```java
import java.net.URI;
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
      .report("{\"app_id\":\"demo-agent\",\"session_id\":\"r1\",\"level\":\"info\",\"message\":\"hi\"}");
  }
}
```

## 批量上报（POST /api/probe/ingest/batch）

一次性上报多条事件，请求体是 `ProbeEvent[]`。适合在 Agent 一次执行结束时把整段日志 flush 出去；接口会按顺序逐条写入，全部成功才返回成功。

### curl

```bash
curl -X POST "__PROBE_BASE_URL__/api/probe/ingest/batch" \
  -H "Content-Type: application/json" \
  -d '[
    {"app_id":"demo-agent","session_id":"r1","level":"info","message":"step 1"},
    {"app_id":"demo-agent","session_id":"r1","level":"info","message":"step 2"},
    {"app_id":"demo-agent","session_id":"r1","level":"warn","message":"retry needed"}
  ]'
```

## 查询事件（GET /api/probe/events）

所有筛选条件都是「可选、AND 关系」。`since` / `until` 使用 RFC3339（带时区）。`q` 会在 `message` / `location` / `source` 中做大小写不敏感的子串匹配。

### 查询最近 50 条 demo-agent 的 error 事件

```bash
curl -G "__PROBE_BASE_URL__/api/probe/events" \
  --data-urlencode "app_id=demo-agent" \
  --data-urlencode "level=error" \
  --data-urlencode "limit=50"
```

### TypeScript (`probe-query.ts`)

```typescript
const params = new URLSearchParams({
  app_id: 'demo-agent',
  level: 'error',
  since: '2026-01-15T00:00:00Z',
  limit: '100',
})
const res = await fetch(`__PROBE_BASE_URL__/api/probe/events?${params}`)
const events = await res.json()
```

### Python (`probe_query.py`)

```python
import urllib.parse, urllib.request, json

params = urllib.parse.urlencode({
    "app_id": "demo-agent",
    "level": "error",
    "limit": 100,
})
with urllib.request.urlopen(f"__PROBE_BASE_URL__/api/probe/events?{params}") as r:
    events = json.load(r)
print(len(events), "events")
```

## 实时订阅（GET /api/probe/events/stream，SSE）

服务端通过 SSE 推送新事件；每条 `data:` 是 JSON，结构与 `ProbeEvent` 完全一致。可选 query 参数用于过滤。控制中心前端就走的这条通道。

### curl（每条事件一行 JSON）

```bash
curl -N "__PROBE_BASE_URL__/api/probe/events/stream?app_id=demo-agent"
```

### TypeScript（浏览器 EventSource） (`probe-stream.ts`)

```typescript
const source = new EventSource(
  "__PROBE_BASE_URL__/api/probe/events/stream?app_id=demo-agent",
  { withCredentials: true },
)
source.onmessage = (evt) => {
  const event = JSON.parse(evt.data)
  console.log(event.level, event.message)
}
source.onerror = () => source.close()
```

## 最佳实践（给 AI Agent 使用）

当 AI Agent 接到「接入 Coding Tools」这类任务时，建议按下面这套流程实施，可以一次性通过：

- 1. 先决定 `app_id` 命名（建议用稳定的小写短横线字符串，如 `demo-agent`），整轮任务保持不变。
- 2. 每次任务开始生成一个新的 `session_id`（如 `run-2026-01-15-001`），同一 session 内所有事件共享。
- 3. 至少在三个时点上报：`info` 开始、`info` / `warn` 关键步骤、`info` 结束；失败用 `error` / `fatal`。
- 4. 关键步骤把上下文塞到 `payload`（JSON），不要拼字符串塞进 `message`。
- 5. 生产环境记得带上 `Authorization: Bearer <token>`；token 在 aione-cli「设置」中可以查看。
- 6. 上报地址永远从当前 aione-cli 服务的控制中心复制，不要硬编码；服务重启 / 改端口后会变。

## 端点详细说明

### POST /api/probe/ingest

- 用途：上报一条调试事件
- 完整 URL：`__PROBE_BASE_URL__/api/probe/ingest`
- 鉴权：需要鉴权时：Authorization: Bearer <token>

| 参数 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `app_id` | string | 是 | 上报方应用标识（用于在 UI 上分组展示） |
| `session_id` | string | 是 | 调试会话标识（一次调试任务/一次 Agent run 共享同一 id） |
| `type` | string | 否 | 事件类型，默认 log — 当前内置：`log`（日志）、`metric`（指标）、`checkpoint`（检查点），可自由扩展字符串 |
| `source` | string | 否 | 事件来源（如 `claude-code`、`cline`、自定义工具名） |
| `level` | string | 否 | 事件级别 — 推荐：`debug` / `info` / `warn` / `warning` / `error` / `fatal`，UI 会按此染色 |
| `message` | string | 否 | 主消息文本 — 当 type=log 时必填；其它类型可省略 |
| `location` | string | 否 | 定位信息 — 例如 `src/foo.ts:line:col`、`agent:tool-name` |
| `payload` | any (JSON) | 否 | 任意附加结构化数据，会原样保存在 UI 的「附加数据」面板 |

- 响应：`{ id: string, app_id: string, session_id: string, type: string, level?: string, source?: string, message?: string, location?: string, payload: any, created_at: string /* RFC3339 */ }`

```json
{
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
}
```

### POST /api/probe/ingest/batch

- 用途：批量上报事件（数组请求体）
- 鉴权：需要鉴权时：Authorization: Bearer <token>

| 参数 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `body` | ProbeEvent[] | 是 | 事件数组，每一项与 `/api/probe/ingest` 请求体一致 |

- 响应：`ProbeEvent[]`

### GET /api/probe/events

- 用途：查询历史事件
- 完整 URL：`__PROBE_BASE_URL__/api/probe/events`
- 鉴权：需要鉴权时：Authorization: Bearer <token>

| 参数 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `app_id` | string | 否 | 按应用过滤 |
| `session_id` | string | 否 | 按调试会话过滤 |
| `type` | string | 否 | 按事件类型过滤 |
| `level` | string | 否 | 按级别过滤 |
| `since` | string (RFC3339) | 否 | 起始时间 |
| `until` | string (RFC3339) | 否 | 截止时间 |
| `q` | string | 否 | 自由文本查询（在 message/location/source 中模糊匹配） |
| `limit` | integer | 否 | 返回条数，默认 100，上限 1000 |

- 响应：`ProbeEvent[]`

### GET /api/probe/events/:id

- 用途：按 id 查询单条事件
- 完整 URL：`__PROBE_BASE_URL__/api/probe/events/:id`
- 鉴权：需要鉴权时：Authorization: Bearer <token>
- 响应：`ProbeEvent | 404`

### GET /api/probe/apps

- 用途：列出所有出现过的 app_id
- 完整 URL：`__PROBE_BASE_URL__/api/probe/apps`
- 鉴权：需要鉴权时：Authorization: Bearer <token>
- 响应：`string[]`

### GET /api/probe/sessions

- 用途：列出所有调试会话（可按 app_id 过滤）
- 完整 URL：`__PROBE_BASE_URL__/api/probe/sessions`
- 鉴权：需要鉴权时：Authorization: Bearer <token>

| 参数 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `app_id` | string | 否 | 按应用过滤 |

- 响应：`{ app_id: string, session_id: string, event_count: number, first_at: string, last_at: string }[]`

### GET /api/probe/events/stream

- 用途：SSE 实时订阅（每条新事件推一次）
- 完整 URL：`__PROBE_BASE_URL__/api/probe/events/stream`
- 鉴权：需要鉴权时：同 SSE 一致，浏览器会自动带上凭证；curl 中需要 `-H "Authorization: Bearer <token>"`

| 参数 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `app_id` | string | 否 | 仅订阅某个应用 |
| `session_id` | string | 否 | 仅订阅某个会话 |
| `type` | string | 否 | 仅订阅某种事件类型 |
| `level` | string | 否 | 仅订阅某种级别 |

- 响应：`text/event-stream`；每个 `data:` 是一段 JSON，结构同 ProbeEvent

---

Base URL（动态生成）：`__PROBE_BASE_URL__`。请始终从当前「Coding Tools」控制中心复制，不要硬编码。