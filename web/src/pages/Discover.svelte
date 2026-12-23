<script lang="ts">
  import { get, post } from '../lib/api'
  import { forget, recall } from '../lib/cache'
  import { formats, ranges, when } from '../lib/format'
  import { go, route, settle } from '../lib/route.svelte'
  import { Task } from '../lib/task.svelte'
  import type { Found, Kind, Latest, Meta, Root, Settings } from '../lib/types'
  import Calendar from '../parts/Calendar.svelte'
  import Choices from '../parts/Choices.svelte'
  import Chooser from '../parts/Chooser.svelte'
  import Ghosts from '../parts/Ghosts.svelte'
  import Poster from '../parts/Poster.svelte'
  import Say from '../parts/Say.svelte'
  import Shelf from '../parts/Shelf.svelte'

  let roots = $state<Root[]>()
  let settings = $state<Settings>()
  const loading = new Task()
  loading.run(async () => {
    const [all, own] = await Promise.all([get<Root[]>('/roots'), get<{ settings: Settings }>('/settings')])
    settings = own.settings
    roots = all
  })

  /** Everything chosen here is in the address, so that going back finds it again. */
  const asked = $derived(new URLSearchParams(route.search))
  const set = (changes: Record<string, string | null>) => {
    const next = new URLSearchParams(route.search)
    for (const [key, value] of Object.entries(changes)) value ? next.set(key, value) : next.delete(key)
    settle(`/discover${next.size ? `?${next}` : ''}`)
  }
  const kinds = $derived((['anime', 'manga'] as Kind[]).filter((one) => roots?.some((root) => root.kind === one)))
  const kind = $derived((asked.get('kind') as Kind) ?? (kinds.includes('anime') || !kinds.length ? 'anime' : 'manga'))
  const view = $derived(asked.get('view') ?? (settings && !settings.anilist ? 'latest' : 'browse'))
  const homes = $derived((roots ?? []).filter((root) => root.kind === kind))
  const sourced = $derived(!!settings?.sources.some((source) => source.kind === kind))
  const views = $derived([['browse', 'Browse'], ...(kind === 'anime' ? [['calendar', 'Calendar']] : []), ['saved', 'Saved'], ['latest', 'Just released']] as [string, string][])

  const filters = ['query', 'genre', 'year', 'season', 'format', 'status', 'score', 'sort']
  const filtered = $derived(filters.some((key) => asked.get(key)))
  const wish = $derived(new URLSearchParams(filters.flatMap((key) => (asked.get(key) ? [[key, asked.get(key)!]] : []))).toString())
  let hide = $state(false)
  let words = $state('')
  $effect(() => {
    words = asked.get('query') ?? ''
  })

  let shelves = $state<{ key: string; titles: Found[] }[]>()
  let results = $state<Found[]>()
  let latest = $state<Latest[]>()
  let saved = $state<(Found & { kind: Kind })[]>()
  let more = $state(false)
  let page = 1
  let error = $state('')
  let turn = 0
  /** Only the answer to the last question counts. */
  async function load(work: () => Promise<() => void>) {
    const own = ++turn
    error = ''
    try {
      const done = await work()
      if (own === turn) done()
    } catch (reason) {
      if (own === turn) error = reason instanceof Error ? reason.message : String(reason)
    }
  }
  $effect(() => {
    if (!settings) return
    const [of, which, list] = [kind, view, wish]
    if (which === 'latest') {
      latest = undefined
      if (sourced) void load(async () => { const found = await recall<Latest[]>(`/latest?kind=${of}`, 5); return () => (latest = found) })
    } else if (which === 'saved') {
      void load(async () => { const found = await get<(Found & { kind: Kind })[]>('/saved'); return () => (saved = found) })
    } else if (which === 'browse' && settings.anilist) {
      page = 1
      results = undefined
      if (list) void load(async () => { const found = await recall<{ titles: Found[]; more: boolean }>(`/explore/${of}/find?${list}`); return () => { results = [...found.titles]; more = found.more } })
      else {
        shelves = undefined
        void load(async () => { const found = await recall<{ key: string; titles: Found[] }[]>(`/explore/${of}`); return () => (shelves = [...found]) })
      }
    }
  })
  const further = new Task()
  const next = () => further.run(async () => {
    const list = wish
    const found = await recall<{ titles: Found[]; more: boolean }>(`/explore/${kind}/find?${list}&page=${page + 1}`)
    if (list !== wish) return
    page += 1
    more = found.more
    const known = new Set(results!.map((one) => one.meta.anilist_id))
    results = [...results!, ...found.titles.filter((one) => !known.has(one.meta.anilist_id))]
  })

  const seasons = ['WINTER', 'SPRING', 'SUMMER', 'FALL']
  const called: Record<string, string> = { WINTER: 'Winter', SPRING: 'Spring', SUMMER: 'Summer', FALL: 'Autumn' }
  const today = new Date()
  const quarter = (ahead: number) => {
    const count = today.getFullYear() * 4 + Math.floor(today.getMonth() / 3) + ahead
    return { season: seasons[count % 4], year: Math.floor(count / 4) }
  }
  const shelf = (key: string): { name: string; all?: string } => {
    const to = (rest: string) => `/discover?kind=${kind}&${rest}`
    if (key.startsWith('because ')) return { name: `Because you have ${key.slice(8)}` }
    const [now, then] = [quarter(0), quarter(1)]
    return {
      trending: { name: 'Talked about now', all: to('sort=TRENDING_DESC') },
      season: { name: `This season, ${called[now.season]} ${now.year}`, all: to(`season=${now.season}&year=${now.year}`) },
      next: { name: `Next season, ${called[then.season]} ${then.year}`, all: to(`season=${then.season}&year=${then.year}`) },
      running: { name: 'Coming out now', all: to('status=RELEASING') },
      best: { name: 'Best rated', all: to('sort=SCORE_DESC') },
    }[key] ?? { name: key }
  }
  const genres = ['Action', 'Adventure', 'Comedy', 'Drama', 'Ecchi', 'Fantasy', 'Horror', 'Mahou Shoujo', 'Mecha', 'Music', 'Mystery', 'Psychological', 'Romance', 'Sci-Fi', 'Slice of Life', 'Sports', 'Supernatural', 'Thriller']
  const years = Array.from({ length: today.getFullYear() + 2 - 1960 }, (_, at) => String(today.getFullYear() + 1 - at))
  const lists = $derived([
    ['genre', 'Any genre', genres.map((one) => [one, one])],
    ['year', 'Any year', years.map((one) => [one, one])],
    ...(kind === 'anime' ? [['season', 'Any season', seasons.map((one) => [one, called[one]])]] : []),
    ['format', 'Any format', (kind === 'anime' ? ['TV', 'MOVIE', 'ONA', 'OVA', 'SPECIAL', 'TV_SHORT'] : ['MANGA', 'ONE_SHOT']).map((one) => [one, formats[one]])],
    ['status', 'Any status', [['RELEASING', 'Coming out'], ['FINISHED', 'Finished'], ['NOT_YET_RELEASED', 'Not out yet'], ...(kind === 'manga' ? [['HIATUS', 'On hiatus']] : [])]],
    ['score', 'Any score', ['80', '75', '70', '60'].map((one) => [one, `${one}% and more`])],
    ['sort', 'Usual order', [['POPULARITY_DESC', 'Most popular'], ['SCORE_DESC', 'Best rated'], ['TRENDING_DESC', 'Talked about now'], ['START_DATE_DESC', 'Newest'], ['TITLE_ROMAJI', 'By title']]],
  ] as [string, string, [string, string][]][])

  /** A title without a page on AniList, straight to who releases it. */
  let chosen = $state<{ title: string; meta: Meta | null; names: string[] }>()
  const choose = (title: string, meta: Meta | null, names: string[]) => {
    chosen = { title, meta, names }
    scrollTo(0, 0)
  }
  const searching = new Task()
  const openLatest = (one: Latest) => searching.run(async () => {
    if (one.series) return go(`/series/${one.series}`)
    const found = settings?.anilist ? await get<Found[]>(`/titles?kind=${kind}&query=${encodeURIComponent(one.title)}`).catch(() => []) : []
    const fold = (text: string) => text.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '')
    const match = found.find((other) => other.meta.titles.some((title) => fold(title) === fold(one.title)))
    if (match) return go(`/title/${kind}/${match.meta.anilist_id}`)
    choose(one.title, null, [one.title])
  })
  const search = () => (settings?.anilist ? set({ view: null, query: words.trim() }) : choose(words.trim(), null, []))
  const waiting = (one: Found) => one.meta.status === 'NOT_YET_RELEASED'
