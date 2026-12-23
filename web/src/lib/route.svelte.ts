/** The page shown, kept in the address so reload and back work. */
export const route = $state({ path: location.pathname })

export function go(path: string) {
  history.pushState(null, '', path)
  route.path = path
  scrollTo(0, 0)
}

addEventListener('popstate', () => (route.path = location.pathname))

/** Take over plain clicks on links within the interface. */
export function onclick(event: MouseEvent) {
  const link = (event.target as Element).closest?.('a')
  if (!link || link.origin !== location.origin || link.target) return
  if (event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return
  event.preventDefault()
  go(link.pathname)
}
