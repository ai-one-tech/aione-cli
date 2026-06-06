import type { ToastMessage, ToastTone } from '../types'

function toastClassName(tone: ToastTone) {
  return tone === 'success'
    ? 'border-emerald-400/40 bg-emerald-400/15 text-emerald-50'
    : 'border-rose-400/40 bg-rose-400/15 text-rose-50'
}

export function ToastStack({ toasts }: { toasts: ToastMessage[] }) {
  return (
    <div className="pointer-events-none fixed right-4 top-4 z-[60] flex w-[calc(100vw-2rem)] max-w-sm flex-col gap-2">
      {toasts.map((toast) => (
        <div
          key={toast.id}
          role="status"
          className={`pointer-events-auto rounded-md border px-4 py-3 text-sm font-medium shadow-xl backdrop-blur ${toastClassName(toast.tone)}`}
        >
          {toast.message}
        </div>
      ))}
    </div>
  )
}
