import { toast } from './toast.svelte'

/** One thing a button does: whether it runs, and what went wrong. */
export class Task {
  busy = $state(false)
  error = $state('')

  async run(work: () => Promise<string | void>) {
    if (this.busy) return
    this.busy = true
    this.error = ''
    try {
      const done = await work()
      if (done) toast(done)
    } catch (error) {
      this.error = error instanceof Error ? error.message : String(error)
    } finally {
      this.busy = false
    }
  }
}

/** Load now and every few seconds while the page is shown. */
export function live(load: () => Promise<void>, seconds: number) {
  $effect(() => {
    let timer = 0
    let over = false
    const round = async () => {
      if (!document.hidden) await load().catch(() => {})
      if (!over) timer = setTimeout(round, seconds * 1000)
    }
    round()
    return () => {
      over = true
      clearTimeout(timer)
    }
  })
}
