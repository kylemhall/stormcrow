import { computed, reactive } from 'vue'
import { ApiError, isTransient, type Api } from '../lib/api'
import type { Cache } from '../lib/cache'
import { mergeOnReload, type DiskChange } from '../lib/merge'
import { errorMessage, notify } from '../lib/notices'
import { applyPending } from '../lib/pending'
import { newUlid } from '../lib/ulid'
import { STATUSES, type Op, type Priority, type Status, type Task, type TaskChanges, type ZohoSyncResult } from '../types'

export type SaveState = 'idle' | 'saving' | 'queued' | 'saved' | 'error'
export type View = Status | 'sent' | 'settings'

export interface TasksStoreOptions {
  saveDelay?: number
  retryDelays?: number[]
  onSignedOut?: () => void
}

export function clone<T>(v: T): T {
  return JSON.parse(JSON.stringify(v))
}

export function createTasksStore(api: Api, cache: Cache, opts: TasksStoreOptions = {}) {
  const saveDelay = opts.saveDelay ?? 600
  const retryDelays = opts.retryDelays ?? [2000, 5000, 15000, 60000]

  const state = reactive({
    view: 'inbox' as View,
    // The server's last copy of each task, and the changes not yet sent
    base: new Map<string, Task>(),
    ops: [] as Op[],
    loaded: false,
    loadError: '',
    online: true,
    selectedId: null as string | null,
    draft: null as Task | null,
    baseVersion: null as number | null,
    dirty: false,
    touched: false,
    saveError: '',
    // Tasks whose changes were refused because they changed elsewhere, with
    // the server's copy (null when deleted). Their queued changes wait until
    // the user chooses.
    conflicts: {} as Record<string, Task | null>,
  })

  const all = computed(() => applyPending(state.base.values(), state.ops))
  const lists = computed(() => {
    const out = { inbox: [], backlog: [], focus: [], done: [] } as Record<Status, Task[]>
    for (const t of all.value) out[t.status].push(t)
    return out
  })
  const counts = computed(() => {
    const out = {} as Record<Status, number>
    for (const s of STATUSES) out[s] = lists.value[s].length
    return out
  })
  const pendingCount = computed(() => state.ops.length)
  const diskChanged = computed<DiskChange>(() => {
    const id = state.draft?.id
    if (!id || !(id in state.conflicts)) return false
    return state.conflicts[id] ? 'modified' : 'deleted'
  })
  const saveState = computed<SaveState>(() => {
    const draft = state.draft
    if (!draft) return 'idle'
    if (state.saveError) return 'error'
    if (state.dirty || diskChanged.value) return 'idle'
    if (state.ops.some((o) => o.taskId === draft.id)) return state.online ? 'saving' : 'queued'
    return state.touched ? 'saved' : 'idle'
  })

  function find(id: string): Task | undefined {
    return all.value.find((t) => t.id === id)
  }

  let saveTimer: ReturnType<typeof setTimeout> | null = null
  let retryTimer: ReturnType<typeof setTimeout> | null = null
  let retryAttempt = 0
  let flushing: Promise<void> | null = null
  let inFlight: number | null = null

  // Ops are written to the device before they join the queue, one at a
  // time, so the queue order on disk matches the order they were made in.
  let enqueueChain: Promise<unknown> = Promise.resolve()
  function enqueue(op: Op): Promise<void> {
    const done = enqueueChain.then(async () => {
      op.seq = await cache.addOp(op)
      state.ops.push(op)
    })
    enqueueChain = done.catch(() => {})
    return done.then(() => {
      void flush()
    })
  }

  async function dropOps(predicate: (op: Op) => boolean) {
    const dropped = state.ops.filter((o) => predicate(o) && o.seq !== inFlight)
    if (!dropped.length) return
    state.ops = state.ops.filter((o) => !dropped.includes(o))
    await cache.deleteOps(dropped.map((o) => o.seq!))
  }

  async function setBase(task: Task) {
    state.base.set(task.id, task)
    await cache.putTask(task)
  }

  async function deleteBase(id: string) {
    state.base.delete(id)
    await cache.deleteTask(id)
  }

  // After the server accepts a change, later changes to the same task that
  // were based on the old version are based on the new one instead.
  async function rebase(id: string, from: number, to: number) {
    if (from === to) return
    for (const op of state.ops) {
      if (op.taskId === id && (op.kind === 'patch' || op.kind === 'delete') && op.baseVersion === from) {
        op.baseVersion = to
        await cache.putOp(op)
      }
    }
    if (state.draft?.id === id && state.baseVersion === from) state.baseVersion = to
  }

  function send(op: Op): Promise<Task | void> {
    switch (op.kind) {
      case 'create':
        return api.createTask(op.taskId, op.task)
      case 'patch':
        return api.patchTask(op.taskId, op.baseVersion, op.changes)
      case 'move':
        return api.moveTask(op.taskId, op.status, op.afterId, op.beforeId)
      case 'delete':
        return api.deleteTask(op.taskId, op.baseVersion)
    }
  }

  function refreshDraftFrom(id: string) {
    if (state.draft?.id !== id || state.dirty) return
    const fresh = find(id)
    if (fresh) state.draft = clone(fresh)
  }

  async function accepted(op: Op, task: Task | void) {
    const from =
      op.kind === 'create' ? 0 : op.kind === 'patch' ? op.baseVersion : (state.base.get(op.taskId)?.version ?? 0)

    // The server's copy goes in before the op comes out, so the task never
    // drops out of the list in between
    if (task) await setBase(task)
    else await deleteBase(op.taskId)
    state.ops = state.ops.filter((o) => o !== op)
    await cache.deleteOps([op.seq!])
    if (task) await rebase(op.taskId, from, task.version)
    refreshDraftFrom(op.taskId)
  }

  // A change was refused because the task changed (or went) elsewhere. The
  // open task asks the user; anything else quietly takes the server's copy.
  async function refused(op: Op, current: Task | null) {
    const id = op.taskId
    if (op.kind === 'delete' && !current) {
      await accepted(op, undefined)
      return
    }
    if (current) await setBase(current)
    else await deleteBase(id)
    if (state.draft?.id === id && op.kind !== 'delete') {
      state.conflicts[id] = current
      return
    }
    await dropOps((o) => o.taskId === id)
    const title = current?.title ?? find(id)?.title ?? 'A task'
    notify(
      op.kind === 'delete' ? `"${title}" wasn't deleted: it was changed elsewhere.` : `"${title}" was changed elsewhere, so your change to it wasn't saved.`,
      'error',
    )
  }

  function scheduleRetry() {
    if (retryTimer) return
    const delay = retryDelays[Math.min(retryAttempt, retryDelays.length - 1)]
    retryAttempt++
    retryTimer = setTimeout(() => {
      retryTimer = null
      void flush()
    }, delay)
  }

  // flush sends queued changes in order. It stops at the first one that
  // can't get through for now and tries again later. A call that arrives
  // while a run is going (say, the connection just came back) gets one more
  // pass once that run ends.
  let flushAgain = false
  function flush(): Promise<void> {
    if (flushing) {
      flushAgain = true
      return flushing
    }
    flushing = (async () => {
      do {
        flushAgain = false
        await doFlush()
      } while (flushAgain)
    })().finally(() => {
      flushing = null
      inFlight = null
    })
    return flushing
  }

  async function doFlush() {
    for (;;) {
      const op = state.ops.find((o) => !(o.taskId in state.conflicts))
      if (!op) return
      inFlight = op.seq!
      try {
        const task = await send(op)
        state.online = true
        retryAttempt = 0
        await accepted(op, task)
      } catch (e) {
        inFlight = null
        if (isTransient(e)) {
          state.online = false
          scheduleRetry()
          return
        }
        if (e instanceof ApiError && e.status === 401) {
          opts.onSignedOut?.()
          return
        }
        if (e instanceof ApiError && e.status === 412) {
          await refused(op, (e.body as { current: Task }).current)
          continue
        }
        if (e instanceof ApiError && e.status === 404 && op.kind !== 'create') {
          await refused(op, null)
          continue
        }
        // Anything else would fail the same way every time
        state.ops = state.ops.filter((o) => o !== op)
        await cache.deleteOps([op.seq!])
        if (state.draft?.id === op.taskId) state.saveError = errorMessage(e)
        notify(errorMessage(e), 'error')
      }
    }
  }

  // hydrate shows whatever this device kept, before the server answers.
  async function hydrate() {
    const cached = await cache.load()
    state.base = new Map(cached.tasks.map((t) => [t.id, t]))
    state.ops = cached.ops
    state.loaded = cached.tasks.length > 0 || cached.ops.length > 0
    return cached
  }

  // start runs once the server has said who is signed in. Another person's
  // data left on this device is removed first.
  async function start(userId: string, cachedUserId: string | null) {
    if (cachedUserId && cachedUserId !== userId) {
      await cache.clear()
      state.base = new Map()
      state.ops = []
      state.draft = null
      state.selectedId = null
    }
    await cache.setUser(userId)
    await flush()
    await refresh()
  }

  // reload takes the server's copy of every task. It returns whether the
  // server answered.
  async function reload(): Promise<boolean> {
    if (flushing) await flushing
    let tasks: Task[]
    try {
      tasks = await api.listTasks()
      state.online = true
    } catch (e) {
      if (e instanceof ApiError && e.status === 401) opts.onSignedOut?.()
      else if (isTransient(e)) state.online = false
      else state.loadError = errorMessage(e)
      state.loaded = true
      return false
    }
    state.base = new Map(tasks.map((t) => [t.id, t]))
    await cache.replaceTasks(tasks)
    for (const id of Object.keys(state.conflicts)) state.conflicts[id] = state.base.get(id) ?? null

    const freshById = new Map(all.value.map((t) => [t.id, t]))
    const merged = mergeOnReload({ draft: state.draft, dirty: state.dirty, baseVersion: state.baseVersion }, freshById)
    if (state.draft && merged.diskChanged) {
      state.conflicts[state.draft.id] = state.base.get(state.draft.id) ?? null
    } else if (merged.draft !== state.draft) {
      state.draft = merged.draft ? clone(merged.draft) : null
      state.baseVersion = merged.baseVersion
      if (!state.draft) state.selectedId = null
    }
    state.loadError = ''
    state.loaded = true
    return true
  }

  async function refresh() {
    if (await reload()) void syncZoho()
  }

  // syncZoho asks the server to bring in Zoho work. The server decides
  // whether a sync is due, so asking on every refresh costs little. Lists
  // are reloaded when the sync changed anything. Only a sync the person
  // asked for reports its failure.
  let zohoSyncing = false
  async function syncZoho(force = false): Promise<ZohoSyncResult | null> {
    if (zohoSyncing && !force) return null
    zohoSyncing = true
    try {
      const result = await api.zohoSync(force)
      if (result.ran && result.created + result.updated + result.closed > 0) await reload()
      return result
    } catch (e) {
      if (force) throw e
      return null
    } finally {
      zohoSyncing = false
    }
  }

  function setView(v: View) {
    state.view = v
  }

  function select(id: string | null) {
    if (id === state.selectedId) return
    if (state.draft && diskChanged.value) {
      notify('This task was changed elsewhere. Choose Reload or Keep mine before switching.', 'error')
      return
    }
    void saveDraftNow()
    state.selectedId = id
    state.saveError = ''
    state.dirty = false
    state.touched = false
    const task = id ? find(id) : undefined
    state.draft = task ? clone(task) : null
    state.baseVersion = task ? task.version : null
    if (id && !task) state.selectedId = null
  }

  function selectRelative(delta: number) {
    if (state.view === 'sent' || state.view === 'settings') return
    const list = lists.value[state.view]
    if (!list.length) return
    const i = state.selectedId ? list.findIndex((t) => t.id === state.selectedId) : -1
    const next = i < 0 ? (delta > 0 ? 0 : list.length - 1) : Math.min(list.length - 1, Math.max(0, i + delta))
    select(list[next].id)
  }

  async function create(title: string, status: Status, priority: Priority = 'whenever'): Promise<string> {
    const id = newUlid()
    await enqueue({
      kind: 'create',
      taskId: id,
      at: new Date().toISOString(),
      task: { title: title.trim() || 'Untitled', body: '', status, priority, fields: {} },
    })
    return id
  }

  function patch(p: TaskChanges) {
    if (!state.draft) return
    Object.assign(state.draft, p)
    state.dirty = true
    state.saveError = ''
    if (saveTimer) clearTimeout(saveTimer)
    saveTimer = setTimeout(() => {
      saveTimer = null
      void saveDraftNow()
    }, saveDelay)
  }

  // saveDraftNow queues the draft's content. Typing keeps adding to the
  // same queued change until it is sent, so a slow connection doesn't build
  // up a long queue.
  function saveDraftNow(): Promise<void> {
    if (saveTimer) {
      clearTimeout(saveTimer)
      saveTimer = null
    }
    const draft = state.draft
    if (!draft || !state.dirty || diskChanged.value) return Promise.resolve()
    const changes: TaskChanges = clone({ title: draft.title, body: draft.body, priority: draft.priority, fields: draft.fields })
    state.dirty = false
    state.touched = true
    const last = [...state.ops].reverse().find((o) => o.taskId === draft.id)
    if (last && last.seq !== inFlight && (last.kind === 'create' || last.kind === 'patch')) {
      if (last.kind === 'create') Object.assign(last.task, changes)
      else Object.assign(last.changes, changes)
      return cache.putOp(last).then(() => flush())
    }
    return enqueue({ kind: 'patch', taskId: draft.id, baseVersion: state.baseVersion ?? 0, changes })
  }

  function setPriority(priority: Priority): Promise<void> {
    if (!state.draft || state.draft.priority === priority) return Promise.resolve()
    patch({ priority })
    return saveDraftNow()
  }

  function move(id: string, status: Status, afterId: string | null = null, beforeId: string | null = null): Promise<void> {
    if (state.draft?.id === id) state.draft.status = status
    return enqueue({ kind: 'move', taskId: id, status, afterId, beforeId })
  }

  async function remove(id: string) {
    if (state.selectedId === id) {
      if (saveTimer) clearTimeout(saveTimer)
      saveTimer = null
      state.selectedId = null
      state.draft = null
      state.dirty = false
      state.baseVersion = null
    }
    delete state.conflicts[id]
    const neverSent = state.ops.some((o) => o.taskId === id && o.kind === 'create' && o.seq !== inFlight)
    await dropOps((o) => o.taskId === id)
    if (neverSent) return
    await enqueue({ kind: 'delete', taskId: id, baseVersion: state.base.get(id)?.version ?? 0 })
  }

  // Take the server's copy and drop the changes that were refused.
  async function reloadDraftFromDisk() {
    const draft = state.draft
    if (!draft) return
    const current = state.conflicts[draft.id]
    delete state.conflicts[draft.id]
    await dropOps((o) => o.taskId === draft.id)
    state.dirty = false
    if (current) {
      state.draft = clone(find(draft.id) ?? current)
      state.baseVersion = current.version
    } else {
      state.draft = null
      state.selectedId = null
      state.baseVersion = null
    }
  }

  // Write the draft over the server's copy, or bring it back as a new task
  // when it was deleted elsewhere.
  async function keepMine() {
    const draft = state.draft
    if (!draft) return
    const current = state.conflicts[draft.id]
    delete state.conflicts[draft.id]
    await dropOps((o) => o.taskId === draft.id)
    if (!current) {
      const id = newUlid()
      const mine = clone(draft)
      await enqueue({
        kind: 'create',
        taskId: id,
        at: new Date().toISOString(),
        task: { title: mine.title, body: mine.body, status: mine.status, priority: mine.priority, fields: mine.fields },
      })
      state.selectedId = id
      state.draft = clone(find(id)!)
      state.baseVersion = 0
      state.dirty = false
      state.touched = true
      return
    }
    state.baseVersion = current.version
    if (current.status !== draft.status) await enqueue({ kind: 'move', taskId: draft.id, status: draft.status, afterId: null, beforeId: null })
    state.dirty = true
    await saveDraftNow()
  }

  function init(): () => void {
    const onVisibility = () => {
      if (document.visibilityState === 'hidden') void saveDraftNow()
      else if (state.loaded) void flush().then(refresh)
    }
    const onOnline = () => void flush().then(refresh)
    document.addEventListener('visibilitychange', onVisibility)
    window.addEventListener('online', onOnline)
    const onPageHide = () => void saveDraftNow()
    window.addEventListener('pagehide', onPageHide)
    // Picks up changes from other devices and new items from other people
    const poll = setInterval(() => {
      if (document.visibilityState === 'visible' && state.loaded) void refresh()
    }, 60_000)
    return () => {
      document.removeEventListener('visibilitychange', onVisibility)
      window.removeEventListener('online', onOnline)
      window.removeEventListener('pagehide', onPageHide)
      clearInterval(poll)
      if (retryTimer) clearTimeout(retryTimer)
    }
  }

  return {
    state, all, lists, counts, pendingCount, diskChanged, saveState, init, hydrate, start, refresh, syncZoho, flush,
    setView, select, selectRelative, create, patch, saveDraftNow, setPriority, move, remove,
    reloadDraftFromDisk, keepMine,
  }
}

export type TasksStore = ReturnType<typeof createTasksStore>
