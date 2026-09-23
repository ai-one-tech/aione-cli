import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from 'react'
import translationZh from './i18n/locales/zh-CN/translation.json'
import translationEn from './i18n/locales/en-US/translation.json'

export type Language = 'zh-CN' | 'en-US'

type TranslationValues = Record<string, string | number>
export type Translate = (key: string, values?: TranslationValues) => string

type NestedTranslations = Record<string, unknown>

// 把嵌套 JSON（如 `agentProvider.providers.title`）展开为点分键的扁平字典。
function flattenTranslations(
  source: NestedTranslations,
  prefix = '',
): Record<string, string> {
  const out: Record<string, string> = {}
  for (const [key, value] of Object.entries(source)) {
    const nextKey = prefix ? `${prefix}.${key}` : key
    if (value && typeof value === 'object' && !Array.isArray(value)) {
      Object.assign(out, flattenTranslations(value as NestedTranslations, nextKey))
    } else if (typeof value === 'string') {
      out[nextKey] = value
    }
  }
  return out
}

const translations: Record<Language, Record<string, string>> = {
  'zh-CN': flattenTranslations(translationZh as NestedTranslations),
  'en-US': flattenTranslations(translationEn as NestedTranslations),
}

const I18nContext = createContext<{
  language: Language
  setLanguage: (language: Language) => void
  t: Translate
} | null>(null)

export function translate(language: Language, key: string, values?: TranslationValues) {
  let message = translations[language][key] ?? translations['zh-CN'][key] ?? key
  Object.entries(values ?? {}).forEach(([name, value]) => {
    message = message.split(`{${name}}`).join(String(value))
  })
  return message
}

export function statusLabel(t: Translate, status: string) {
  const key = `status.${status}`
  const label = t(key)
  return label === key ? status : label
}

export function I18nProvider({ children }: { children: ReactNode }) {
  const [language, setLanguage] = useState<Language>(() => {
    if (typeof window === 'undefined') return 'zh-CN'
    // 1) 用户在设置弹窗里显式选过的语言优先（任何非合法值都视为未设置）
    const stored = localStorage.getItem('aione-cli-language')
    if (stored === 'en-US' || stored === 'zh-CN') return stored
    // 2) 否则按浏览器语言推断：中文 → zh-CN，其它一律 → en-US
    const browser = navigator.language.toLowerCase()
    return browser.startsWith('zh') ? 'zh-CN' : 'en-US'
  })

  useEffect(() => {
    localStorage.setItem('aione-cli-language', language)
    document.documentElement.lang = language
  }, [language])

  const value = useMemo(() => {
    const t: Translate = (key, values) => translate(language, key, values)
    return { language, setLanguage, t }
  }, [language])

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>
}

export function useI18n() {
  const context = useContext(I18nContext)
  if (!context) throw new Error('useI18n must be used within I18nProvider')
  return context
}
