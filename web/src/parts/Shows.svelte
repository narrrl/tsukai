<script lang="ts">
  import { get, picture, post, put } from '../lib/api'
  import { called } from '../lib/names'
  import { live, Task } from '../lib/task.svelte'
  import type { Collection, Layout, Settings, Story as Told, Tile } from '../lib/types'
  import Choices from './Choices.svelte'
  import Films from './Films.svelte'
  import Ghosts from './Ghosts.svelte'
  import Say from './Say.svelte'
  import Story from './Story.svelte'

  let page = $state<Collection>()
  let tiles = $state<Tile[]>([])
  let show = $state('todo')
  let words = $state('')
  let choosing = $state(false)
  /** How many shows need something, for the page around it. */
  let { todo = $bindable() }: { todo?: number } = $props()
  const task = new Task()
  const load = async () => {
    ;[page, tiles] = await Promise.all([get<Collection>('/collection'), get<Tile[]>('/series')])
  }
  live(load, 15)

  const missing = (one: Told) => !one.unclear && one.parts.some((part) => part.role === 'season' && part.missing.length > 0 && !page!.choices.enough.includes(part.id))
  const tests: Record<string, (one: Told) => boolean> = {
    todo: (one) => missing(one) || tests.double(one) || tests.folders(one) || one.lost.length > 0,
    missing,
    double: (one) => one.twice.length > 0 || one.leftovers.length > 0,
    folders: (one) => one.moves > 0,
    all: () => true,
  }
  const stories = $derived([...(page?.stories ?? [])].sort((a, b) => a.title.localeCompare(b.title)))
  const count = (key: string) => stories.filter(tests[key]).length
  $effect(() => {
    if (page?.anilist) todo = count('todo')
  })
  const names = (one: Told) => [...one.parts.map((part) => part.title), ...tiles.filter((tile) => one.series.includes(tile.id)).flatMap((tile) => [tile.title, ...tile.names])]
  const shown = $derived(stories.filter(tests[show]).filter((one) => called({ title: one.title, names: names(one) }, words)))
  const filters = $derived(
    ([['todo', 'To do'], ['missing', 'Episodes missing'], ['double', 'Double files'], ['folders', 'Folders'], ['all', 'All']] as [string, string][])
      .map(([key, name]): [string, string] => [key, `${name} ${count(key)}`]),
  )
  const cover = (one: Told) => one.series.find((id) => tiles.some((tile) => tile.id === id && tile.cover))
  const group = (one: Told) => tiles.find((tile) => one.series.includes(tile.id) && tile.group)?.group ?? one.group

  const layouts: [Layout, string, string][] = [
    ['entries', 'A folder for each season, as AniList lists them', 'Harbor, Harbor Season 2'],
    ['seasons', 'One folder for each show', 'Harbor / Season 01, Season 02'],
    ['as_is', 'Leave my folders as they are', ''],
  ]
  const moved = (layout: Layout) => {
    if (layout === 'as_is') return 'Nothing moves.'
    const key = layout === 'seasons' ? 'by_seasons' : 'by_entries'
    const own = stories.filter((one) => one[key])
    if (!own.length) return 'Your library is laid out like this already.'
    return `${own.reduce((sum, one) => sum + one[key], 0)} files of ${own.length} ${own.length === 1 ? 'show' : 'shows'} would move, each after you have looked at it.`
  }
  const choose = (to: Layout) => task.run(async () => {
    await post('/collection/choice', { set: 'layout', to })
    choosing = false
    await load()
  })
  const refresh = async () => {
    await post('/collection/refresh')
    await load()
  }
  const allow = (what: 'anilist' | 'numbering') => task.run(async () => {
    const { settings } = await get<{ settings: Settings }>('/settings')
    await put('/settings', { ...settings, [what]: true })
    await refresh()
  })
  const lost = $derived(stories.filter((one) => one.unclear))
</script>

