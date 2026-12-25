/** Menus close with Escape or a click elsewhere, as people expect of them. */
const open = () => document.querySelectorAll<HTMLDetailsElement>('details.menu[open]')

export function closeMenus(event: Event) {
  for (const menu of open()) {
    if (event instanceof KeyboardEvent) {
      if (event.key !== 'Escape') continue
      if (menu.contains(document.activeElement)) menu.querySelector('summary')?.focus()
    } else if (menu.contains(event.target as Node)) continue
    menu.open = false
  }
}
