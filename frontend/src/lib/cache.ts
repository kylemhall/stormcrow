import Dexie, { type Table } from 'dexie'
import type { FieldDef, Op, Task } from '../types'

interface Meta {
  key: string
  value: unknown
}

// Everything kept on the device: the server's last copy of each task, the
// changes not yet sent, and who they belong to. Signing out deletes it all.
class CacheDb extends Dexie {
  tasks!: Table<Task, string>
  outbox!: Table<Op, number>
  meta!: Table<Meta, string>

  constructor(name: string) {
    super(name)
    this.version(1).stores({ tasks: 'id', outbox: '++seq, taskId', meta: 'key' })
  }
}

export interface CachedState {
  userId: string | null
  tasks: Task[]
  ops: Op[]
  fieldDefs: FieldDef[] | null
}

export interface Cache {
  load(): Promise<CachedState>
  setUser(userId: string): Promise<void>
  setFieldDefs(defs: FieldDef[]): Promise<void>
  replaceTasks(tasks: Task[]): Promise<void>
  putTask(task: Task): Promise<void>
  deleteTask(id: string): Promise<void>
  addOp(op: Op): Promise<number>
  putOp(op: Op): Promise<void>
  deleteOps(seqs: number[]): Promise<void>
  clear(): Promise<void>
}

export function createCache(name = 'stormcrow'): Cache {
  const db = new CacheDb(name)
  const meta = async <T>(key: string): Promise<T | null> => ((await db.meta.get(key))?.value as T | undefined) ?? null
  return {
    async load() {
      return {
        userId: await meta<string>('userId'),
        tasks: await db.tasks.toArray(),
        ops: await db.outbox.orderBy('seq').toArray(),
        fieldDefs: await meta<FieldDef[]>('fieldDefs'),
      }
    },
    setUser: async (userId) => void (await db.meta.put({ key: 'userId', value: userId })),
    setFieldDefs: async (defs) => void (await db.meta.put({ key: 'fieldDefs', value: JSON.parse(JSON.stringify(defs)) })),
    replaceTasks: (tasks) =>
      db.transaction('rw', db.tasks, async () => {
        await db.tasks.clear()
        await db.tasks.bulkPut(JSON.parse(JSON.stringify(tasks)))
      }),
    putTask: async (task) => void (await db.tasks.put(JSON.parse(JSON.stringify(task)))),
    deleteTask: (id) => db.tasks.delete(id),
    addOp: async (op) => (await db.outbox.add(JSON.parse(JSON.stringify(op)))) as number,
    putOp: async (op) => void (await db.outbox.put(JSON.parse(JSON.stringify(op)))),
    deleteOps: (seqs) => db.outbox.bulkDelete(seqs),
    clear: () =>
      db.transaction('rw', db.tasks, db.outbox, db.meta, async () => {
        await Promise.all([db.tasks.clear(), db.outbox.clear(), db.meta.clear()])
      }),
  }
}
