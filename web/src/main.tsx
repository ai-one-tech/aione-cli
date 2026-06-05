import { QueryClient, QueryClientProvider, useQuery } from '@tanstack/react-query'
import React from 'react'
import ReactDOM from 'react-dom/client'
import { Terminal, History, Boxes } from 'lucide-react'
import { Card } from './components/ui/card'
import './styles.css'

type CommandDefinition = {
  id: string
  name: string
  group: string
  description?: string
  command: string
}

type SessionMeta = {
  id: string
  name: string
  cwd?: string
  env: Record<string, string>
  created_at: string
}

async function api<T>(path: string): Promise<T> {
  const response = await fetch(path)
  if (!response.ok) throw new Error(await response.text())
  return response.json()
}

function JsonPanel({ value }: { value: unknown }) {
  return <pre className="mt-3 max-h-96 overflow-auto rounded-lg bg-slate-950 p-3 text-xs text-slate-300">{JSON.stringify(value, null, 2)}</pre>
}

function App() {
  const commands = useQuery({ queryKey: ['commands'], queryFn: () => api<CommandDefinition[]>('/api/commands') })
  const sessions = useQuery({ queryKey: ['sessions'], queryFn: () => api<SessionMeta[]>('/api/sessions'), refetchInterval: 3000 })
  const runs = useQuery({ queryKey: ['runs'], queryFn: () => api('/api/runs'), refetchInterval: 3000 })

  return (
    <main className="min-h-screen bg-slate-950 p-6 text-slate-100">
      <section className="mx-auto max-w-7xl space-y-6">
        <Card className="bg-gradient-to-br from-slate-900 to-slate-950">
          <p className="text-sm font-medium text-cyan-300">local-first CLI manager</p>
          <h1 className="mt-1 text-3xl font-bold tracking-tight">Aione CLI</h1>
          <p className="mt-2 max-w-3xl text-slate-300">Start one local service, manage persistent shell sessions, execute configured commands with placeholders, and inspect raw plus JSON-parsed output.</p>
        </Card>
        <div className="grid gap-4 md:grid-cols-3">
          <Card>
            <h2 className="flex items-center gap-2 font-semibold"><Boxes className="h-4 w-4 text-cyan-300" /> Commands</h2>
            <JsonPanel value={commands.data ?? commands.error?.message ?? 'Loading'} />
          </Card>
          <Card>
            <h2 className="flex items-center gap-2 font-semibold"><Terminal className="h-4 w-4 text-cyan-300" /> Sessions</h2>
            <JsonPanel value={sessions.data ?? sessions.error?.message ?? 'Loading'} />
          </Card>
          <Card>
            <h2 className="flex items-center gap-2 font-semibold"><History className="h-4 w-4 text-cyan-300" /> Runs</h2>
            <JsonPanel value={runs.data ?? runs.error?.message ?? 'Loading'} />
          </Card>
        </div>
      </section>
    </main>
  )
}

ReactDOM.createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <QueryClientProvider client={new QueryClient()}>
      <App />
    </QueryClientProvider>
  </React.StrictMode>,
)
