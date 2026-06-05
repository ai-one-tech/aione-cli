import type { Config } from 'tailwindcss'

export default {
  darkMode: ['class'],
  content: ['./index.html', './src/**/*.{ts,tsx}'],
  theme: {
    extend: {
      colors: {
        border: 'hsl(217 32% 17%)',
        background: 'hsl(222 47% 11%)',
        foreground: 'hsl(210 40% 98%)',
      },
    },
  },
  plugins: [require('tailwindcss-animate')],
} satisfies Config
