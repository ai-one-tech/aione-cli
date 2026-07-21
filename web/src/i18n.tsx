import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from 'react'

export type Language = 'zh-CN' | 'en-US'

type TranslationValues = Record<string, string | number>
type Translate = (key: string, values?: TranslationValues) => string

const translations: Record<Language, Record<string, string>> = {
  'zh-CN': {
    'common.add': '添加',
    'common.cancel': '取消',
    'common.clear': '清空',
    'common.close': '关闭',
    'common.delete': '删除',
    'common.edit': '编辑',
    'common.expand': '展开',
    'common.collapse': '收起',
    'common.loading': '加载中',
    'common.save': '保存',
    'common.saving': '保存中',
    'common.search': '搜索',
    'common.settings': '设置',
    'app.controlCenter': '控制中心',
    'app.searchPlaceholder': '搜索名称、命令、工作目录或环境变量',
    'app.clearSearch': '清除搜索',
    'app.signOut': '退出登录',
    'app.toggleTheme': '切换主题',
    'app.switchDark': '切换到深色模式',
    'app.switchLight': '切换到浅色模式',
    'app.actions': 'Actions',
    'app.linkTermGrid': '关联 TermGrid 项目',
    'app.unlink': '解除关联',
    'app.linkedScripts': '已关联的 .term-grid 脚本。',
    'auth.token': '认证令牌',
    'auth.signIn': '登录',
    'auth.signingIn': '登录中',
    'auth.loginFailed': '登录失败',
    'auth.logoutFailed': '退出登录失败',
    'settings.language': '显示语言',
    'settings.languageHint': '修改当前浏览器中页面与弹窗使用的语言。',
    'settings.chinese': '简体中文',
    'settings.english': 'English',
    'settings.logLines': '终端日志行数',
    'settings.logLinesHint': '控制 Action 与 PM2 终端最多显示和保留的最近日志行数。',
    'settings.invalidLogLines': '终端日志行数必须是大于 0 的整数',
    'settings.saved': '设置已保存',
    'settings.saveFailed': '保存设置失败',
    'action.add': '添加 Action',
    'action.edit': '编辑 Action',
    'action.view': '查看配置',
    'action.viewTitle': '查看 Action 配置',
    'action.copyCommand': '复制 Shell 命令',
    'action.delete': '删除 Action',
    'action.deleteConfirm': '确认删除 {name}？',
    'action.deleteHint': '删除后将移除该 Action 配置。',
    'action.name': '名称',
    'action.group': '分组',
    'action.groups': '分组',
    'action.workingDirectory': '工作目录',
    'action.environmentVariables': '环境变量',
    'action.environmentFile': '环境变量文件',
    'action.operationType': '操作类型',
    'action.shellCommand': 'Shell 命令',
    'action.description': '已配置的 Shell Action 及其最新日志。',
    'action.run': '运行',
    'action.restart': '重新运行',
    'action.stop': '停止',
    'action.history': '执行历史',
    'action.runningStatus': '运行状态',
    'action.clearGroupFilter': '清除分组筛选',
    'action.clearStatusFilter': '清除运行状态筛选',
    'action.noMatches': '没有符合当前筛选条件或搜索内容的 Action。',
    'action.loadFailed': 'Action 加载失败。',
    'action.createFailed': '创建 Action 失败',
    'action.updateFailed': '更新 Action 失败',
    'action.deleteFailed': '删除 Action 失败',
    'action.runStarted': 'Action 已开始运行',
    'action.runFailed': 'Action 运行失败',
    'action.runStopped': 'Action 已停止',
    'action.stopFailed': '停止 Action 失败',
    'action.runRestarted': 'Action 已重新运行',
    'action.restartFailed': '重新运行 Action 失败',
    'action.logsCleared': '日志已清空',
    'action.clearLogsFailed': '清空日志失败',
    'action.logsTitle': '{name} 日志',
    'action.logs': '日志',
    'action.noRunSelected': '未选择运行记录',
    'action.noLogOutput': '暂无日志输出。',
    'action.lastLogLines': '最近 {count} 行日志',
    'action.scrollLogBottom': '滚动到日志底部',
    'action.clearLogs': '清空日志',
    'action.expandLogs': '展开日志',
    'history.title': '{name} 执行历史',
    'history.executionHistory': '执行历史',
    'history.loading': '正在加载执行历史...',
    'history.loadFailed': '执行历史加载失败。',
    'history.empty': '暂无执行历史。',
    'history.noOutput': '无输出。',
    'history.lastLines': '显示最后 {visible} / {total} 行',
    'history.lines': '共 {count} 行',
    'history.started': '开始',
    'history.finished': '结束',
    'history.duration': '耗时',
    'history.exit': '退出码',
    'history.group': '分组',
    'pm2.description': 'PM2 托管进程及生命周期控制。',
    'pm2.flushLogs': '清空日志',
    'pm2.addTask': '添加 PM2 任务',
    'pm2.namespace': '命名空间',
    'pm2.namespaces': '命名空间',
    'pm2.processStatus': '进程状态',
    'pm2.clearNamespaceFilter': '清除命名空间筛选',
    'pm2.clearStatusFilter': '清除进程状态筛选',
    'pm2.notInstalled': '当前系统未安装 PM2，安装 PM2 后才可以使用此功能。',
    'pm2.installHint': '请在服务器终端执行以下命令安装并验证：',
    'pm2.noMatches': '没有符合当前筛选条件或搜索内容的 PM2 进程。',
    'pm2.start': '启动',
    'pm2.stop': '停止',
    'pm2.restart': '重启',
    'pm2.reload': '重载',
    'pm2.deleteProcess': '删除 PM2 进程',
    'pm2.deleteConfirm': '确认从 PM2 删除 {name}？',
    'pm2.deleteHint': '删除后该进程会从 PM2 进程列表中移除。',
    'pm2.logsTitle': '{name} PM2 日志',
    'pm2.logs': 'PM2 日志',
    'pm2.noProcessSelected': '未选择进程',
    'pm2.waitingLogs': '正在等待 PM2 日志输出。',
    'pm2.scrollLogBottom': '滚动到 PM2 日志底部',
    'pm2.clearLogs': '清空 PM2 日志',
    'pm2.expandLogs': '展开 PM2 日志',
    'pm2.cpu': 'CPU',
    'pm2.memory': '内存',
    'pm2.restarts': '重启次数',
    'pm2.uptime': '运行时长',
    'pm2.script': '脚本',
    'pm2.interpreter': '解释器',
    'pm2.createFailed': '创建 PM2 任务失败',
    'pm2.actionFailed': 'PM2 操作失败',
    'pm2.deleteFailed': '删除 PM2 进程失败',
    'pm2.logsFlushed': 'PM2 日志已清空',
    'pm2.processLogsFlushed': 'PM2 进程日志已清空',
    'pm2.flushFailed': '清空 PM2 日志失败',
    'pm2.stateSaved': 'PM2 状态已保存',
    'pm2.saveFailed': '保存 PM2 状态失败',
    'pm2.started': 'PM2 已启动',
    'pm2.stopped': 'PM2 已停止',
    'pm2.restarted': 'PM2 已重启',
    'pm2.reloaded': 'PM2 已重载',
    'termGrid.linkTitle': '关联 TermGrid 项目',
    'termGrid.projectPath': '项目路径',
    'termGrid.link': '关联',
    'termGrid.linkFailed': '关联 TermGrid 项目失败',
    'termGrid.unlinkTitle': '解除 TermGrid 关联',
    'termGrid.unlinkConfirm': '确认解除 {name} 的 TermGrid 关联？',
    'termGrid.unlinkHint': '解除后该项目的 .tg 命令会从当前界面移除，正在运行的关联脚本会先停止。',
    'termGrid.unlinkSuccess': 'TermGrid 关联已解除',
    'termGrid.unlinkFailed': '解除 TermGrid 关联失败',
    'status.not_run': '未运行',
    'status.running': '运行中',
    'status.exited': '已完成',
    'status.failed': '失败',
    'status.stopped': '已停止',
    'status.online': '在线',
    'status.stopping': '停止中',
    'status.errored': '异常',
    'status.launching': '启动中',
  },
  'en-US': {
    'common.add': 'Add', 'common.cancel': 'Cancel', 'common.clear': 'Clear', 'common.close': 'Close',
    'common.delete': 'Delete', 'common.edit': 'Edit', 'common.expand': 'Expand', 'common.collapse': 'Collapse',
    'common.loading': 'Loading', 'common.save': 'Save', 'common.saving': 'Saving', 'common.search': 'Search', 'common.settings': 'Settings',
    'app.controlCenter': 'Control Center', 'app.searchPlaceholder': 'Search name, command, cwd, or environment',
    'app.clearSearch': 'Clear search', 'app.signOut': 'Sign out', 'app.toggleTheme': 'Toggle theme',
    'app.switchDark': 'Switch to dark mode', 'app.switchLight': 'Switch to light mode', 'app.actions': 'Actions',
    'app.linkTermGrid': 'Link TermGrid project', 'app.unlink': 'Unlink', 'app.linkedScripts': 'Linked .term-grid scripts.',
    'auth.token': 'Auth token', 'auth.signIn': 'Sign in', 'auth.signingIn': 'Signing in',
    'auth.loginFailed': 'Login failed', 'auth.logoutFailed': 'Logout failed',
    'settings.language': 'Display language', 'settings.languageHint': 'Choose the language used by pages and dialogs in this browser.',
    'settings.chinese': '简体中文', 'settings.english': 'English', 'settings.logLines': 'Terminal log lines',
    'settings.logLinesHint': 'Controls the maximum number of recent log lines displayed and retained in Action and PM2 terminals.',
    'settings.invalidLogLines': 'Terminal log lines must be an integer greater than 0', 'settings.saved': 'Settings saved',
    'settings.saveFailed': 'Failed to save settings',
    'action.add': 'Add Action', 'action.edit': 'Edit Action', 'action.delete': 'Delete Action',
    'action.deleteConfirm': 'Confirm deletion of {name}?', 'action.deleteHint': 'The Action configuration will be removed after deletion.',
    'action.name': 'Name', 'action.group': 'Group', 'action.groups': 'Groups', 'action.workingDirectory': 'Working Directory',
    'action.environmentVariables': 'Environment Variables', 'action.environmentFile': 'Environment File',
    'action.operationType': 'Operation Type', 'action.shellCommand': 'Shell Command',
    'action.description': 'Configured shell Actions and their latest logs.', 'action.view': 'View configuration', 'action.viewTitle': 'View Action Configuration', 'action.copyCommand': 'Copy Shell command', 'action.run': 'Run', 'action.restart': 'Restart',
    'action.stop': 'Stop', 'action.history': 'Execution history', 'action.runningStatus': 'Running status',
    'action.clearGroupFilter': 'Clear group filter', 'action.clearStatusFilter': 'Clear running status filter',
    'action.noMatches': 'No Actions match the selected filters or search.', 'action.loadFailed': 'Actions failed to load.',
    'action.createFailed': 'Failed to create Action', 'action.updateFailed': 'Failed to update Action',
    'action.deleteFailed': 'Failed to delete Action', 'action.runStarted': 'Run started', 'action.runFailed': 'Run failed',
    'action.runStopped': 'Run stopped', 'action.stopFailed': 'Stop failed', 'action.runRestarted': 'Run restarted',
    'action.restartFailed': 'Restart failed', 'action.logsCleared': 'Logs cleared', 'action.clearLogsFailed': 'Failed to clear logs',
    'action.logsTitle': '{name} Logs', 'action.logs': 'Logs', 'action.noRunSelected': 'No run selected',
    'action.noLogOutput': 'No log output yet.', 'action.lastLogLines': 'Last {count} log lines',
    'action.scrollLogBottom': 'Scroll log to bottom', 'action.clearLogs': 'Clear logs', 'action.expandLogs': 'Expand logs',
    'history.title': '{name} History', 'history.executionHistory': 'Execution History', 'history.loading': 'Loading history...',
    'history.loadFailed': 'History failed to load.', 'history.empty': 'No execution history.', 'history.noOutput': 'No output.',
    'history.lastLines': 'Show the last {visible} / {total} lines', 'history.lines': '{count} lines',
    'history.started': 'started', 'history.finished': 'finished', 'history.duration': 'duration', 'history.exit': 'exit', 'history.group': 'group',
    'pm2.description': 'Managed PM2 processes and lifecycle controls.', 'pm2.flushLogs': 'Flush Logs', 'pm2.addTask': 'Add PM2 Task',
    'pm2.namespace': 'Namespace', 'pm2.namespaces': 'Namespaces', 'pm2.processStatus': 'Process status',
    'pm2.clearNamespaceFilter': 'Clear namespace filter', 'pm2.clearStatusFilter': 'Clear process status filter',
    'pm2.notInstalled': 'PM2 is not installed. Install PM2 to use this feature.',
    'pm2.installHint': 'Run the following commands in the server terminal to install and verify it:',
    'pm2.noMatches': 'No PM2 processes match the selected filters or search.', 'pm2.start': 'Start', 'pm2.stop': 'Stop',
    'pm2.restart': 'Restart', 'pm2.reload': 'Reload', 'pm2.deleteProcess': 'Delete PM2 Process',
    'pm2.deleteConfirm': 'Confirm deletion of {name} from PM2?', 'pm2.deleteHint': 'The process will be removed from the PM2 process list.',
    'pm2.logsTitle': '{name} PM2 Logs', 'pm2.logs': 'PM2 Logs', 'pm2.noProcessSelected': 'No process selected',
    'pm2.waitingLogs': 'Waiting for PM2 log output.', 'pm2.scrollLogBottom': 'Scroll PM2 log to bottom',
    'pm2.clearLogs': 'Clear PM2 logs', 'pm2.expandLogs': 'Expand PM2 logs', 'pm2.cpu': 'CPU', 'pm2.memory': 'Memory',
    'pm2.restarts': 'Restarts', 'pm2.uptime': 'Uptime', 'pm2.script': 'Script', 'pm2.interpreter': 'Interpreter',
    'pm2.createFailed': 'Failed to create PM2 task', 'pm2.actionFailed': 'PM2 action failed',
    'pm2.deleteFailed': 'Failed to delete PM2 process', 'pm2.logsFlushed': 'PM2 logs flushed',
    'pm2.processLogsFlushed': 'PM2 process logs flushed', 'pm2.flushFailed': 'Failed to flush PM2 logs',
    'pm2.stateSaved': 'PM2 state saved', 'pm2.saveFailed': 'Failed to save PM2 state', 'pm2.started': 'PM2 started',
    'pm2.stopped': 'PM2 stopped', 'pm2.restarted': 'PM2 restarted', 'pm2.reloaded': 'PM2 reloaded',
    'termGrid.linkTitle': 'Link TermGrid Project', 'termGrid.projectPath': 'Project Path', 'termGrid.link': 'Link',
    'termGrid.linkFailed': 'Failed to link TermGrid project', 'termGrid.unlinkTitle': 'Unlink TermGrid Project',
    'termGrid.unlinkConfirm': 'Confirm unlinking the TermGrid project {name}?',
    'termGrid.unlinkHint': 'Its .tg commands will be removed from this page and running linked scripts will be stopped first.',
    'termGrid.unlinkSuccess': 'TermGrid link removed', 'termGrid.unlinkFailed': 'Failed to remove TermGrid link',
    'status.not_run': 'Not run', 'status.running': 'Running', 'status.exited': 'Exited', 'status.failed': 'Failed',
    'status.stopped': 'Stopped', 'status.online': 'Online', 'status.stopping': 'Stopping', 'status.errored': 'Errored',
    'status.launching': 'Launching',
  },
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
    return localStorage.getItem('aione-cli-language') === 'en-US' ? 'en-US' : 'zh-CN'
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
