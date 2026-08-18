import { useEffect, useMemo, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import Check from 'lucide-react/dist/esm/icons/check'
import Copy from 'lucide-react/dist/esm/icons/copy'
import Download from 'lucide-react/dist/esm/icons/download'
import Eye from 'lucide-react/dist/esm/icons/eye'
import EyeOff from 'lucide-react/dist/esm/icons/eye-off'
import { CodeBlock } from '../../components/CodeBlock'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { api, apiUrl, mcpInfo } from '../../lib/api'
import {
  renderProbeSkillEndpoints,
  renderProbeSkillSections,
  resolveProbeBaseUrl,
  probeSkillToMarkdown,
  type ProbeIntegrationCodeSample,
  type ProbeIntegrationEndpoint,
  type ProbeIntegrationSection,
} from '../../lib/probeSkill'
import { cn } from '../../lib/utils'
import { useI18n } from '../../i18n'

type TabId = 'coding-tools' | 'mcp' | 'skills'

export function SkillsDialog({
  open,
  isAuthenticated,
  onClose,
}: {
  open: boolean
  isAuthenticated: boolean
  onClose: () => void
}) {
  const { t } = useI18n()
  const [tab, setTab] = useState<TabId>('coding-tools')

  // 用户每次重新打开弹窗都把 tab 重置到第一个，避免记忆陈旧选择
  useEffect(() => {
    if (open) setTab('coding-tools')
  }, [open])

  const tabItems: { id: TabId; label: string }[] = [
    { id: 'coding-tools', label: t('skills.tabs.codingTools') },
    { id: 'mcp', label: t('skills.tabs.mcp') },
    { id: 'skills', label: t('skills.tabs.skills') },
  ]

  return (
    <Dialog
      open={open}
      onClose={onClose}
      title={t('skills.dialogTitle')}
      className="max-w-4xl h-[90vh]"
    >
      <div className="space-y-4">
        <p className="text-sm text-muted-foreground">{t('skills.dialogSubtitle')}</p>

        <div className="flex flex-wrap gap-1 rounded-md border bg-muted/40 p-1">
          {tabItems.map((item) => (
            <button
              key={item.id}
              type="button"
              className={cn(
                'rounded-sm px-3 py-1 text-xs font-medium transition-colors',
                tab === item.id
                  ? 'bg-background text-foreground shadow-sm'
                  : 'text-muted-foreground hover:text-foreground',
              )}
              onClick={() => setTab(item.id)}
            >
              {item.label}
            </button>
          ))}
        </div>

        {tab === 'coding-tools' && <CodingToolsTab />}
        {tab === 'mcp' && <McpTab isAuthenticated={isAuthenticated} />}
        {tab === 'skills' && <SkillsTab isAuthenticated={isAuthenticated} />}
      </div>
    </Dialog>
  )
}

// ---------------- Coding Tools Tab ----------------

type CodingToolsInnerTab = 'guide' | 'endpoints'

function CodingToolsTab() {
  const { t } = useI18n()
  const [innerTab, setInnerTab] = useState<CodingToolsInnerTab>('guide')
  const [copied, setCopied] = useState(false)
  const [baseUrl, setBaseUrl] = useState<string>(() => resolveProbeBaseUrl())

  useEffect(() => {
    setBaseUrl(resolveProbeBaseUrl())
  }, [])

  const sections = useMemo(() => renderProbeSkillSections(baseUrl), [baseUrl])
  const endpoints = useMemo(() => renderProbeSkillEndpoints(baseUrl), [baseUrl])
  const markdown = useMemo(() => probeSkillToMarkdown(baseUrl), [baseUrl])

  async function handleCopyAll() {
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(markdown)
      } else {
        const textarea = document.createElement('textarea')
        textarea.value = markdown
        textarea.style.position = 'fixed'
        textarea.style.opacity = '0'
        document.body.appendChild(textarea)
        textarea.select()
        document.execCommand('copy')
        document.body.removeChild(textarea)
      }
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1600)
    } catch {
      setCopied(false)
    }
  }

  async function handleCopyBaseUrl() {
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(baseUrl)
      }
    } catch {
      // ignore
    }
  }

  const innerTabItems: { id: CodingToolsInnerTab; label: string }[] = [
    { id: 'guide', label: t('tools.tabs.guide') },
    { id: 'endpoints', label: t('tools.tabs.endpoints') },
  ]

  return (
    <div className="space-y-4">
      <BaseUrlPanel baseUrl={baseUrl} onCopy={handleCopyBaseUrl} />

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex gap-1 rounded-md border bg-muted/40 p-1">
          {innerTabItems.map((item) => (
            <button
              key={item.id}
              type="button"
              className={cn(
                'rounded-sm px-3 py-1 text-xs font-medium transition-colors',
                innerTab === item.id
                  ? 'bg-background text-foreground shadow-sm'
                  : 'text-muted-foreground hover:text-foreground',
              )}
              onClick={() => setInnerTab(item.id)}
            >
              {item.label}
            </button>
          ))}
        </div>
        <Button
          type="button"
          variant="outline"
          className="h-8 gap-1.5 px-2.5 text-xs"
          onClick={handleCopyAll}
          aria-label={copied ? t('tools.copiedAll') : t('tools.copyAll')}
          title={copied ? t('tools.copiedAll') : `${t('tools.copyAll')}（Markdown）`}
        >
          {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
          {copied ? t('tools.copiedAll') : t('tools.copyAll')}
        </Button>
      </div>

      {innerTab === 'guide' && <GuideTab sections={sections} />}
      {innerTab === 'endpoints' && <EndpointsTab endpoints={endpoints} />}
    </div>
  )
}

