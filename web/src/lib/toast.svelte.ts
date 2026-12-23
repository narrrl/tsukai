/** Short words at the edge of the screen on what was just done. */
export const toasts = $state<{ id: number; text: string }[]>([])

let last = 0
export function toast(text: string) {
  const id = ++last
  toasts.push({ id, text })
  if (toasts.length > 3) toasts.shift()
  setTimeout(() => {
    const at = toasts.findIndex((one) => one.id === id)
    if (at >= 0) toasts.splice(at, 1)
  }, Math.max(4000, text.length * 70))
}
