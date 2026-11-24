import { ApiError, NetworkError, type Api } from '../lib/api'
import { compareTasks } from '../lib/pending'
import type { Task, ZohoSyncResult } from '../types'

// createFakeApi is an in-memory stand-in for the server with the same
// version rules: a write based on an old version gets a 412 carrying the
// current task. 'offline' makes every call fail as if the network were down.
export function createFakeApi() {
  const tasks = new Map<string, Task>()
  const calls: string[] = []
  let clock = 0
  const control = { offline: false, signedOut: false }
  // What the next Zoho sync reports; a test adds the synced tasks itself
  const zoho: { next: ZohoSyncResult } = { next: { ran: false, created: 0, updated: 0, closed: 0 } }
  const now = () => `2026-11-18T12:00:${String(++clock).padStart(2, '0')}Z`

  function gate(name: string) {
    calls.push(name)
    if (control.offline) throw new NetworkError('Failed to fetch')
    if (control.signedOut) throw new ApiError(401, 'sign in required', null)
  }
  const copy = (t: Task): Task => JSON.parse(JSON.stringify(t))
  function get(id: string): Task {
    const t = tasks.get(id)
    if (!t) throw new ApiError(404, 'not found', null)
    return t
  }
  function checkVersion(t: Task, base: number) {
    if (t.version !== base) throw new ApiError(412, 'this was changed elsewhere', { current: copy(t) })
  }
  function top(status: Task['status']): number {
    const orders = [...tasks.values()].filter((t) => t.status === status).map((t) => t.order)
    return orders.length ? Math.min(...orders) - 1000 : 1000
  }

  const api: Api = {
    async me() {
      gate('me')
      return { id: 'user-1', name: 'Kyle', email: 'kyle@bywatersolutions.com', priorities: [] }
    },
    async listTasks() {
      gate('listTasks')
      return [...tasks.values()].sort(compareTasks).map(copy)
    },
    async createTask(id, input) {
      gate('createTask')
      if (tasks.has(id)) return copy(tasks.get(id)!)
      const at = now()
      const t: Task = {
        id, ...input, priority_set_at: at, order: top(input.status), version: 1, created_at: at, updated_at: at,
        extra: {}, submitted_by: null, submitted_at: null,
      }
      tasks.set(id, t)
      return copy(t)
    },
    async patchTask(id, base, changes) {
      gate('patchTask')
      const t = get(id)
      checkVersion(t, base)
      Object.assign(t, JSON.parse(JSON.stringify(changes)), { version: t.version + 1, updated_at: now() })
      return copy(t)
    },
    async moveTask(id, status) {
      gate('moveTask')
      const t = get(id)
      if (t.status !== status) t.version++
      t.order = top(status)
      t.status = status
      return copy(t)
    },
    async deleteTask(id, base) {
      gate('deleteTask')
      checkVersion(get(id), base)
      tasks.delete(id)
    },
    getFields: async () => (gate('getFields'), { version: 1, fields: [] }),
    putFields: async (defs) => (gate('putFields'), { ...defs, version: defs.version + 1 }),
    resolve: async (_key, url) => (gate('resolve'), { value: { url, label: url } }),
    people: async () => (gate('people'), []),
    submit: async () => {
      gate('submit')
      throw new Error('not used')
    },
    sent: async () => (gate('sent'), []),
    tokens: async () => (gate('tokens'), []),
    createToken: async () => {
      gate('createToken')
      throw new Error('not used')
    },
    deleteToken: async () => void gate('deleteToken'),
    getZoho: async () => (gate('getZoho'), {
      configured: false, client_id: '', accounts_url: '', desk_url: '', org_id: '', projects_url: '', portal_id: '',
      desk_sync: false, projects_sync: false,
    }),
    putZoho: async () => {
      gate('putZoho')
      throw new Error('not used')
    },
    deleteZoho: async () => void gate('deleteZoho'),
    testZoho: async () => (gate('testZoho'), { ok: true }),
    putZohoSync: async () => {
      gate('putZohoSync')
      throw new Error('not used')
    },
    zohoSync: async () => {
      gate('zohoSync')
      const result = zoho.next
      zoho.next = { ran: false, created: 0, updated: 0, closed: 0 }
      return result
    },
    importZip: async () => {
      gate('importZip')
      throw new Error('not used')
    },
    logout: async () => void gate('logout'),
  }

  // Simulates an edit made on another device
  function editElsewhere(id: string, changes: Partial<Task>) {
    const t = get(id)
    Object.assign(t, changes, { version: t.version + 1 })
  }

  return { api, tasks, calls, control, zoho, editElsewhere }
}
