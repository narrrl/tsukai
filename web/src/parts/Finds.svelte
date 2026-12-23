<script lang="ts">
  import { get, post } from '../lib/api'
  import { bytes, when } from '../lib/format'
  import { Task } from '../lib/task.svelte'
  import type { Find, Watch } from '../lib/types'
  import Say from './Say.svelte'

  /** What a look back found, to choose from, and what was left out or failed. */
  let { watch, changed }: { watch: Watch; changed: () => Promise<void> } = $props()

  type State = 'found' | 'failed' | 'passed'
  let lists = $state<Partial<Record<State, Find[]>>>({})
  let left = $state<string[]>([])
  let words = $state('')
  let order = $state('new')
  const task = new Task()
  const load = async (state: State) => {
    lists[state] = await get<Find[]>(`/errands/${watch.id}/finds?state=${state}`)
  }
  // Again when there are more or fewer of them.
  $effect(() => {
    if (watch.found[0] && !watch.looking_back) void load('found').catch(() => {})
    else lists.found = undefined
  })

  const found = $derived(lists.found ?? [])
  const orders: Record<string, (a: Find, b: Find) => number> = {
    new: (a, b) => (b.published ?? 0) - (a.published ?? 0),
    title: (a, b) => a.title.localeCompare(b.title, 'en', { numeric: true }),
    size: (a, b) => (b.size ?? 0) - (a.size ?? 0),
  }
  const shown = $derived(found.filter((one) => words.toLowerCase().split(/\s+/).every((word) => one.title.toLowerCase().includes(word))).sort(orders[order]))
  const out = $derived(new Set(left))
  const skipped = $derived(found.filter((one) => out.has(one.release)))
  const count = $derived(watch.found[0] - skipped.length)
  const size = $derived(watch.found[1] - skipped.reduce((sum, one) => sum + (one.size ?? 0), 0))
  function tick(ones: Find[], on: boolean) {
    const own = new Set(ones.map((one) => one.release))
    left = on ? left.filter((one) => !own.has(one)) : [...new Set([...left, ...own])]
  }
  const send = (path: string, body: unknown, done: string) => task.run(async () => {
    await post(`/errands/${watch.id}/${path}`, body)
    left = []
    await changed()
    for (const state of ['failed', 'passed'] as const) if (lists[state]) await load(state)
    return done
  })
</script>

{#if found.length}
  <div class="row">
    <input type="search" bind:value={words} placeholder="Find among them" aria-label="Find among them" />
    <select aria-label="Order" bind:value={order}><option value="new">Newest first</option><option value="title">By title</option><option value="size">Largest first</option></select>
    <button class="link small" onclick={() => tick(shown, true)}>Tick {words ? 'these' : 'all'}</button>
    <button class="link small" onclick={() => tick(shown, false)}>Untick {words ? 'these' : 'all'}</button>
  </div>
  <ul class="list finds">
    {#each shown as one (one.release)}
      <li>
        <label class="tick">
          <input type="checkbox" checked={!out.has(one.release)} onchange={(event) => tick([one], event.currentTarget.checked)} />
          <span class="name">{one.title} <span class="soft small">{[one.size && bytes(one.size), one.published && when(one.published)].filter(Boolean).join(', ')}</span></span>
        </label>
      </li>
    {:else}<li class="soft">None of them has these words.</li>{/each}
  </ul>
  {#if watch.found[0] > found.length}<p class="warn small">Only the latest {found.length} are listed. The {watch.found[0] - found.length} before them are downloaded as well.</p>{/if}
  <div class="row">
    <button class="main" disabled={task.busy || !count} onclick={() => send('take', { except: left }, 'They are downloaded a few at a time.')}>Download {count} {count === 1 ? 'release' : 'releases'}{size > 0 ? `, ${bytes(size)}` : ''}</button>
    <button disabled={task.busy} onclick={() => send('stop', { state: 'found' }, 'Left out.')}>None of them</button>
  </div>
{/if}
{#if watch.wanted[0]}
  <p class="row"><span>{watch.wanted[0]} {watch.wanted[0] === 1 ? 'waits' : 'wait'} for {watch.wanted[0] === 1 ? 'its' : 'their'} turn{watch.wanted[1] ? `, ${bytes(watch.wanted[1])}` : ''}</span><button class="link small" disabled={task.busy} onclick={() => send('stop', { state: 'wanted' }, 'Left out.')}>Leave them out</button></p>
{/if}
{#snippet rest(state: State, title: string, action: string)}
  <details ontoggle={(event) => { if (event.currentTarget.open) void load(state).catch(() => {}) }}>
    <summary class="small">{title}</summary>
    <ul class="list finds">
      {#each lists[state] ?? [] as one (one.release)}
        <li class="row spread"><span class="name grow">{one.title} <span class="soft small">{[one.size && bytes(one.size), one.error].filter(Boolean).join(', ')}</span></span><button disabled={task.busy} onclick={() => send('take', { only: [one.release] }, 'It has its turn soon.')}>{action}</button></li>
      {/each}
    </ul>
  </details>
{/snippet}
{#if watch.failed[0]}{@render rest('failed', `${watch.failed[0]} could not be read`, 'Try again')}{/if}
{#if watch.passed[0]}{@render rest('passed', `${watch.passed[0]} left out`, 'Download')}{/if}
<Say {task} />

<style>
  input[type='search'] { flex: 1 1 12rem; width: auto; }
  select { width: auto; }
  .finds { max-height: 28rem; overflow-y: auto; margin: 0.5rem 0; }
  details { margin-top: 0.5rem; }
</style>
