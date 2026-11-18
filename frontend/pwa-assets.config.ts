import { defineConfig, minimal2023Preset } from '@vite-pwa/assets-generator/config'

export default defineConfig({
  preset: {
    ...minimal2023Preset,
    maskable: { ...minimal2023Preset.maskable, resizeOptions: { background: '#1d2433' } },
    apple: { ...minimal2023Preset.apple, resizeOptions: { background: '#1d2433' } },
  },
  images: ['public/icon.svg'],
})
