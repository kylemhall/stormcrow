import { priorityRank, type Op, type Status, type Task } from '../types'

export const STEP = 1000

// Same order as the server: most urgent first, then manual order, then age.
export function compareTasks(a: Task, b: Task): number {
  return (
    priorityRank(b.priority) - priorityRank(a.priority) ||
    a.order - b.order ||
    (a.created_at < b.created_at ? -1 : a.created_at > b.created_at ? 1 : 0) ||
    (a.id < b.id ? -1 : a.id > b.id ? 1 : 0)
  )
}

function listOf(tasks: Map<string, Task>, status: Status, except: string): Task[] {
  return [...tasks.values()].filter((t) => t.status === status && t.id !== except).sort(compareTasks)
}

// localOrder places a task between its new neighbors for display. The
// server picks the real value; fractions are fine until it answers.
export function localOrder(tasks: Map<string, Task>, id: string, status: Status, afterId: string | null, beforeId: string | null): number {
  const after = afterId ? tasks.get(afterId) : undefined
  const before = beforeId ? tasks.get(beforeId) : undefined
  if (after && before) return (after.order + before.order) / 2
  if (after) return after.order + STEP
  if (before) return before.order - STEP
  const list = listOf(tasks, status, id)
  return list.length ? Math.min(...list.map((t) => t.order)) - STEP : STEP
}

// applyPending lays the changes not yet sent over the server's copy, so the
// lists show what the user did even while offline.
export function applyPending(base: Iterable<Task>, ops: readonly Op[]): Task[] {
  const tasks = new Map<string, Task>()
  for (const t of base) tasks.set(t.id, { ...t, fields: { ...t.fields } })
  for (const op of ops) {
    const task = tasks.get(op.taskId)
    switch (op.kind) {
      case 'create':
        if (!task) {
          tasks.set(op.taskId, {
            id: op.taskId,
            title: op.task.title,
            body: op.task.body,
            status: op.task.status,
            priority: op.task.priority,
            priority_set_at: op.at,
            order: localOrder(tasks, op.taskId, op.task.status, null, null),
            version: 0,
            created_at: op.at,
            updated_at: op.at,
            fields: { ...op.task.fields },
            extra: {},
            submitted_by: null,
            submitted_at: null,
          })
        }
        break
      case 'patch':
        if (task) Object.assign(task, op.changes)
        break
      case 'move':
        if (task) {
          task.order = localOrder(tasks, op.taskId, op.status, op.afterId, op.beforeId)
          task.status = op.status
        }
        break
      case 'delete':
        tasks.delete(op.taskId)
        break
    }
  }
  return [...tasks.values()].sort(compareTasks)
}
