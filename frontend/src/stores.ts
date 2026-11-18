import { api } from './lib/api'
import { createCache } from './lib/cache'
import { createTasksStore } from './composables/useTasks'
import { createFieldsStore } from './composables/useFields'
import { createSessionStore } from './composables/useSession'

export const cache = createCache()
export const session = createSessionStore(api, cache)
export const tasks = createTasksStore(api, cache, { onSignedOut: () => session.expired() })
export const fields = createFieldsStore(api, cache)

// boot shows what this device has straight away, then asks the server.
export async function boot() {
  const cached = await tasks.hydrate()
  fields.useCached(cached.fieldDefs)
  const me = await session.check(!!cached.userId)
  if (me) {
    await Promise.all([tasks.start(me.id, cached.userId), fields.load()])
  } else if (session.state.status === 'offline' || session.state.status === 'offline-unknown') {
    // Try again when the connection comes back
    window.addEventListener('online', () => void boot(), { once: true })
  }
}
