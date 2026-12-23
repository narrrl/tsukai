<script lang="ts">
  import { get, post } from '../lib/api'
  import { bytes } from '../lib/format'
  import { go } from '../lib/route.svelte'
  import { live } from '../lib/task.svelte'
  import type { Errand, NewSeries, Root, Tile, Watch } from '../lib/types'
  import AddForm from './AddForm.svelte'
  import Ghosts from './Ghosts.svelte'
  import Into from './Into.svelte'
  import WatchForm from './WatchForm.svelte'

  /** Folders of anything else, and ways to fill them. */
  let { folders }: { folders?: Tile[] } = $props()

  let roots = $state<Root[]>()
  let watches = $state<Watch[]>([])
  live(async () => {
    ;[roots, watches] = await Promise.all([get<Root[]>('/roots'), get<Watch[]>('/errands')])
  }, 20)
  let doing = $state<'add' | 'watch'>()
  let into = $state<NewSeries>({ root_id: 0, title: '', meta: null })
  const opened = async (series: number) => go(`/series/${series}`)
  async function watch(rule: Errand) {
    if (!into.title.trim()) throw new Error('Give its folder a name.')
    await opened(await post<number>('/errands', { new: $state.snapshot(into), rule }))
  }
  const about = (one: Tile) => {
    const own = watches.filter((watch) => watch.series_id === one.id)
    const found = own.reduce((sum, watch) => sum + (watch.looking_back ? 0 : watch.found[0]), 0)
    return {
      found,
      text: [`${one.count} ${one.count === 1 ? 'file' : 'files'}`, bytes(one.bytes), own.length && (own.every((watch) => !watch.enabled) ? 'paused' : own.some((watch) => watch.looking_back) ? 'looking back' : 'watched')].filter(Boolean).join(', '),
    }
  }
</script>

{#if roots && !roots.some((root) => root.kind === 'other')}
  <p>Here is room for anything that is neither anime nor manga. Choose a folder of your Drive for it under <a href="/settings">Settings</a>.</p>
{:else if !folders || !roots}
  <Ghosts shape="rows" count={5} />
{:else}
  <div class="row">
    <button class={{ main: !doing }} aria-expanded={doing === 'add'} onclick={() => (doing = doing === 'add' ? undefined : 'add')}>Add torrents</button>
    <button class={{ main: !doing }} aria-expanded={doing === 'watch'} onclick={() => (doing = doing === 'watch' ? undefined : 'watch')}>Watch a site</button>
  </div>
  {#if doing === 'add'}<section class="card"><AddForm {folders} added={opened} /></section>{/if}
  {#if doing === 'watch'}
    <section class="card">
      <div class="fields"><Into bind:value={into} {folders} /></div>
      <WatchForm action="Watch" save={watch} />
    </section>
  {/if}
  <ul class="list folders">
    {#each [...folders].sort((a, b) => a.title.localeCompare(b.title)) as one (one.id)}
      {const own = $derived(about(one))}
      <li class="row spread"><a href="/series/{one.id}"><strong class="name">{one.title}</strong></a><span class="small soft">{own.text}{#if own.found}, <span class="warn">{own.found} to choose from</span>{/if}</span></li>
    {:else}<li class="soft">No folder yet. It is made by the first thing you add or watch.</li>{/each}
  </ul>
{/if}

<style>
  .folders { margin-top: 1rem; }
  .fields { margin-bottom: 0.8rem; }
</style>
