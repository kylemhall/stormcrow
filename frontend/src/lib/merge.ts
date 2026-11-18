import type { Task } from '../types'

export type DiskChange = false | 'modified' | 'deleted'

export interface MergeInput {
  draft: Task | null
  dirty: boolean
  baseVersion: number | null
}

export interface MergeResult {
  draft: Task | null
  diskChanged: DiskChange
  baseVersion: number | null
}

// mergeOnReload decides what happens to the open draft when the lists are
// refreshed from the server. The lists themselves are always replaced.
export function mergeOnReload(cur: MergeInput, freshById: Map<string, Task>): MergeResult {
  if (!cur.draft) return { draft: null, diskChanged: false, baseVersion: null }
  const fresh = freshById.get(cur.draft.id)
  if (!fresh) {
    if (cur.dirty) return { draft: cur.draft, diskChanged: 'deleted', baseVersion: cur.baseVersion }
    return { draft: null, diskChanged: false, baseVersion: null }
  }
  if (!cur.dirty) return { draft: fresh, diskChanged: false, baseVersion: fresh.version }
  if (fresh.version !== cur.baseVersion) {
    return { draft: cur.draft, diskChanged: 'modified', baseVersion: cur.baseVersion }
  }
  return { draft: cur.draft, diskChanged: false, baseVersion: cur.baseVersion }
}
