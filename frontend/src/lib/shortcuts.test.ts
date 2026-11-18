import { describe, expect, it, vi } from 'vitest'
import { comboOf, installShortcuts, isTyping } from './shortcuts'

describe('comboOf', () => {
  it('names keys and modifiers', () => {
    expect(comboOf(new KeyboardEvent('keydown', { key: 'j' }))).toBe('j')
    expect(comboOf(new KeyboardEvent('keydown', { key: 'Enter', metaKey: true }))).toBe('mod+enter')
    expect(comboOf(new KeyboardEvent('keydown', { key: 'Enter', ctrlKey: true }))).toBe('mod+enter')
    expect(comboOf(new KeyboardEvent('keydown', { key: ',', metaKey: true }))).toBe('mod+,')
    expect(comboOf(new KeyboardEvent('keydown', { key: 'Tab', shiftKey: true }))).toBe('shift+tab')
    expect(comboOf(new KeyboardEvent('keydown', { key: 'J', shiftKey: true }))).toBe('j')
  })
})

describe('installShortcuts', () => {
  it('fires handlers except while typing, unless allowed', () => {
    document.body.innerHTML = '<input id="i"><div id="d"></div>'
    const input = document.getElementById('i')!
    const div = document.getElementById('d')!
    const j = vi.fn()
    const esc = vi.fn()
    const off = installShortcuts({ j, escape: esc }, { allowWhileTyping: ['escape'] })

    div.dispatchEvent(new KeyboardEvent('keydown', { key: 'j', bubbles: true }))
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'j', bubbles: true }))
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    expect(j).toHaveBeenCalledTimes(1)
    expect(esc).toHaveBeenCalledTimes(1)

    off()
    div.dispatchEvent(new KeyboardEvent('keydown', { key: 'j', bubbles: true }))
    expect(j).toHaveBeenCalledTimes(1)
  })

  it('knows what typing looks like', () => {
    document.body.innerHTML = '<textarea id="t"></textarea><p id="p"></p>'
    expect(isTyping(document.getElementById('t'))).toBe(true)
    expect(isTyping(document.getElementById('p'))).toBe(false)
    expect(isTyping(null)).toBe(false)
  })
})
