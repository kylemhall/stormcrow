import { describe, expect, it } from 'vitest'
import { mergeOnReload } from './merge'
import { task } from '../test/tasks'

describe('mergeOnReload', () => {
  const fresh = new Map([['a', task('a', 2, 'from the server')]])

  it('does nothing without a draft', () => {
    expect(mergeOnReload({ draft: null, dirty: false, baseVersion: null }, fresh)).toEqual({ draft: null, diskChanged: false, baseVersion: null })
  })

  it('replaces a clean draft with the server copy', () => {
    const r = mergeOnReload({ draft: task('a', 1), dirty: false, baseVersion: 1 }, fresh)
    expect(r.draft?.title).toBe('from the server')
    expect(r.baseVersion).toBe(2)
    expect(r.diskChanged).toBe(false)
  })

  it('keeps a dirty draft and flags a change elsewhere', () => {
    const draft = task('a', 1, 'mine')
    const r = mergeOnReload({ draft, dirty: true, baseVersion: 1 }, fresh)
    expect(r.draft).toBe(draft)
    expect(r.diskChanged).toBe('modified')
    expect(r.baseVersion).toBe(1)
  })

  it('treats a dirty draft whose base matches the server as our own echo', () => {
    const draft = task('a', 2, 'mine')
    const r = mergeOnReload({ draft, dirty: true, baseVersion: 2 }, fresh)
    expect(r.draft).toBe(draft)
    expect(r.diskChanged).toBe(false)
  })

  it('clears a clean draft whose task is gone', () => {
    const r = mergeOnReload({ draft: task('gone', 1), dirty: false, baseVersion: 1 }, fresh)
    expect(r.draft).toBeNull()
    expect(r.diskChanged).toBe(false)
  })

  it('keeps a dirty draft whose task is gone and says so', () => {
    const draft = task('gone', 1)
    const r = mergeOnReload({ draft, dirty: true, baseVersion: 1 }, fresh)
    expect(r.draft).toBe(draft)
    expect(r.diskChanged).toBe('deleted')
  })
})
