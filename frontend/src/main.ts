import { createApp } from 'vue'
import { registerSW } from 'virtual:pwa-register'
import App from './App.vue'
import { installExternalLinkHandler } from './lib/links'
import { boot } from './stores'
import './style.css'

// Links in task bodies and fields open in a new tab, or the browser when
// installed, so the app itself never navigates away.
installExternalLinkHandler((url) => {
  window.open(url, '_blank', 'noopener,noreferrer')
})

registerSW({ immediate: true })
createApp(App).mount('#app')
void boot()
