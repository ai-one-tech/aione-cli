import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import React from 'react'
import ReactDOM from 'react-dom/client'
import { App } from './App'
import { I18nProvider } from './i18n'
import './styles.css'

// 全局默认值：把"切回面板时自动 refetch"关掉，改为只依赖 SSE / mutation
// 来更新缓存。这样：
// - 首次进入 term-grid tab 时：actions/pm2/probe 都不会触发 refetch。
// - 切回 pm2 tab 时：如果 cache 仍 fresh（被 SSE 持续更新），不会重新
//   发请求；只有用户主动做了 mutation（创建/删除/重启进程）触发了
//   `invalidateQueries` 时才会重拉。
// - `staleTime: Infinity` 配合 SSE 推送保证：除非服务端主动 invalidate，
//   cache 永远不过期、永远不自动 refetch。
const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: Infinity,
      refetchOnMount: false,
      refetchOnWindowFocus: false,
      refetchOnReconnect: false,
    },
  },
})

ReactDOM.createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <QueryClientProvider client={queryClient}>
      <I18nProvider>
        <App />
      </I18nProvider>
    </QueryClientProvider>
  </React.StrictMode>,
)
