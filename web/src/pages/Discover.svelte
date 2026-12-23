<script lang="ts">
  import { get, post } from '../lib/api'
  import { ranges, when } from '../lib/format'
  import { go } from '../lib/route.svelte'
  import { Task } from '../lib/task.svelte'
  import type { Found, Kind, Latest, Meta, Place, Root, Settings } from '../lib/types'
  import Choices from '../parts/Choices.svelte'
  import Chooser from '../parts/Chooser.svelte'
  import Say from '../parts/Say.svelte'

  /** An entry to start with, as the collection links to. */
  let { entry }: { entry?: number } = $props()

  let roots = $state<Root[]>()
  let settings = $state<Settings>()
  let kind = $state<Kind>('anime')
  let view = $state<'current' | 'latest'>('current')
  let ahead = $state(0)
  let words = $state('')
  let searched = $state<Found[]>()
  let current = $state<Found[]>()
  let latest = $state<Latest[]>()
  let chosen = $state<{ title: string; meta: Meta | null; names: string[]; place?: Place }>()

  const loading = new Task()
  const listing = new Task()
  const searching = new Task()
  loading.run(async () => {
    roots = await get<Root[]>('/roots')
    settings = (await get<{ settings: Settings }>('/settings')).settings
    if (roots.length && !roots.some((root) => root.kind === 'anime')) kind = 'manga'
    if (!settings.anilist) view = 'latest'
    if (entry) {
      const found = await get<Found & Place>(`/titles/${entry}`)
      kind = 'anime'
      choose(found.title, found.meta, found.meta.titles, found)
    }
  })
  const homes = $derived((roots ?? []).filter((root) => root.kind === kind))
  const kinds = $derived((['anime', 'manga'] as Kind[]).filter((one) => roots?.some((root) => root.kind === one)))
  const sourced = $derived(!!settings?.sources.some((source) => source.kind === kind))

  let asked = 0
  $effect(() => {
    if (!settings || !homes.length) return
    const [which, of, season] = [view, kind, ahead]
    const turn = ++asked
    if (which === 'latest' ? !sourced : !settings.anilist) return
    current = latest = undefined
    void (async () => {
      listing.error = ''
      try {
        const answer = await get<unknown>(which === 'latest' ? `/latest?kind=${of}` : `/current?kind=${of}&ahead=${of === 'anime' ? season : 0}`)
        if (turn !== asked) return
        if (which === 'latest') latest = answer as Latest[]
        else current = answer as Found[]
      } catch (error) {
        if (turn === asked) listing.error = error instanceof Error ? error.message : String(error)
      }
    })()
  })

  const search = () => searching.run(async () => {
    const title = words.trim()
    if (!settings?.anilist) return choose(title, null, [])
    searched = await get<Found[]>(`/titles?kind=${kind}&query=${encodeURIComponent(title)}`)
  })
  function choose(title: string, meta: Meta | null, names: string[], place?: Place) {
    chosen = { title, meta, names, place }
    scrollTo(0, 0)
  }
  const open = (one: Found) => (one.series ? go(`/series/${one.series}`) : choose(one.title, one.meta, one.meta.titles))
  /** A title from a release, with its picture and text when AniList knows it. */
  const openLatest = (one: Latest) => searching.run(async () => {
    if (one.series) return go(`/series/${one.series}`)
    const found = settings?.anilist ? await get<Found[]>(`/titles?kind=${kind}&query=${encodeURIComponent(one.title)}`).catch(() => []) : []
    const fold = (text: string) => text.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '')
    const match = found.find((other) => other.meta.titles.some((title) => fold(title) === fold(one.title)))
    choose(one.title, match?.meta ?? null, [one.title])
  })
  const about = (one: Found) =>
    [one.meta.year, one.meta.count && `${one.meta.count} ${kind === 'anime' ? 'episode' : 'chapter'}${one.meta.count === 1 ? '' : 's'}`].filter(Boolean).join(', ')
</script>

