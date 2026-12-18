import type { ActivePanel, TermGridLink } from '../types'

export type AppModule = 'actions' | 'pm2' | 'termGrid' | 'probe' | 'agentProvider' | 'runner'

export type ProbeSubPage = 'console-logs'

export function moduleForActivePanel(panel: ActivePanel): AppModule {
  if (panel === 'actions') return 'actions'
  if (panel === 'pm2') return 'pm2'
  if (panel === 'probe') return 'probe'
  if (panel === 'agent-provider') return 'agentProvider'
  if (panel === 'runner') return 'runner'
  return 'termGrid'
}

export function termGridLinkId(panel: ActivePanel): string | null {
  if (!panel.startsWith('term-grid:')) return null
  const id = panel.slice('term-grid:'.length)
  return id || null
}

export function resolveTermGridPanel(lastTermGridId: string | null, links: TermGridLink[]): ActivePanel {
  if (lastTermGridId && links.some((link) => link.id === lastTermGridId)) return `term-grid:${lastTermGridId}`
  if (links.length) return `term-grid:${links[0].id}`
  return 'term-grid:'
}