</script>

{#snippet grid(list: Found[], put: (at: number, one: Found) => void)}
  <ul class="tiles">
    {#each list as one, at}{#if !hide || !one.series}<li><Poster bind:one={() => one, (now) => put(at, now)} {kind} /></li>{/if}{/each}
  </ul>
{/snippet}

<Say task={loading} />
{#if roots && !roots.length}
  <h1>Discover</h1>
  <p>Choose a library folder under <a href="/settings">Settings</a> first.</p>
{:else if chosen}
  <Chooser {...chosen} {kind} roots={homes} close={() => (chosen = undefined)} />
{:else if roots && settings}
  <div class="row spread">
    <h1>Discover</h1>
    {#if kinds.length > 1}<Choices label="Kind" bind:value={() => kind, (next) => settle(`/discover?kind=${next}${view === 'calendar' ? '' : `&view=${view}`}`)} options={[['anime', 'Anime'], ['manga', 'Manga']]} />{/if}
  </div>
  <form class="row" onsubmit={(event) => { event.preventDefault(); search() }}>
    <input type="search" bind:value={words} aria-label="Title" placeholder="Search a title" required oninput={() => { if (!words && asked.get('query')) set({ query: null }) }} />
    <button class="main">Search</button>
  </form>
  <div class="views"><Choices label="Show" bind:value={() => view, (next) => settle(`/discover?kind=${kind}&view=${next}`)} options={views} /></div>
  {#if !sourced}
    <p class="card warn">No source for {kind} yet, so no release can be found. Paste a site’s address under <a href="/settings">Settings</a>.</p>
  {/if}
  <Say task={searching} />
  {#if error}<p class="bad">{error}</p>{/if}

  {#if view !== 'latest' && view !== 'saved' && !settings.anilist}
    <p>Turn on AniList to browse with pictures.</p>
    <button class="main" onclick={() => loading.run(async () => { await post('/anilist'); settings!.anilist = true })}>Turn it on</button>
    <p class="soft small">This sends the titles in your library to AniList.</p>
  {:else if view === 'browse'}
    <div class="filters">
      {#each lists as [key, any, options] (key)}
        <select aria-label={any.replace('Any ', '')} class={{ on: asked.get(key) }} value={asked.get(key) ?? ''} onchange={(event) => set({ [key]: event.currentTarget.value })}>
          <option value="">{any}</option>
          {#each options as [value, name] (value)}<option {value}>{name}</option>{/each}
        </select>
      {/each}
      {#if filtered}<button class="link small" onclick={() => settle(`/discover?kind=${kind}`)}>Clear</button>{/if}
    </div>
    {#if filtered}
      <label class="tick small hide"><input type="checkbox" bind:checked={hide} /><span>Hide what I have</span></label>
      {#if results}
        {@render grid(results, (at, one) => (results![at] = one))}
        {#if !results.length}<p>AniList has nothing like this.</p>{/if}
        <Say task={further} />
        {#if more}<p class="center"><button disabled={further.busy} onclick={next}>{further.busy ? 'Loading…' : 'Show more'}</button></p>{/if}
        {#if asked.get('query')}<p><button onclick={() => choose(asked.get('query')!, null, [])}>Search your sources for “{asked.get('query')}”</button></p>{/if}
      {:else if !error}<Ghosts count={18} />{/if}
    {:else if shelves}
      {#each shelves as { key }, at (key)}
        {const about = $derived(shelf(key))}
        {#if shelves[at].titles.length}<Shelf name={about.name} all={about.all} bind:titles={shelves[at].titles} {kind} />{/if}
      {/each}
    {:else if !error}
      {#each { length: 3 } as _, at (at)}<div class="ghost"><Ghosts shape="shelf" /></div>{/each}
    {/if}
  {:else if view === 'calendar'}
    <Calendar />
  {:else if view === 'saved'}
    {const own = $derived((saved ?? []).map((one, at) => ({ one, at })).filter(({ one }) => one.kind === kind))}
    {#if !saved}{#if !error}<Ghosts count={6} />{/if}
    {:else if !own.length}<p>Nothing saved. The mark on a picture keeps a title here until you want it.</p>
    {:else}
      {#each [['Out now', false], ['Not out yet', true]] as const as [name, later] (name)}
        {const list = $derived(own.filter(({ one }) => waiting(one) === later))}
        {#if list.length}
          <h2>{name}</h2>
          <ul class="tiles">{#each list as { at } (at)}<li><Poster bind:one={saved[at]} {kind} /></li>{/each}</ul>
        {/if}
      {/each}
    {/if}
  {:else if !sourced}
    <p class="soft">Nothing to show without a source.</p>
  {:else if latest}
    <ul class="list">
      {#each latest as one (one.title)}
        <li class="row spread">
          <span class="grow"><strong class="name">{one.title}</strong> <span class="soft small">{ranges(one.items)}</span><br /><span class="soft small name">{[one.groups.slice(0, 5).join(', '), one.published && when(one.published)].filter(Boolean).join(', ')}</span></span>
          <button disabled={searching.busy} onclick={() => { forget(); openLatest(one) }}>{one.series ? 'Open' : 'Look'}</button>
        </li>
      {:else}<li class="soft">Your sources show nothing new.</li>{/each}
    </ul>
  {:else if !error}<Ghosts shape="rows" count={8} />{/if}
{/if}

<style>
  form input { flex: 1 1 14rem; width: auto; }
  .views { margin: 1rem 0; }
  .filters { display: flex; gap: 0.5rem; align-items: center; margin: 0 -1.2rem 0.6rem; padding: 0.15rem 1.2rem; overflow-x: auto; scrollbar-width: none; }
  .filters select { width: auto; flex: none; font-size: 0.9rem; padding: 0.3rem 0.5rem; }
  .filters select.on { border-color: var(--accent); }
  .hide { margin: 0 0 1rem; }
  .hide > span { font-size: inherit; }
  .center { text-align: center; margin: 1.4rem 0; }
  .ghost { margin-top: 2.4rem; }
</style>
