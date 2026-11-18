export type ShortcutMap = Record<string, (ev: KeyboardEvent) => void>

export function isTyping(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null
  if (!el || typeof el.tagName !== 'string') return false
  const tag = el.tagName.toLowerCase()
  return tag === 'input' || tag === 'textarea' || tag === 'select' || !!el.isContentEditable
}

// comboOf names a key event like "mod+enter" or "j". Shift is only part of
// the name for non-character keys, since for letters it changes the key.
export function comboOf(ev: KeyboardEvent): string {
  const parts: string[] = []
  if (ev.metaKey || ev.ctrlKey) parts.push('mod')
  if (ev.altKey) parts.push('alt')
  if (ev.shiftKey && ev.key.length > 1) parts.push('shift')
  parts.push(ev.key.toLowerCase())
  return parts.join('+')
}

export interface ShortcutOptions {
  allowWhileTyping?: string[]
}

export function installShortcuts(map: ShortcutMap, opts: ShortcutOptions = {}, root: Document = document): () => void {
  const allow = new Set(opts.allowWhileTyping ?? [])
  const listener = (ev: KeyboardEvent) => {
    if (ev.isComposing || ev.repeat && ev.key.length > 1) return
    const combo = comboOf(ev)
    const handler = map[combo]
    if (!handler) return
    if (isTyping(ev.target) && !allow.has(combo)) return
    ev.preventDefault()
    handler(ev)
  }
  root.addEventListener('keydown', listener)
  return () => root.removeEventListener('keydown', listener)
}
