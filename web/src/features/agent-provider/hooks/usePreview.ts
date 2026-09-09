// web/src/features/agent-provider/hooks/usePreview.ts
import { useMutation } from '@tanstack/react-query'
import { agentProviderApi } from '../api'
import type { RenderedFile, RoleMappingInput } from '../types'

export interface PreviewVariables {
  provider_id: string
  default_model_id: string
  /**
   * Restrict the preview to a subset of roles. `null` (or omitted) means
   * "all roles for this agent" — matches the Rust `PreviewRequest.roles:
   * Option<Vec<String>>` semantics. JSON-serialised `null` decodes back as
   * `None` on the server.
   */
  roles?: string[] | null
  /** 仅 anthropic 系消费；空 → 全部角色继承默认模型。 */
  role_mappings?: RoleMappingInput[]
  /** 默认模型是否启用 1M 上下文。 */
  default_model_1m?: boolean
}

/**
 * Dry-run preview for the binding flow: renders config files against the
 * given (provider, model) without writing to disk or mutating the binding
 * row. The dialog (PR5) re-fires this as the operator changes provider /
 * model; `useMutation` does NOT auto-dedupe in-flight calls, so PR5 may
 * want to wrap with its own debounce / cancel-on-newest pattern.
 */
export function usePreviewBinding(agentId: string) {
  return useMutation({
    mutationFn: (vars: PreviewVariables) =>
      agentProviderApi.previewBinding(agentId, vars),
  })
}

export type PreviewResult = RenderedFile[]
