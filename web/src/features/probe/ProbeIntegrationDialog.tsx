import { useEffect, useMemo, useState } from 'react'
import Check from 'lucide-react/dist/esm/icons/check'
import Copy from 'lucide-react/dist/esm/icons/copy'
import { CodeBlock } from '../../components/CodeBlock'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { Input } from '../../components/ui/input'
import { cn } from '../../lib/utils'
import { useI18n } from '../../i18n'
import {
  applyProbeBaseUrl,
  probeSkillToMarkdown,
  renderProbeSkillEndpoints,
  renderProbeSkillSections,
  resolveProbeBaseUrl,
  type ProbeIntegrationCodeSample,
  type ProbeIntegrationEndpoint,
  type ProbeIntegrationSection,
} from '../../lib/probeSkill'

type TabId = 'guide' | 'endpoints'

export function ProbeIntegrationDialog({
  open,
  onClose,
}: {
  open: boolean
  onClose: () => void
}) {
  const { t } = useI18n()
  const [tab, setTab] = useState<TabId>('guide')
  const [copied, setCopied] = useState(false)
  const [baseUrl, setBaseUrl] = useState<string>(() => resolveProbeBaseUrl())

  // 每次打开弹窗重新计算一次，确保上报地址跟随运行时变化
  useEffect(() => {
    if (open) setBaseUrl(resolveProbeBaseUrl())
  }, [open])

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

  const tabItems: { id: TabId; label: string }[] = [
    { id: 'guide', label: t('tools.tabs.guide') },
    { id: 'endpoints', label: t('tools.tabs.endpoints') },
  ]

  return (
    <Dialog
      open={open}
      onClose={onClose}
      title={t('tools.integrationTitle')}
      className="max-w-4xl"
    >
      <div className="space-y-4">
        <p className="text-xs text-muted-foreground">
          {t('tools.integrationSubtitle')}
        </p>

        <BaseUrlPanel baseUrl={baseUrl} onCopy={handleCopyBaseUrl} />

        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex gap-1 rounded-md border bg-muted/40 p-1">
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

        {tab === 'guide' && <GuideTab sections={sections} />}
        {tab === 'endpoints' && <EndpointsTab endpoints={endpoints} />}
      </div>
    </Dialog>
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
      <Input readOnly value={baseUrl} className="h-8 text-xs font-mono text-xs" />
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
        <table className="w-full text-xs">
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
      <h3 className="text-sm font-semibold">{section.title}</h3>
      <p className="text-xs leading-relaxed text-muted-foreground">{section.body}</p>
      {section.bullets?.length ? (
        <ul className="list-disc space-y-1 pl-5 text-xs text-muted-foreground">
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
        {sample.filename ? <span className="ml-2 font-mono text-[11px] text-muted-foreground/80">{sample.filename}</span> : null}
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
          <table className="w-full text-xs">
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