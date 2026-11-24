import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createCache, type Cache } from '../lib/cache'
import { notices } from '../lib/notices'
import { createFakeApi } from '../test/fakeApi'
import { createTasksStore, type TasksStore } from './useTasks'

let n = 0
let server: ReturnType<typeof createFakeApi>
let cache: Cache
let store: TasksStore
let signedOut: number

function makeStore() {
  return createTasksStore(server.api, cache, { saveDelay: 10, retryDelays: [60_000], onSignedOut: () => signedOut++ })
}

beforeEach(async () => {
  server = createFakeApi()
  // A fresh database per test, so nothing leaks between them
  cache = createCache(`test-${++n}`)
  signedOut = 0
  store = makeStore()
  await store.hydrate()
  await store.start('user-1', null)
  notices.splice(0)
})

const titles = (s = store) => s.lists.value.inbox.map((t) => t.title)

describe('creating', () => {
  it('shows a new task at once and sends it', async () => {
    const id = await store.create('First', 'inbox')
    expect(titles()).toEqual(['First'])
    await store.flush()
    expect(server.tasks.get(id)?.title).toBe('First')
    expect(store.state.ops).toEqual([])
    expect(store.state.base.get(id)?.version).toBe(1)
  })

  it('keeps tasks made offline on the device and sends them in order later', async () => {
    server.control.offline = true
    await store.create('One', 'inbox')
    await store.create('Two', 'inbox')
    await store.flush()
    expect(store.state.online).toBe(false)
    expect(titles()).toEqual(['Two', 'One'])
    expect(server.tasks.size).toBe(0)

    // The tab closes and opens again, still offline
    const reopened = makeStore()
    const cached = await reopened.hydrate()
    expect(cached.ops).toHaveLength(2)
    expect(titles(reopened)).toEqual(['Two', 'One'])

    server.control.offline = false
    await reopened.flush()
    expect([...server.tasks.values()].map((t) => t.title).sort()).toEqual(['One', 'Two'])
    expect(reopened.state.ops).toEqual([])
    expect(await cache.load().then((c) => c.ops)).toEqual([])
  })
})

describe('editing', () => {
  it('saves edits and rebases later edits on the new version', async () => {
    const id = await store.create('Draft', 'inbox')
    await store.flush()
    store.select(id)
    store.patch({ title: 'Edited once' })
    await store.saveDraftNow()
    await store.flush()
    store.patch({ title: 'Edited twice', body: 'notes' })
    await store.saveDraftNow()
    await store.flush()
    expect(server.tasks.get(id)).toMatchObject({ title: 'Edited twice', body: 'notes', version: 3 })
    expect(store.saveState.value).toBe('saved')
  })

  it('folds edits made before a task was ever sent into its create', async () => {
    server.control.offline = true
    const id = await store.create('Offline', 'inbox')
    store.select(id)
    store.patch({ title: 'Offline, renamed', priority: 'today' })
    await store.saveDraftNow()
    expect(store.state.ops).toHaveLength(1)
    expect(store.saveState.value).toBe('queued')

    server.control.offline = false
    await store.flush()
    expect(server.tasks.get(id)).toMatchObject({ title: 'Offline, renamed', priority: 'today', version: 1 })
    expect(server.calls.filter((c) => c === 'patchTask')).toHaveLength(0)
  })

  it('rebases a queued edit after an earlier move changes the version', async () => {
    const id = await store.create('Task', 'inbox')
    await store.flush()
    server.control.offline = true
    store.select(id)
    await store.move(id, 'focus')
    store.patch({ body: 'written offline after moving' })
    await store.saveDraftNow()
    expect(store.state.ops).toHaveLength(2)
    expect(store.lists.value.focus.map((t) => t.title)).toEqual(['Task'])

    server.control.offline = false
    await store.flush()
    expect(server.tasks.get(id)).toMatchObject({ status: 'focus', body: 'written offline after moving', version: 3 })
    expect(store.state.conflicts).toEqual({})
  })
})

