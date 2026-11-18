import { reactive } from 'vue'

export interface Notice {
  id: number
  text: string
  kind: 'info' | 'error'
}

export const notices = reactive<Notice[]>([])
let seq = 0

export function notify(text: string, kind: Notice['kind'] = 'info', ms = kind === 'error' ? 8000 : 3000) {
  const id = ++seq
  notices.push({ id, text, kind })
  setTimeout(() => dismiss(id), ms)
}

export function dismiss(id: number) {
  const i = notices.findIndex((n) => n.id === id)
  if (i >= 0) notices.splice(i, 1)
}

export function errorMessage(e: unknown): string {
  if (e instanceof Error) return e.message
  if (typeof e === 'string') return e
  try {
    return JSON.stringify(e)
  } catch {
    return String(e)
  }
}
