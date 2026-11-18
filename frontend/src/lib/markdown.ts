import MarkdownIt from 'markdown-it'
import DOMPurify from 'dompurify'

const md = new MarkdownIt({ html: false, linkify: true, breaks: true })

export function renderMarkdown(src: string): string {
  return DOMPurify.sanitize(md.render(src ?? ''), {
    ALLOWED_URI_REGEXP: /^(?:https?|mailto):/i,
  })
}

export function isExternalHref(href: string | null | undefined): href is string {
  return !!href && /^https?:\/\//i.test(href)
}

// handleLinkClick routes a click on an external anchor to open() and stops
// the webview from navigating away. Returns true when it handled the click.
export function handleLinkClick(ev: MouseEvent, open: (url: string) => void): boolean {
  const target = ev.target as Element | null
  const anchor = target?.closest?.('a[href]') as HTMLAnchorElement | null
  if (!anchor) return false
  const href = anchor.getAttribute('href')
  if (!isExternalHref(href)) return false
  ev.preventDefault()
  ev.stopPropagation()
  open(href)
  return true
}
