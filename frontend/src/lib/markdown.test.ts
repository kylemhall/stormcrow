import { describe, expect, it, vi } from 'vitest'
import { handleLinkClick, isExternalHref, renderMarkdown } from './markdown'

describe('renderMarkdown', () => {
  it('links bare URLs and markdown links', () => {
    const html = renderMarkdown('see https://example.com/a and [ticket](https://desk.zoho.com/x)')
    expect(html).toContain('<a href="https://example.com/a">https://example.com/a</a>')
    expect(html).toContain('<a href="https://desk.zoho.com/x">ticket</a>')
  })

  it('strips scripts, event handlers and javascript: links', () => {
    const html = renderMarkdown('<script>alert(1)</script> [x](javascript:alert(1)) <img src=x onerror=alert(1)> <a href="https://ok">ok</a>')
    const el = document.createElement('div')
    el.innerHTML = html
    expect(el.querySelectorAll('script, img').length).toBe(0)
    expect(el.querySelectorAll('[onerror]').length).toBe(0)
    for (const a of el.querySelectorAll('a')) expect(a.getAttribute('href')).toMatch(/^https?:/)
    // Raw HTML is shown as text, never interpreted.
    expect(el.textContent).toContain('<script>')
  })

  it('keeps line breaks and lists', () => {
    const html = renderMarkdown('one\ntwo\n\n- a\n- b')
    expect(html).toContain('<br>')
    expect(html).toContain('<li>a</li>')
  })
})

describe('isExternalHref', () => {
  it('accepts http(s) only', () => {
    expect(isExternalHref('https://x')).toBe(true)
    expect(isExternalHref('HTTP://x')).toBe(true)
    expect(isExternalHref('#anchor')).toBe(false)
    expect(isExternalHref('/relative')).toBe(false)
    expect(isExternalHref('mailto:a@b')).toBe(false)
    expect(isExternalHref(null)).toBe(false)
  })
})

describe('handleLinkClick', () => {
  function click(html: string, selector: string) {
    document.body.innerHTML = html
    const target = document.querySelector(selector)!
    const ev = new MouseEvent('click', { bubbles: true, cancelable: true })
    Object.defineProperty(ev, 'target', { value: target })
    const open = vi.fn()
    const handled = handleLinkClick(ev, open)
    return { handled, open, ev }
  }

  it('opens external anchors and cancels navigation', () => {
    const { handled, open, ev } = click('<a href="https://example.com">x</a>', 'a')
    expect(handled).toBe(true)
    expect(open).toHaveBeenCalledWith('https://example.com')
    expect(ev.defaultPrevented).toBe(true)
  })

  it('finds the anchor from a nested element', () => {
    const { handled, open } = click('<a href="https://example.com"><code>x</code></a>', 'code')
    expect(handled).toBe(true)
    expect(open).toHaveBeenCalledWith('https://example.com')
  })

  it('ignores anchors that are not external and non-anchors', () => {
    expect(click('<a href="#top">x</a>', 'a').handled).toBe(false)
    expect(click('<button>x</button>', 'button').handled).toBe(false)
  })
})
