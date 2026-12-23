<script lang="ts">
  import { get, post } from '../lib/api'
  import { bytes, item, when } from '../lib/format'
  import { route, settle } from '../lib/route.svelte'
  import { live, Task } from '../lib/task.svelte'
  import type { Tile } from '../lib/types'
  import Choices from '../parts/Choices.svelte'
  import Ghosts from '../parts/Ghosts.svelte'
  import Other from '../parts/Other.svelte'
  import Say from '../parts/Say.svelte'
  import Shows from '../parts/Shows.svelte'

  /** The series as they are, what each show has and lacks, or anything else. */
  const paths = { series: '/library', shows: '/collection', other: '/other' }
  const view = $derived(route.path === '/collection' ? 'shows' : route.path === '/other' ? 'other' : 'series')
  let folders = $state<Tile[]>()
  let todo = $state<number>()
  let series = $state<Tile[]>()
  let words = $state('')
  let kind = $state('all')
  let show = $state('all')
  let order = $state('title')
  let selecting = $state(false)
  let selected = $state<number[]>([])
  const task = new Task()
  const load = async () => {
    const all = await get<Tile[]>('/series')
    series = all.filter((one) => one.kind !== 'other')
    folders = all.filter((one) => one.kind === 'other')
  }
  live(load, 30)

  const tests: Record<string, (one: Tile) => boolean> = {
    all: () => true,
    following: (one) => one.following,
    running: (one) => one.status === 'RELEASING',
    missing: (one) => one.missing > 0,
    untidy: (one) => one.strays > 0,
    loose: (one) => !one.followed,
  }
  const orders: Record<string, (a: Tile, b: Tile) => number> = {
    title: (a, b) => a.title.localeCompare(b.title),
    next: (a, b) => (a.next?.[1] ?? Infinity) - (b.next?.[1] ?? Infinity) || a.title.localeCompare(b.title),
    missing: (a, b) => b.missing - a.missing || a.title.localeCompare(b.title),
    size: (a, b) => b.bytes - a.bytes,
  }
  const own = $derived((series ?? []).filter((one) => kind === 'all' || one.kind === kind))
  const shown = $derived(own.filter((one) => one.title.toLowerCase().includes(words.trim().toLowerCase()) && tests[show](one)).sort(orders[order]))
  const filters = $derived(
    (['all', 'following', 'loose', 'running', 'missing', 'untidy'] as const)
      .map((key) => [key, { all: 'All', following: 'Followed', loose: 'Not followed', running: 'Running', missing: 'With gaps', untidy: 'With leftovers' }[key], own.filter(tests[key]).length] as const)
      .filter(([key, , count]) => count || key === 'all' || key === show)
      .map(([key, name, count]): [string, string] => [key, `${name} ${count}`]),
  )
  const mixed = $derived(new Set((series ?? []).map((one) => one.kind)).size > 1)

  function stop() {
    selecting = false
    selected = []
  }
  const follow = () => task.run(async () => {
    const { followed, left } = await post<{ followed: number; left: string[] }>('/follow-all', { series: selected, gaps: false })
    await load()
    stop()
    return `${followed} series followed.${left.length ? ` No single group is known for ${left.join(', ')}; follow those from their page.` : ''}`
  })
  const pause = (enabled: boolean) => task.run(async () => {
    await post('/pause-all', { series: selected, enabled })
    await load()
    stop()
    return enabled ? 'Resumed.' : 'Paused.'
  })
</script>

