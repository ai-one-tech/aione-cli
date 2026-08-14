import { useEffect, useRef, useState } from 'react'
import Check from 'lucide-react/dist/esm/icons/check'
import Copy from 'lucide-react/dist/esm/icons/copy'
import { Button } from './ui/button'
import { cn } from '../lib/utils'

export type CodeLanguage = 'bash' | 'javascript' | 'typescript' | 'python' | 'go' | 'java' | 'json' | 'http' | 'text'

const languageLabels: Record<CodeLanguage, string> = {
  bash: 'curl',
  javascript: 'JavaScript',
  typescript: 'TypeScript',
  python: 'Python',
  go: 'Go',
  java: 'Java',
  json: 'JSON',
  http: 'HTTP',
  text: 'Text',
}

export function CodeBlock({
  code,
  language = 'text',
  filename,
  className,
}: {
  code: string
  language?: CodeLanguage
  filename?: string
  className?: string
}) {
  const [copied, setCopied] = useState(false)
  const resetTimer = useRef<number | null>(null)

  useEffect(
    () => () => {
      if (resetTimer.current !== null) window.clearTimeout(resetTimer.current)
    },
    [],
  )

  async function handleCopy() {
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(code)
      } else {
        const textarea = document.createElement('textarea')
        textarea.value = code
        textarea.style.position = 'fixed'
        textarea.style.opacity = '0'
        document.body.appendChild(textarea)
        textarea.select()
        document.execCommand('copy')
        document.body.removeChild(textarea)
      }
      setCopied(true)
      if (resetTimer.current !== null) window.clearTimeout(resetTimer.current)
      resetTimer.current = window.setTimeout(() => setCopied(false), 1600)
    } catch {
      setCopied(false)
    }
  }

  return (
    <div className={cn('overflow-hidden rounded-md border bg-slate-950 text-slate-100', className)}>
      <div className="flex items-center justify-between gap-2 border-b border-slate-800 bg-slate-900/80 px-3 py-1.5 text-xs">
        <div className="flex min-w-0 items-center gap-2">
          <span className="font-mono uppercase tracking-wide text-slate-400">{languageLabels[language]}</span>
          {filename && <span className="truncate font-mono text-slate-300">{filename}</span>}
        </div>
        <Button
          type="button"
          variant="ghost"
          className="h-7 gap-1 px-2 text-slate-300 hover:bg-slate-800 hover:text-slate-50"
          onClick={handleCopy}
          aria-label={copied ? 'Copied' : 'Copy code'}
          title={copied ? '已复制' : '复制代码'}
        >
          {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
          <span>{copied ? '已复制' : '复制'}</span>
        </Button>
      </div>
      <pre className="max-h-96 overflow-auto px-3 py-2 font-mono text-xs leading-relaxed">
        <code>{code}</code>
      </pre>
    </div>
  )
}