function BaseUrlPanel({
  baseUrl,
  onCopy,
}: {
  baseUrl: string
  onCopy: () => void
}) {
  const { t } = useI18n()
  const [copied, setCopied] = useState(false)

  async function handleClick() {
    await onCopy()
    setCopied(true)
    window.setTimeout(() => setCopied(false), 1600)
  }

  return (
    <div className="space-y-1.5 rounded-md border bg-muted/30 p-3">
      <div className="flex items-center justify-between gap-2">
        <p className="text-xs font-medium text-muted-foreground">{t('tools.baseUrlLabel')}</p>
        <Button
          type="button"
          variant="ghost"
          className="h-7 gap-1 px-2 text-xs"
          onClick={handleClick}
          aria-label={copied ? 'Copied' : 'Copy Base URL'}
          title={copied ? '已复制' : '复制 Base URL'}
        >
          {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
          {copied ? '已复制' : '复制'}
        </Button>
      </div>
      <Input readOnly value={baseUrl} className="font-mono text-xs" />
      <p className="text-[11px] text-muted-foreground">{t('tools.baseUrlHint')}</p>
    </div>
  )
}

function GuideTab({
  sections,
}: {
  sections: ReturnType<typeof renderProbeSkillSections>
}) {
  return (
    <div className="space-y-6">
      {sections.map((section) => (
        <SectionBlock key={section.id} section={section} />
      ))}
    </div>
  )
}

function EndpointsTab({
  endpoints,
}: {
  endpoints: ReturnType<typeof renderProbeSkillEndpoints>
}) {
  return (
    <div className="space-y-4">
      <div className="overflow-hidden rounded-md border">
        <table className="w-full text-sm">
          <thead className="bg-muted/50 text-left text-xs uppercase tracking-wide text-muted-foreground">
            <tr>
              <th className="px-3 py-2">方法</th>
              <th className="px-3 py-2">路径</th>
              <th className="px-3 py-2">说明</th>
            </tr>
          </thead>
          <tbody>
            {endpoints.map((ep) => (
              <tr key={ep.id} className="border-t">
                <td className="px-3 py-2 font-mono text-xs font-semibold">{ep.method}</td>
                <td className="px-3 py-2 font-mono text-xs">{ep.path}</td>
                <td className="px-3 py-2 text-xs text-muted-foreground">{ep.summary}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      <div className="space-y-6">
        {endpoints.map((ep) => (
          <EndpointBlock key={ep.id} endpoint={ep} />
        ))}
      </div>
    </div>
  )
}

function SectionBlock({
  section,
}: {
  section: Omit<ProbeIntegrationSection, 'codeSamples'> & {
    codeSamples?: ProbeIntegrationCodeSample[]
  }
}) {
  return (
    <section className="space-y-3">
      <h3 className="text-base font-semibold">{section.title}</h3>
      <p className="text-sm leading-relaxed text-muted-foreground">{section.body}</p>
      {section.bullets?.length ? (
        <ul className="list-disc space-y-1 pl-5 text-sm text-muted-foreground">
          {section.bullets.map((bullet, index) => (
            <li key={index}>{bullet}</li>
          ))}
        </ul>
      ) : null}
      {section.codeSamples?.length ? (
        <div className="space-y-3">
          {section.codeSamples.map((sample) => (
            <CodeSampleBlock key={sample.id} sample={sample} />
          ))}
        </div>
      ) : null}
    </section>
  )
}

function CodeSampleBlock({ sample }: { sample: ProbeIntegrationCodeSample }) {
  return (
    <div className="space-y-1.5">
      <p className="text-xs font-medium text-muted-foreground">
        {sample.label}
        {sample.filename ? (
          <span className="ml-2 font-mono text-[11px] text-muted-foreground/80">{sample.filename}</span>
        ) : null}
      </p>
      <CodeBlock code={sample.code} language={sample.language} filename={sample.filename} />
    </div>
  )
}

function EndpointBlock({
  endpoint,
}: {
  endpoint: ProbeIntegrationEndpoint & { fullUrl: string }
}) {
  return (
    <section className="space-y-2 rounded-md border bg-muted/20 p-3">
      <header className="flex flex-wrap items-baseline gap-2">
        <span className="rounded bg-primary px-2 py-0.5 font-mono text-[11px] font-semibold text-primary-foreground">
          {endpoint.method}
        </span>
        <code className="font-mono text-xs">{endpoint.path}</code>
        <span className="text-xs text-muted-foreground">— {endpoint.summary}</span>
      </header>
      <p className="break-all text-[11px] text-muted-foreground">
        完整 URL：<code className="rounded bg-muted px-1 py-0.5">{endpoint.fullUrl}</code>
      </p>
      <p className="text-xs text-muted-foreground">鉴权：{endpoint.auth}</p>
      {endpoint.requestParams?.length ? (
        <div className="overflow-hidden rounded-md border">
          <table className="w-full text-sm">
            <thead className="bg-muted/40 text-left text-[11px] uppercase tracking-wide text-muted-foreground">
              <tr>
                <th className="px-2 py-1.5">参数</th>
                <th className="px-2 py-1.5">类型</th>
                <th className="px-2 py-1.5">必填</th>
                <th className="px-2 py-1.5">说明</th>
              </tr>
            </thead>
            <tbody>
              {endpoint.requestParams.map((param) => (
                <tr key={param.name} className="border-t align-top">
                  <td className="px-2 py-1.5 font-mono text-xs">{param.name}</td>
                  <td className="px-2 py-1.5 font-mono text-xs">{param.type}</td>
                  <td className="px-2 py-1.5 text-xs">{param.required ? '是' : '否'}</td>
                  <td className="px-2 py-1.5 text-xs text-muted-foreground">
                    {param.description}
                    {param.notes ? <span className="block text-[11px]">— {param.notes}</span> : null}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : null}
      {endpoint.responseShape ? (
        <p className="text-xs text-muted-foreground">
          响应：<code className="rounded bg-muted px-1 py-0.5 text-[11px]">{endpoint.responseShape}</code>
        </p>
      ) : null}
      {endpoint.exampleResponse ? (
        <CodeBlock code={endpoint.exampleResponse.code} language="json" />
      ) : null}
    </section>
  )
}

// ---------------- MCP Tab ----------------

function McpTab({ isAuthenticated }: { isAuthenticated: boolean }) {
  const { t } = useI18n()
  const mcpInfoQuery = useQuery({
    queryKey: ['mcp-info'],
    queryFn: ({ signal }) => mcpInfo(signal),
    enabled: isAuthenticated,
  })
  const [showToken, setShowToken] = useState(false)

  const mcpEndpoint = useMemo(() => {
    if (typeof window === 'undefined') return apiUrl('/mcp')
    try {
      return new URL(apiUrl('/mcp'), window.location.origin).toString()
    } catch {
      return apiUrl('/mcp')
    }
  }, [])

  const mcpEnabled = mcpInfoQuery.data?.enabled ?? false
  const mcpToken = mcpInfoQuery.data?.token ?? null
  const mcpConfigSnippet = useMemo(
    () =>
      JSON.stringify(
        {
          mcpServers: {
            'aione-cli': {
              url: mcpEndpoint,
              ...(mcpEnabled && mcpToken
                ? { headers: { Authorization: `Bearer ${mcpToken}` } }
                : {}),
            },
          },
        },
        null,
        2,
      ),
    [mcpEndpoint, mcpEnabled, mcpToken],
  )

  return (
    <div className="space-y-5">
      <p className="text-sm text-muted-foreground">{t('settings.mcpEndpointHint')}</p>

      <div className="space-y-2">
        <label className="block text-sm font-medium">{t('settings.mcpEndpoint')}</label>
        <CopyableInput value={mcpEndpoint} />
      </div>

      <div className="space-y-2">
        <label className="block text-sm font-medium">{t('settings.mcpToken')}</label>
        {mcpEnabled && mcpToken ? (
          <>
            <div className="relative">
              <Input readOnly type={showToken ? 'text' : 'password'} value={mcpToken} className="pr-20 font-mono text-xs" />
              <div className="absolute right-1 top-1 flex items-center gap-1">
                <Button
                  type="button"
                  variant="ghost"
                  className="h-8 w-8 px-0"
                  onClick={() => setShowToken((value) => !value)}
                  aria-label={showToken ? t('settings.mcpHideToken') : t('settings.mcpShowToken')}
                  title={showToken ? t('settings.mcpHideToken') : t('settings.mcpShowToken')}
                >
                  {showToken ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  className="h-8 w-8 px-0"
                  onClick={() => void navigator.clipboard?.writeText(mcpToken)}
                  aria-label={t('settings.copy')}
                  title={t('settings.copy')}
                >
                  <Copy className="h-4 w-4" />
                </Button>
              </div>
            </div>
            <p className="text-xs text-muted-foreground">{t('settings.mcpTokenHint')}</p>
          </>
        ) : (
          <p className="text-xs text-muted-foreground">{t('settings.mcpTokenDisabled')}</p>
        )}
      </div>

      <div className="space-y-2">
        <label className="block text-sm font-medium">{t('settings.mcpConfigMethod')}</label>
        <p className="text-xs text-muted-foreground">{t('settings.mcpConfigHint')}</p>
        <CopyableCode code={mcpConfigSnippet} />
      </div>
    </div>
  )
}

function CopyableInput({ value }: { value: string }) {
  const { t } = useI18n()
  return (
    <div className="relative">
      <Input readOnly value={value} className="pr-12 font-mono text-xs" />
      <Button
        type="button"
        variant="ghost"
        className="absolute right-1 top-1 h-8 w-8 px-0"
        onClick={() => void navigator.clipboard?.writeText(value)}
        aria-label={t('settings.copy')}
        title={t('settings.copy')}
      >
        <Copy className="h-4 w-4" />
      </Button>
    </div>
  )
}

function CopyableCode({ code }: { code: string }) {
  const { t } = useI18n()
  return (
    <div className="relative">
      <pre className="max-h-48 overflow-auto rounded-md bg-muted p-3 pr-12 text-xs text-muted-foreground">{code}</pre>
      <Button
        type="button"
        variant="ghost"
        className="absolute right-1 top-1 h-8 w-8 px-0"
        onClick={() => void navigator.clipboard?.writeText(code)}
        aria-label={t('settings.copy')}
        title={t('settings.copy')}
      >
        <Copy className="h-4 w-4" />
      </Button>
    </div>
  )
}

// ---------------- Skills Tab ----------------

type SkillSummary = {
  id: string
  name: string
  summary: string
  source_path: string
}

function SkillsTab({ isAuthenticated }: { isAuthenticated: boolean }) {
  const { t } = useI18n()
  const skillsQuery = useQuery({
    queryKey: ['skills-list'],
    queryFn: ({ signal }) => api<{ skills: SkillSummary[] }>('/api/skills', { signal }),
    enabled: isAuthenticated,
  })

  const skills = skillsQuery.data?.skills ?? []

  return (
    <div className="space-y-4">
      <p className="text-sm text-muted-foreground">{t('skills.tabDescription')}</p>

      {skillsQuery.isLoading ? (
        <p className="text-sm text-muted-foreground">{t('common.loading')}…</p>
      ) : skillsQuery.isError ? (
        <p className="text-sm text-destructive">{t('skills.tabLoadFailed')}</p>
      ) : skills.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t('skills.tabEmpty')}</p>
      ) : (
        <ul className="space-y-3">
          {skills.map((skill) => (
            <SkillItem key={skill.id} skill={skill} />
          ))}
        </ul>
      )}

      <p className="text-xs text-muted-foreground">{t('skills.dialogFooter')}</p>
    </div>
  )
}

function SkillItem({ skill }: { skill: SkillSummary }) {
  const { t } = useI18n()
  const [copied, setCopied] = useState(false)

  async function handleDownload() {
    // 用浏览器原生方式触发下载，避免被 SPA 拦截。
    // 先 fetch 拿到 body（让 404 等错误走 fetch 抛出），再手动保存。
    try {
      const res = await fetch(apiUrl(`/api/skills/${encodeURIComponent(skill.id)}/download`), {
        credentials: 'include',
      })
      if (!res.ok) {
        throw new Error(t('skills.downloadFailed'))
      }
      const blob = await res.blob()
      const url = URL.createObjectURL(blob)
      const anchor = document.createElement('a')
      anchor.href = url
      anchor.download = `${skill.id}.SKILL.md`
      document.body.appendChild(anchor)
      anchor.click()
      document.body.removeChild(anchor)
      URL.revokeObjectURL(url)
    } catch {
      // 失败时退化为「复制可下载链接」，至少让用户能拿到原始 URL。
      try {
        await navigator.clipboard?.writeText(apiUrl(`/api/skills/${encodeURIComponent(skill.id)}/download`))
        setCopied(true)
        window.setTimeout(() => setCopied(false), 1600)
      } catch {
        // ignore
      }
    }
  }

  return (
    <li className="space-y-2 rounded-md border bg-muted/20 p-4">
      <div className="flex flex-wrap items-baseline justify-between gap-2">
        <h3 className="text-base font-semibold">{skill.name || skill.id}</h3>
        <code className="text-[11px] text-muted-foreground">{skill.source_path}</code>
      </div>
      {skill.summary ? (
        <p className="text-sm text-muted-foreground">{skill.summary}</p>
      ) : null}
      <div className="flex justify-end">
        <Button
          type="button"
          variant="outline"
          className="h-8 gap-1.5 px-2.5 text-xs"
          onClick={handleDownload}
          aria-label={t('skills.download')}
          title={t('skills.download')}
        >
          {copied ? <Check className="h-3.5 w-3.5" /> : <Download className="h-3.5 w-3.5" />}
          {copied ? t('skills.copied') : t('skills.download')}
        </Button>
      </div>
    </li>
  )
}