<div class="row spread">
  <h1>Library</h1>
  {#if view === 'series'}<div class="row"><a href="/review">Follow your library</a><button onclick={() => (selecting ? stop() : (selecting = true))}>{selecting ? 'Done' : 'Select'}</button></div>{/if}
</div>
<div class="filters"><Choices label="View" bind:value={() => view, (next) => { stop(); settle(paths[next]) }} options={[['series', `Series${series ? ` ${series.length}` : ''}`], ['shows', `Seasons and gaps${todo ? ` ${todo}` : ''}`], ['other', `Other${folders?.length ? ` ${folders.length}` : ''}`]]} /></div>
{#if view === 'shows'}
  <Shows bind:todo />
{:else if view === 'other'}
  <Other {folders} />
{:else}
<div class="row filters">
  <input type="search" placeholder="Find a series" aria-label="Find a series" bind:value={words} />
  {#if mixed}<Choices label="Kind" bind:value={kind} options={[['all', 'Both'], ['anime', 'Anime'], ['manga', 'Manga']]} />{/if}
  <select aria-label="Order" bind:value={order}>
    <option value="title">By title</option>
    <option value="next">Next episode first</option>
    <option value="missing">Most gaps first</option>
    <option value="size">Largest first</option>
  </select>
</div>
<div class="filters"><Choices label="Show" bind:value={show} options={filters} /></div>
<Say {task} />

{#if series && !series.length}
  <p>No series yet. Choose your library folders under <a href="/settings">Settings</a>, or <a href="/discover">find a new series</a>.</p>
{:else if series && !shown.length}
  <p>No series matches.</p>
{:else if !series}
  <Ghosts count={18} />
{/if}
<ul class="tiles">
  {#each shown as one (one.id)}
    <li>
      {#snippet face()}
        <span class="cover">
          {#if one.cover}<img src="/api/series/{one.id}/cover" alt="" loading="lazy" />{:else}<span>{one.title.slice(0, 1)}</span>{/if}
        </span>
        <strong>{one.title}</strong>
      {/snippet}
      {#if selecting}
        <label class="tile"><input type="checkbox" value={one.id} bind:group={selected} aria-label={one.title} />{@render face()}</label>
      {:else}
        <a class="tile" href="/series/{one.id}">{@render face()}</a>
      {/if}
      <span class="small soft">{one.last === 'film' ? 'Film' : one.last ? `Up to ${item(one.last)}` : 'Empty'}, {bytes(one.bytes)}</span>
      {#if one.next}<span class="small soft">Episode {one.next[0]} {when(one.next[1])}</span>{/if}
      {#if one.standing}<span class={['active', 'waiting'].includes(one.standing) ? 'small good' : 'small soft'}>{{ waiting: 'Waiting for episode 1', active: one.group ?? 'Any group', done: 'Complete', paused: 'Paused' }[one.standing]}</span>{/if}
      {#if one.missing}<span class="small warn">{one.missing} missing</span>{/if}
      {#if one.strays}<span class="small warn">{one.strays} leftover {one.strays === 1 ? 'file' : 'files'}</span>{/if}
    </li>
  {/each}
</ul>
{#if selecting}
  <div class="bar card row">
    <span>{selected.length} selected</span>
    <button class="link" onclick={() => (selected = shown.map((one) => one.id))}>All shown</button>
    <button class="main" disabled={task.busy || !selected.length} onclick={follow}>{task.busy ? 'Working…' : 'Follow'}</button>
    <button disabled={task.busy || !selected.length} onclick={() => pause(false)}>Pause</button>
    <button disabled={task.busy || !selected.length} onclick={() => pause(true)}>Resume</button>
  </div>
{/if}
{/if}

<style>
  .filters { margin-bottom: 0.9rem; }
  .filters input { flex: 1 1 14rem; width: auto; }
  .filters select { width: auto; }
  label.tile { cursor: pointer; }
  label.tile input { position: absolute; top: 0.5rem; left: 0.5rem; width: 1.3rem; height: 1.3rem; accent-color: var(--accent); z-index: 1; }
  label.tile :global(span) { font-size: inherit; margin-bottom: 0; color: inherit; }
  label.tile .cover { margin-bottom: 0.4rem; font-size: 3rem; color: var(--soft); }
  .tiles + .bar { margin-top: 1rem; }
</style>
