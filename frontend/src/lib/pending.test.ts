import { describe, expect, it } from 'vitest'
import { applyPending, compareTasks } from './pending'
import { newUlid } from './ulid'
import { task } from '../test/tasks'

describe('applyPending', () => {
  const base = [task('a', 1, 'A', { order: 1000 }), task('b', 1, 'B', { order: 2000 })]

  it('lays queued changes over the server copy without touching it', () => {
    const out = applyPending(base, [
      { kind: 'create', taskId: 'c', at: '2026-11-18T13:00:00Z', task: { title: 'C', body: '', status: 'inbox', priority: 'whenever', fields: {} } },
      { kind: 'patch', taskId: 'a', baseVersion: 1, changes: { title: 'A edited' } },
      { kind: 'move', taskId: 'b', status: 'focus', afterId: null, beforeId: null },
    ])
    expect(out.map((t) => [t.title, t.status])).toEqual([['C', 'inbox'], ['A edited', 'inbox'], ['B', 'focus']])
    expect(base[0].title).toBe('A')
  })

  it('places a move between its neighbors', () => {
    const tasks = [task('a', 1, 'A', { order: 1000 }), task('b', 1, 'B', { order: 2000 }), task('c', 1, 'C', { order: 3000 })]
    const out = applyPending(tasks, [{ kind: 'move', taskId: 'c', status: 'inbox', afterId: 'a', beforeId: 'b' }])
    expect(out.map((t) => t.title)).toEqual(['A', 'C', 'B'])
  })

  it('drops deleted tasks', () => {
    expect(applyPending(base, [{ kind: 'delete', taskId: 'a', baseVersion: 1 }]).map((t) => t.id)).toEqual(['b'])
  })

  it('sorts by priority first, as the server does', () => {
    const tasks = [task('a', 1, 'A', { order: 1 }), task('b', 1, 'B', { order: 2, priority: 'now' }), task('c', 1, 'C', { order: 3, priority: 'soon' })]
    expect([...tasks].sort(compareTasks).map((t) => t.title)).toEqual(['B', 'C', 'A'])
  })
})

describe('newUlid', () => {
  it('makes sortable ids in the alphabet the server accepts', () => {
    const a = newUlid(1_700_000_000_000)
    const b = newUlid(1_700_000_000_001)
    expect(a).toMatch(/^[0-9A-HJKMNP-TV-Z]{26}$/)
    expect(a.slice(0, 10) < b.slice(0, 10)).toBe(true)
    expect(newUlid()).not.toBe(newUlid())
  })
})