describe('conflicts', () => {
  async function editedElsewhereWhileOffline() {
    const id = await store.create('Shared', 'inbox')
    await store.flush()
    store.select(id)
    server.control.offline = true
    store.patch({ title: 'Mine' })
    await store.saveDraftNow()
    await store.flush()
    server.editElsewhere(id, { title: 'Theirs' })
    server.control.offline = false
    await store.flush()
    return id
  }

  it('stops and asks instead of overwriting a change made elsewhere', async () => {
    const id = await editedElsewhereWhileOffline()
    expect(store.diskChanged.value).toBe('modified')
    expect(server.tasks.get(id)?.title).toBe('Theirs')
    expect(store.state.ops).toHaveLength(1)
    expect(store.state.draft?.title).toBe('Mine')
  })

  it('keeps mine on top of their version', async () => {
    const id = await editedElsewhereWhileOffline()
    await store.keepMine()
    await store.flush()
    expect(store.diskChanged.value).toBe(false)
    expect(server.tasks.get(id)).toMatchObject({ title: 'Mine', version: 3 })
  })

  it('takes theirs and drops my change', async () => {
    const id = await editedElsewhereWhileOffline()
    await store.reloadDraftFromDisk()
    expect(store.state.draft?.title).toBe('Theirs')
    expect(store.state.ops).toEqual([])
    expect(server.tasks.get(id)?.title).toBe('Theirs')
  })

  it('offers to restore a task deleted elsewhere as a new one', async () => {
    const id = await store.create('Doomed', 'inbox')
    await store.flush()
    store.select(id)
    server.control.offline = true
    store.patch({ body: 'important notes' })
    await store.saveDraftNow()
    await store.flush()
    server.tasks.delete(id)
    server.control.offline = false
    await store.flush()
    expect(store.diskChanged.value).toBe('deleted')

    await store.keepMine()
    await store.flush()
    const restored = [...server.tasks.values()]
    expect(restored).toHaveLength(1)
    expect(restored[0]).toMatchObject({ title: 'Doomed', body: 'important notes' })
    expect(restored[0].id).not.toBe(id)
  })

  it('notices a change elsewhere while typing, on refresh', async () => {
    const id = await store.create('Shared', 'inbox')
    await store.flush()
    store.select(id)
    store.patch({ title: 'typing…' })
    server.editElsewhere(id, { title: 'Theirs' })
    await store.refresh()
    expect(store.diskChanged.value).toBe('modified')
    expect(store.state.draft?.title).toBe('typing…')
  })
})

describe('syncing Zoho', () => {
  it('asks for a sync on refresh, and reloads the lists when it changed something', async () => {
    server.calls.splice(0)
    const at = '2026-11-24T12:00:00Z'
    server.tasks.set('zoho-1', {
      id: 'zoho-1', title: 'SIP holds', body: '', status: 'inbox', priority: 'this_week', priority_set_at: at,
      order: 0, version: 1, created_at: at, updated_at: at, fields: {}, extra: {}, submitted_by: null,
      submitted_at: null,
    })
    server.zoho.next = { ran: true, created: 1, updated: 0, closed: 0 }
    await store.refresh()
    await vi.waitFor(() => expect(titles()).toEqual(['SIP holds']))
    expect(server.calls).toEqual(['listTasks', 'zohoSync', 'listTasks'])
  })

  it('does not reload after a sync that changed nothing', async () => {
    server.calls.splice(0)
    await store.refresh()
    await vi.waitFor(() => expect(server.calls).toEqual(['listTasks', 'zohoSync']))
  })

  it('keeps a failed background sync quiet, but reports one the person asked for', async () => {
    server.control.signedOut = true
    expect(await store.syncZoho()).toBeNull()
    expect(notices).toEqual([])
    await expect(store.syncZoho(true)).rejects.toThrow('sign in required')
  })
})

describe('deleting', () => {
  it('never sends a task that was created and deleted offline', async () => {
    server.control.offline = true
    const id = await store.create('Oops', 'inbox')
    await store.remove(id)
    server.control.offline = false
    server.calls.splice(0)
    await store.flush()
    expect(server.calls).toEqual([])
    expect(server.tasks.size).toBe(0)
    expect(titles()).toEqual([])
  })

  it('does not delete a task that changed elsewhere, and says so', async () => {
    const id = await store.create('Keep me', 'inbox')
    await store.flush()
    server.editElsewhere(id, { title: 'Edited elsewhere' })
    await store.remove(id)
    await store.flush()
    expect(server.tasks.has(id)).toBe(true)
    expect(titles()).toEqual(['Edited elsewhere'])
    expect(notices.map((n) => n.text).join()).toContain("wasn't deleted")
  })
})

describe('sessions', () => {
  it('stops and reports when the session has ended, keeping the queue', async () => {
    server.control.signedOut = true
    await store.create('After expiry', 'inbox')
    await store.flush()
    expect(signedOut).toBeGreaterThan(0)
    expect(store.state.ops).toHaveLength(1)
  })

  it("removes another person's data from the device", async () => {
    await store.create('Kyle task', 'inbox')
    await store.flush()
    const next = makeStore()
    await next.hydrate()
    expect(titles(next)).toEqual(['Kyle task'])
    server.tasks.clear()
    await next.start('user-2', 'user-1')
    expect(titles(next)).toEqual([])
    expect((await cache.load()).tasks).toEqual([])
  })

  it('clears everything on sign-out', async () => {
    server.control.offline = true
    await store.create('Unsent', 'inbox')
    await cache.clear()
    const cached = await cache.load()
    expect(cached).toEqual({ userId: null, tasks: [], ops: [], fieldDefs: null })
  })
})