{#snippet posters(list: Found[])}
  <ul class="tiles">
    {#each list as one (one.meta.anilist_id)}
      <li>
        <button class="tile" onclick={() => open(one)}>
          <span class="cover">{#if one.meta.cover}<img src={one.meta.cover} alt="" loading="lazy" />{:else}<span>{one.title.slice(0, 1)}</span>{/if}</span>
          <strong>{one.title}</strong>
        </button>
        <span class="small soft">{one.meta.next ? `Episode ${one.meta.next[0]} ${when(one.meta.next[1])}` : about(one)}</span>
        {#if one.series}<span class="small good">In your library</span>{/if}
      </li>
    {/each}
  </ul>
{/snippet}

<Say task={loading} />
{#if roots && !roots.length}
  <h1>Discover</h1>
  <p>Choose a library folder under <a href="/settings">Settings</a> first.</p>
{:else if chosen}
  {#key chosen}<Chooser {...chosen} {kind} roots={homes} close={() => (entry ? go('/collection') : (chosen = undefined))} />{/key}
{:else if roots && settings}
  <div class="row spread">
    <h1>Discover</h1>
    {#if kinds.length > 1}<Choices label="Kind" bind:value={() => kind, (next) => { kind = next; searched = undefined }} options={[['anime', 'Anime'], ['manga', 'Manga']]} />{/if}
  </div>
  {#if !sourced}
    <p class="card warn">No source for {kind} yet, so no release can be found. Paste a site’s address under <a href="/settings">Settings</a>.</p>
  {/if}
  <form class="row" onsubmit={(event) => { event.preventDefault(); search() }}>
    <input type="search" bind:value={words} aria-label="Title" placeholder="Search a title" required oninput={() => { if (!words) searched = undefined }} />
    <button class="main" disabled={searching.busy}>{searching.busy ? 'Searching…' : 'Search'}</button>
  </form>
  <Say task={searching} />

  {#if searched}
    <div class="row spread"><h2>Results</h2><button class="link" onclick={() => (searched = undefined)}>Clear</button></div>
    {#if searched.length}{@render posters(searched)}{:else}<p>AniList does not know this title.</p>{/if}
    <p><button onclick={() => choose(words.trim(), null, [])}>Search your sources for “{words}”</button></p>
  {:else}
    <div class="row spread views">
      <Choices label="Show" bind:value={view} options={[['current', kind === 'anime' ? 'By season' : 'Popular now'], ['latest', 'Just released']]} />
      {#if view === 'current' && kind === 'anime' && settings.anilist}
        <Choices label="Season" bind:value={ahead} options={[[-1, 'Last season'], [0, 'This season'], [1, 'Next season']]} />
      {/if}
    </div>
    {#if view === 'current' && !settings.anilist}
      <p>Turn on AniList under <a href="/settings">Settings</a> to browse with pictures.</p>
      <button onclick={() => loading.run(async () => { settings!.anilist = true; await post('/anilist') })}>Turn it on</button>
      <p class="soft small">This sends the titles in your library to AniList.</p>
    {:else if view === 'latest' && !sourced}
      <p class="soft">Nothing to show without a source.</p>
    {:else}
      <Say task={listing} />
      {#if !current && !latest && !listing.error}<p class="soft">Loading…</p>{/if}
      {#if current}{@render posters(current)}{/if}
      {#if latest}
        <ul class="list">
          {#each latest as one (one.title)}
            <li class="row spread">
              <span class="grow"><strong class="name">{one.title}</strong> <span class="soft small">{ranges(one.items)}</span><br /><span class="soft small name">{[one.groups.slice(0, 5).join(', '), one.published && when(one.published)].filter(Boolean).join(', ')}</span></span>
              <button disabled={searching.busy} onclick={() => openLatest(one)}>{one.series ? 'Open' : 'Add'}</button>
            </li>
          {:else}<li class="soft">Your sources show nothing new.</li>{/each}
        </ul>
      {/if}
    {/if}
  {/if}
{/if}

<style>
  form input { flex: 1 1 14rem; width: auto; }
  .views { margin: 1.4rem 0 1rem; }
</style>
