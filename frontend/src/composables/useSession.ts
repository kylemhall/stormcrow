import { reactive } from 'vue'
import { ApiError, type Api } from '../lib/api'
import type { Cache } from '../lib/cache'
import { DEFAULT_PRIORITY_LABELS, type Me, type Priority } from '../types'

// 'offline' means the server couldn't be reached but this device has the
// last signed-in user's lists, so they can keep working.
export type SessionStatus = 'loading' | 'signed-in' | 'signed-out' | 'offline' | 'offline-unknown'

export function createSessionStore(api: Api, cache: Cache) {
  const state = reactive({
    status: 'loading' as SessionStatus,
    me: null as Me | null,
    priorityLabels: { ...DEFAULT_PRIORITY_LABELS } as Record<Priority, string>,
  })

  function signedIn(me: Me) {
    state.me = me
    state.status = 'signed-in'
    for (const p of me.priorities) state.priorityLabels[p.key] = p.label
  }

  // Ask the server who is signed in. 'hasCache' says whether this device
  // has lists to fall back on when the server can't be reached.
  async function check(hasCache: boolean): Promise<Me | null> {
    try {
      const me = await api.me()
      signedIn(me)
      return me
    } catch (e) {
      if (e instanceof ApiError && e.status === 401) state.status = 'signed-out'
      else state.status = hasCache ? 'offline' : 'offline-unknown'
      return null
    }
  }

  function expired() {
    state.status = 'signed-out'
  }

  // Ends the session and removes everything this device kept.
  async function signOut() {
    await api.logout()
    await cache.clear()
    state.me = null
    state.status = 'signed-out'
  }

  return { state, check, expired, signOut }
}

export type SessionStore = ReturnType<typeof createSessionStore>
