import { handleLinkClick } from './markdown'

// One capture-phase listener covers every external anchor in the app:
// markdown bodies, link chips, settings.
export function installExternalLinkHandler(open: (url: string) => void, root: Document = document): () => void {
  const listener = (ev: MouseEvent) => {
    handleLinkClick(ev, open)
  }
  root.addEventListener('click', listener, true)
  return () => root.removeEventListener('click', listener, true)
}
