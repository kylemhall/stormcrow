import type { Task } from '../types'

export function task(id: string, version: number, title = id, more: Partial<Task> = {}): Task {
  return {
    id,
    title,
    body: '',
    status: 'inbox',
    priority: 'whenever',
    priority_set_at: '2026-11-18T12:00:00Z',
    order: 1000,
    version,
    created_at: '2026-11-18T12:00:00Z',
    updated_at: '2026-11-18T12:00:00Z',
    fields: {},
    extra: {},
    submitted_by: null,
    submitted_at: null,
    ...more,
  }
}
