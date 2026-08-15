import { useEffect, useMemo, useState } from 'react'
import Check from 'lucide-react/dist/esm/icons/check'
import Copy from 'lucide-react/dist/esm/icons/copy'
import { CodeBlock } from '../../components/CodeBlock'
import { Button } from '../../components/ui/button'
import { Dialog } from '../../components/ui/dialog'
import { useI18n } from '../../i18n'
import {
  resolveSkillMcpBaseUrl,
  renderSkills,
  type SkillCodeSample,
  type SkillDefinition,
  type SkillUsageExample,
} from '../../lib/skills'

export function SkillsDialog({
  open,
  onClose,
}: {
  open: boolean
  onClose: () => void
}) {
  const { t } = useI18n()
  const [baseUrl, setBaseUrl] = useState<string>(() => resolveSkillMcpBaseUrl())

  // 每次打开弹窗重新计算 baseUrl，跟随运行时变化
  useEffect(() => {
    if (open) setBaseUrl(resolveSkillMcpBaseUrl())
  }, [open])

  const skills = useMemo(() => renderSkills(baseUrl), [baseUrl])

  return (
    <Dialog
      open={open}
      onClose={onClose}
      title={t('skills.dialogTitle')}
      className="max-w-4xl"
    >
      <div className="space-y-4">
        <p className="text-sm text-muted-foreground">{t('skills.dialogSubtitle')}</p>

        <BaseUrlHint baseUrl={baseUrl} />

        <div className="space-y-5">
          {skills.map((skill) => (
            <SkillCard key={skill.id} skill={skill} />
          ))}
        </div>

        <p className="text-xs text-muted-foreground">{t('skills.dialogFooter')}</p>
      </div>
    </Dialog>
  )
}

function BaseUrlHint({ baseUrl }: { baseUrl: string }) {
  const { t } = useI18n()
  const [copied, setCopied] = useState(false)

  async function handleCopy() {
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(baseUrl)
      }
    } catch {
      // ignore
    }
    setCopied(true)
    window.setTimeout(() => setCopied(false), 1500)
  }

  return (
    <div className="space-y-1.5 rounded-md border bg-muted/30 p-3">
      <p className="text-xs font-medium text-muted-foreground">{t('skills.baseUrlLabel')}</p>
      <div className="flex items-center gap-2">
        <code className="flex-1 break-all rounded bg-background px-2 py-1 font-mono text-xs">
          {baseUrl}
        </code>
        <Button
          type="button"
          variant="ghost"
          className="h-7 gap-1 px-2 text-xs"
          onClick={handleCopy}
          aria-label={copied ? t('skills.copied') : t('skills.copy')}
          title={copied ? t('skills.copied') : t('skills.copy')}
        >
          {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
          {copied ? t('skills.copied') : t('skills.copy')}
        </Button>
      </div>
      <p className="text-xs text-muted-foreground">{t('skills.baseUrlHint')}</p>
    </div>
  )
}

function SkillCard({ skill }: { skill: SkillDefinition }) {
  const { t } = useI18n()
  return (
    <section className="space-y-3 rounded-md border bg-muted/20 p-4">
      <header className="space-y-1">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <h3 className="text-base font-semibold">{skill.name}</h3>
          <code className="text-[11px] text-muted-foreground">{skill.sourcePath}</code>
        </div>
        <p className="text-sm text-muted-foreground">{skill.summary}</p>
      </header>

      <div className="space-y-2">
        <p className="text-xs font-medium uppercase tracking-wide text-muted-foreground">
          {t('skills.installTitle')}
        </p>
        <ol className="space-y-3 pl-4 text-sm">
          {skill.installSteps.map((step, index) => (
            <li key={index} className="list-decimal space-y-1.5">
              <p className="font-medium">{step.title}</p>
              <p className="text-muted-foreground">{step.description}</p>
              {step.code ? <CopyableCode code={step.code} /> : null}
            </li>
          ))}
        </ol>
      </div>

      <div className="space-y-2">
        <p className="text-xs font-medium uppercase tracking-wide text-muted-foreground">
          {t('skills.usageTitle')}
        </p>
        <ul className="space-y-3 pl-4 text-sm">
          {skill.usage.map((example, index) => (
            <UsageRow key={index} example={example} />
          ))}
        </ul>
      </div>
    </section>
  )
}

function CopyableCode({ code }: { code: SkillCodeSample }) {
  const { t } = useI18n()
  const [copied, setCopied] = useState(false)

  async function handleCopy() {
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(code.code)
      }
    } catch {
      // ignore
    }
    setCopied(true)
    window.setTimeout(() => setCopied(false), 1500)
  }

  return (
    <div className="space-y-1.5">
      <CodeBlock code={code.code} language={code.language} />
      <div className="flex justify-end">
        <Button
          type="button"
          variant="ghost"
          className="h-7 gap-1 px-2 text-xs"
          onClick={handleCopy}
          aria-label={copied ? t('skills.copied') : t('skills.copy')}
          title={copied ? t('skills.copied') : t('skills.copy')}
        >
          {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
          {copied ? t('skills.copied') : t('skills.copy')}
        </Button>
      </div>
    </div>
  )
}

function UsageRow({ example }: { example: SkillUsageExample }) {
  const { t } = useI18n()
  const [copied, setCopied] = useState(false)

  async function handleCopy() {
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(example.prompt)
      }
    } catch {
      // ignore
    }
    setCopied(true)
    window.setTimeout(() => setCopied(false), 1500)
  }

  return (
    <li className="list-disc space-y-1.5">
      <div className="flex flex-wrap items-start justify-between gap-2 rounded border bg-background px-2 py-1.5">
        <p className="font-mono text-xs">{example.prompt}</p>
        <Button
          type="button"
          variant="ghost"
          className="h-6 gap-1 px-2 text-[11px]"
          onClick={handleCopy}
          aria-label={copied ? t('skills.copied') : t('skills.copy')}
          title={copied ? t('skills.copied') : t('skills.copy')}
        >
          {copied ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
          {copied ? t('skills.copied') : t('skills.copy')}
        </Button>
      </div>
      <p className="text-xs text-muted-foreground">{example.agentBehavior}</p>
    </li>
  )
}
