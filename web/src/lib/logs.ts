export const logBottomThreshold = 8

export function stripAnsi(text: string) {
  return text.replace(
    // eslint-disable-next-line no-control-regex
    /[\u001b\u009b][[\]()#;?]*(?:(?:(?:[a-zA-Z\d]*(?:;[a-zA-Z\d]*)*)?\u0007)|(?:(?:\d{1,4}(?:;\d{0,4})*)?[\dA-PR-TZcf-nq-uy=><~]))/g,
    '',
  )
}

export function isScrolledToBottom(element: HTMLDivElement) {
  return element.scrollHeight - element.scrollTop - element.clientHeight <= logBottomThreshold
}

export function scrollElementToBottom(element?: HTMLDivElement | null) {
  if (element) element.scrollTop = element.scrollHeight
}

export function pm2LogClassName(stream: string) {
  if (stream === 'stderr' || stream === 'error') return 'text-rose-300'
  if (stream === 'status') return 'text-amber-200'
  return 'text-slate-300'
}

/**
 * Treat a log event as blank when its `data` is empty or only whitespace.
 * `pm2 logs --raw` occasionally emits empty lines between stream boundaries;
 * forwarding those to the renderer would produce a `[stdout]` row with no
 * payload. Skip them at the frontend to stay robust regardless of whether
 * the backend filters them out server-side.
 */
export function isBlankLogLine(data: string) {
  return data.trim().length === 0
}
