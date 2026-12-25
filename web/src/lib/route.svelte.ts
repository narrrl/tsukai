import { session } from './session.svelte'

/** The page shown, kept in the address so reload and back work. */
export const route = $state({ path: location.pathname, search: location.search })

function show() {
  route.path = location.pathname
  route.search = location.search
}

export function go(path: string) {
  // This page is older than the server: fetch the new one.
  if (session.updated) return location.assign(path)
  history.pushState(null, '', path)
  show()
  scrollTo(0, 0)
}

/** Change the address of this page without a step to go back to. */
export function settle(path: string) {
  history.replaceState(null, '', path)
  show()
}

addEventListener('popstate', show)

/** Take over plain clicks on links within the interface. */
export function onclick(event: MouseEvent) {
  const link = (event.target as Element).closest?.('a')
  if (!link || link.origin !== location.origin || link.target || link.hasAttribute('download')) return
  if (event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return
  event.preventDefault()
  go(link.pathname + link.search)
}
