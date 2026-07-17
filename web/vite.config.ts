import react from '@vitejs/plugin-react'
import { codeInspectorPlugin } from 'code-inspector-plugin'
import { defineConfig } from 'vite'

export default defineConfig({
  plugins: [
    codeInspectorPlugin({
      bundler: 'vite',
      behavior: {
        copy: true,
        defaultAction: 'copy',
      },
      launchType: 'open',
    }),
    react(),
  ],
  server: {
    allowedHosts: true,
  },
})
