import { api } from './lib/api'
import { createCache } from './lib/cache'
import { createTasksStore } from './composables/useTasks'
import { createFieldsStore } from './composables/useFields'
import { createSessionStore } from './composables/useSession'

export const cache = createCache()
export const session = createSessionStore(api, cache)
export const tasks = createTasksStore(api, cache, { onSignedOut: () => session.expired() })
export const fields = createFieldsStore(api, cache)

const RETRY_DELAYS = [5_000, 15_000, 30_000, 60_000]
let attempt = 0

// boot shows what this device has straight away, then asks the server.
export async function boot() {
  const cached = await tasks.hydrate()
  fields.useCached(cached.fieldDefs)
  await connect(cached.userId)
}

async function connect(cachedUserId: string | null) {
  const me = await session.check(!!cachedUserId)
  if (me) {
    attempt = 0
    await Promise.all([tasks.start(me.id, cachedUserId), fields.load()])
    return
  }
  if (session.state.status !== 'offline' && session.state.status !== 'offline-unknown') return
  tasks.state.online = false

  // The browser's online event only helps when the device lost its network;
  // if the server was the one away, only trying again will notice it is back
  let retried = false
  const retry = () => {
    if (retried) return
    retried = true
    window.removeEventListener('online', retry)
    void connect(cachedUserId)
  }
  window.addEventListener('online', retry)
  setTimeout(retry, RETRY_DELAYS[Math.min(attempt++, RETRY_DELAYS.length - 1)])
}