<div class="row spread">
  <p class="soft">Seasons, gaps and folders, as AniList knows them.</p>
  {#if page?.anilist}<button class="link" disabled={task.busy || page.progress.running} onclick={() => task.run(refresh)}>{page.progress.running ? 'Looking everything up…' : 'Look everything up again'}</button>{/if}
</div>
<Say {task} />

{#if page && !page.anilist}
  <p>With AniList, Tsukai can tell which seasons, films and episodes are missing, and which files are double or in an odd place.</p>
  <button class="main" disabled={task.busy} onclick={() => allow('anilist')}>Turn on AniList</button>
  <p class="soft small">This sends the titles in your library to AniList.</p>
{:else if page}
  {#if page.progress.error}<p class="bad">{page.progress.error}</p>{/if}
  {#if page.choices.layout === null || choosing}
    <section class="card">
      <h2>How do you want your folders?</h2>
      <ul class="list">
        {#each layouts as [key, name, example] (key)}
          <li class="row spread">
            <span class="grow"><strong>{name}</strong>{#if example}<br /><span class="small">{example}</span>{/if}<br /><span class="soft small">{moved(key)}</span></span>
            <button disabled={task.busy} aria-pressed={page.choices.layout === key} onclick={() => choose(key)}>{page.choices.layout === key ? 'Chosen' : 'Choose'}</button>
          </li>
        {/each}
      </ul>
      <p class="soft small">Any show can be an exception. Proton Stream reads both. Until you choose, new downloads get a folder for each season, and nothing you have is moved.</p>
    </section>
  {:else}
    <p class="small">{layouts.find(([key]) => key === page!.choices.layout)?.[1]}. <button class="link" onclick={() => (choosing = true)}>Change</button></p>
  {/if}
  {#if !page.numbering && lost.length}
    <section class="card">
      <p>{lost.map((one) => one.title).join(', ')}: files are numbered as on television, which AniList does not know. ani.zip does.</p>
      <button disabled={task.busy} onclick={() => allow('numbering')}>Look the numbers up at ani.zip</button>
      <p class="soft small">This sends the AniList numbers of your shows to ani.zip.</p>
    </section>
  {/if}

  <div class="filters">
    <Choices label="Show" bind:value={show} options={filters} />
    {#if stories.length > 12}<input type="search" placeholder="Find a show" aria-label="Find a show" bind:value={words} />{/if}
  </div>
  {#if ['todo', 'folders', 'all'].includes(show) && !words}
    {#each page.boxes.filter((films) => !films.listed) as films (films.series)}
      <section class="card"><Films {films} changed={load} /></section>
    {/each}
  {/if}
  {#each shown as story (story.key)}
    <section class="card one">
      {#if cover(story)}<img class="thumb" src={picture(cover(story)!)} alt="" loading="lazy" />{:else}<span class="thumb"></span>{/if}
      <div class="grow"><Story {story} choices={page.choices} group={group(story)} changed={load} /></div>
    </section>
  {:else}
    <p>{!stories.length ? (page.progress.running ? 'Looking your shows up. This takes a minute the first time.' : 'No show is matched with AniList yet.') : show === 'todo' && !words ? 'No show needs anything. Every season you have is whole and in its place.' : 'No show matches.'}</p>
  {/each}
  {#if page.pending.length && show !== 'folders'}
    <p class="small soft">Not looked up yet: {page.pending.map(([, title]) => title).join(', ')}.</p>
  {/if}
  {#if page.unmatched.length && show !== 'folders'}
    <section class="card">
      <h2>Not matched with AniList</h2>
      <p class="small soft">Nothing can be said about these. Open one to match it by hand.</p>
      <p>{#each page.unmatched as [id, title], at (id)}{at ? ', ' : ''}<a href="/series/{id}">{title}</a>{/each}</p>
    </section>
  {/if}
  {#if page.shared.length && show !== 'folders'}
    <section class="card">
      <h2>Matched with the same title</h2>
      <p class="small soft">AniList has one entry for these, so at most one of each line is right, unless a show lies in two folders. Open the wrong one to match it by hand.</p>
      {#each page.shared as own (own[0][0])}<p>{#each own as [id, title], at (id)}{at ? ', ' : ''}<a href="/series/{id}">{title}</a>{/each}</p>{/each}
    </section>
  {/if}
{:else}
  <Ghosts shape="rows" count={6} />
{/if}

<style>
  .card h2 { margin-top: 0; }
  .filters { display: flex; flex-wrap: wrap; gap: 0.6rem; margin: 1rem 0 0.8rem; }
  .filters input { flex: 1 1 10rem; width: auto; }
  .one { display: flex; gap: 1rem; align-items: flex-start; }
  .one .thumb { width: 4rem; }
  .one .grow { flex-basis: 0; }
  @media (max-width: 34rem) { .one .thumb { display: none; } }
</style>
