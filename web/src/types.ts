export type ActionDefinition = {
  id: string
  name: string
  group: string
  type?: 'shell'
  action_type?: 'shell'
  cwd?: string
  env: Record<string, string>
  command: string
}

export type ActionRunStatus = 'running' | 'exited' | 'failed' | 'stopped'
export type ActionStatusFilter = ActionRunStatus | 'not_run'
export type ActivePanel = 'actions' | 'pm2'
export type ToastTone = 'success' | 'error'

export type ToastMessage = {
  id: number
  tone: ToastTone
  message: string
}

export type ActionRunEvent = {
  run_id: string
  action_id: string
  kind: 'log' | 'status'
  stream: string
  data: string
  status?: ActionRunStatus
  created_at: string
}

export type ActionRun = {
  id: string
  action_id: string
  action_name: string
  group: string
  rendered_command: string
  cwd?: string
  status: ActionRunStatus
  exit_code?: number
  started_at: string
  finished_at?: string
  logs: ActionRunEvent[]
}

export type Pm2Process = {
  id: number
  name: string
  status: string
  cpu: number
  memory: number
  restarts: number
  uptime?: number
  cwd?: string
  script?: string
  interpreter?: string
}

export type Pm2LogEvent = {
  stream: string
  data: string
}

export type ActionFormState = {
  name: string
  group: string
  cwd: string
  envText: string
  command: string
}

export type Pm2FormState = {
  name: string
  cwd: string
  command: string
}

export const emptyForm: ActionFormState = {
  name: '',
  group: 'default',
  cwd: '',
  envText: '',
  command: '',
}

export const emptyPm2Form: Pm2FormState = {
  name: '',
  cwd: '',
  command: '',
}
