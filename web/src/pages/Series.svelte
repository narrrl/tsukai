<script lang="ts">
  import { get, picture, post, put, remove } from '../lib/api'
  import { bytes, edition, formats, item, onDay, plural, ranges, wanted, when } from '../lib/format'
  import { go } from '../lib/route.svelte'
  import { live, Task } from '../lib/task.svelte'
  import type { Change, Collection, Follow, Found, Gap, Job, LibraryFile, Preset, Rule, Series, Tile, Waiting } from '../lib/types'
  import Episodes from '../parts/Episodes.svelte'
  import Folder from './Folder.svelte'
  import Ghosts from '../parts/Ghosts.svelte'
  import Icon from '../parts/Icon.svelte'
  import PresetForm from '../parts/PresetForm.svelte'
  import RuleForm from '../parts/RuleForm.svelte'
  import Say from '../parts/Say.svelte'
  import Sheet from '../parts/Sheet.svelte'
  import Films from '../parts/Films.svelte'
  import Offers from '../parts/Offers.svelte'
  import Openings from '../parts/Openings.svelte'
  import Story from '../parts/Story.svelte'

  let { id }: { id: number } = $props()

  interface Page { series: Series; files: LibraryFile[]; follows: Follow[]; jobs: Job[]; missing: string[]; openings: Gap[]; cover: boolean }
  let page = $state<Page>()
  /** Why there is nothing to show. */
  let gone = $state('')
  const load = async () => {
    try {
      page = await get<Page>(`/series/${id}`)
      gone = ''
    } catch (error) {
      if (!page) gone = error instanceof Error ? error.message : String(error)
      throw error
    }
  }
  live(load, 20)
  let all = $state<Collection>()
  const tell = async () => {
    all = await get<Collection>('/collection')
  }
  live(tell, 60)
  const story = $derived(all?.anilist ? all.stories.find((one) => one.series.includes(id)) : undefined)
  const films = $derived(all?.boxes.find((one) => one.series === id))
  const changed = async () => {
    await Promise.all([load(), tell()])
  }

  const task = new Task()
  let editing = $state<{ follow?: Follow; rule: Rule }>()
  let changes = $state<Change[]>()
  let renaming = $state<string>()
  let found = $state<Found[]>()
  let others = $state<Tile[]>()
  let into = $state<number>()
  let selected = $state<string[]>([])

  const folders = $derived.by(() => {
    const groups = new Map<string, LibraryFile[]>()
    for (const file of page?.files ?? []) groups.set(file.folder, [...(groups.get(file.folder) ?? []), file])
    return [...groups]
  })

  /** The group most of its files are from. */
  const usual = $derived.by(() => {
    const counts = new Map<string, number>()
    for (const file of page?.files ?? []) if (file.group) counts.set(file.group, (counts.get(file.group) ?? 0) + 1)
    return [...counts].sort((a, b) => b[1] - a[1])[0]?.[0] ?? null
  })

  /** Whether it has volumes and no chapter beside them. */
  const bound = $derived(!!page?.files.some((file) => file.item?.startsWith('v')) && !page.files.some((file) => file.item?.startsWith('c')))
  const propose = () => task.run(async () => {
    editing = { rule: await get<Rule>(`/series/${id}/proposal`) }
  })
  async function save(rule: Rule) {
    if (editing?.follow) await put(`/follows/${editing.follow.id}`, { rule, enabled: editing.follow.enabled })
    else await post('/follows', { series_id: id, rule })
    editing = undefined
    await load()
  }
  /** A follow nobody has released anything for yet, and who may. */
  let asking = $state<{ follow: Follow; preset: Preset }>()
  const ask = () => task.run(async () => {
    const { follow, preset } = asking!
    await put(`/follows/${follow.id}`, { rule: { ...follow.rule, waits: { ...follow.rule.waits, preset, told: false } }, enabled: follow.enabled })
    asking = undefined
    await load()
    return 'Saved.'
  })
  /** Name a group by hand instead of waiting for the first. */
  const decide = (follow: Follow) => task.run(async () => {
    const rule = await get<Rule>(`/series/${id}/proposal`)
    asking = undefined
    editing = { follow, rule: { ...rule, season: follow.rule.waits!.season !== 1 ? follow.rule.waits!.season : null, flat: follow.rule.flat, from: null } }
  })
  const due = (one: Waiting) => (one.airs && one.airs * 1000 > Date.now() ? `episode 1 airs ${onDay(one.airs).replace(/^To/, 'to')}` : one.airs || one.out ? 'looking for episode 1' : 'no day is known yet')
  const doing = (one: Follow) => ({
    waiting: '', paused: 'paused', done: 'complete, so its feeds are not read any more',
    active: one.found_at ? `last found something ${when(one.found_at)}` : 'nothing found yet',
  })[one.standing]
  const pause = (follow: Follow) => task.run(async () => {
    await put(`/follows/${follow.id}`, { enabled: !follow.enabled })
    await load()
  })
  const stop = (follow: Follow) => task.run(async () => {
    await remove(`/follows/${follow.id}`)
    await load()
  })
  const tidy = () => task.run(async () => {
    const found = await get<Change[]>(`/series/${id}/tidy`)
    if (!found.length) return 'Nothing to tidy.'
    changes = found
  })
  const trashSelected = () => {
    changes = (page?.files ?? []).filter((file) => selected.includes(file.uid)).map((file) => ({ do: 'trash', uid: file.uid, name: file.name }))
  }
  const apply = () => task.run(async () => {
    await post(`/series/${id}/changes`, changes)
    changes = undefined
    selected = []
    await changed()
    return 'Done.'
  })
  let leaving = $state(false)
  const giveUp = () => task.run(async () => {
    await post(`/series/${id}/give-up`, { files: page!.files.length })
    go('/library')
    return 'Given up. Its folder is in Drive’s trash.'
  })
  const rename = () => task.run(async () => {
    await post(`/series/${id}/rename`, { title: renaming })
    renaming = undefined
    await load()
  })
  const search = () => task.run(async () => {
    const all = await get<Found[]>(`/titles?kind=${page!.series.kind}&query=${encodeURIComponent(page!.series.title)}`)
    // AniList goes by the name alone, and shorts are often called like a film.
    const files = new Set(page!.files.map((file) => file.item).filter((one) => one && !one.startsWith('x')))
    const fits = (one: Found) => {
      if (page!.series.kind !== 'anime' || !files.size) return true
      if (files.has('film')) return one.format === 'MOVIE'
      return one.format !== 'MOVIE' && one.format !== 'MUSIC' && (files.size < 2 || (one.meta.count ?? 2) > 1)
    }
    found = [...all.filter(fits), ...all.filter((one) => !fits(one))]
  })
  const choose = (anilist_id: number | null) => task.run(async () => {
    await post(`/series/${id}/match`, { anilist_id })
    found = undefined
    await load()
  })
  const mergeList = () => task.run(async () => {
    others = (await get<Tile[]>('/series')).filter((one) => one.id !== id && one.root_id === page!.series.root_id)
  })
  const merge = () => task.run(async () => {
    await post(`/series/${id}/merge`, { into })
    go(`/series/${into}`)
  })
  /** The releases are asked for when somebody wants them. */
  let finding = $state(false)
  /** What there is of a manga, which has no row of episodes to look at. */
  const stock = $derived.by(() => {
    if (page?.series.kind !== 'manga') return ''
    const all = [...new Set(page.files.map((file) => file.item).filter((one) => one !== null))].sort((a, b) => b.charCodeAt(0) - a.charCodeAt(0) || a.localeCompare(b, 'en', { numeric: true }))
    return ranges(all.filter((one) => /^[vc]\d/.test(one)))
  })
  let menu = $state<HTMLDetailsElement>()
  const pick = (work: () => void) => () => {
    if (menu) {
      menu.open = false
      // Where the focus is to be once a question is answered.
      menu.querySelector('summary')?.focus()
    }
    work()
  }
  const show = (id: string) => setTimeout(() => document.getElementById(id)?.scrollIntoView({ behavior: 'smooth', block: 'start' }), 50)
  const states: Record<string, string> = { FINISHED: 'Finished', RELEASING: 'Coming out now', NOT_YET_RELEASED: 'Not out yet', HIATUS: 'On hiatus' }
  const describe = (change: Change) =>
    change.do === 'trash' ? 'To Drive’s trash' : change.do === 'move' ? `To season ${change.season}` : `Rename to ${change.to}`
</script>

{#if page?.series.kind === 'other'}
  <Folder series={page.series} files={page.files} jobs={page.jobs} {load} />
{:else if page}
  {const { series, follows, jobs, missing } = $derived(page)}
  <div class="head">
    {#if page.cover}<img src={picture(id, page.series.meta?.anilist_id)} alt="" />{/if}
    <div>
      {#if renaming === undefined}
        <h1>{series.title}</h1>
      {:else}
        <form class="row" onsubmit={(event) => { event.preventDefault(); rename() }}>
          <input bind:value={renaming} aria-label="Series name" required /><button class="main">Rename</button>
          <button type="button" onclick={() => (renaming = undefined)}>Keep</button>
        </form>
      {/if}
      <p class="soft">
        {[states[series.meta?.status ?? ''], series.meta?.year, series.meta?.count && `${series.meta.count} ${series.kind === 'anime' ? 'episode' : 'chapter'}${series.meta.count === 1 ? '' : 's'}`, bytes(page.files.reduce((sum, file) => sum + file.size, 0))].filter(Boolean).join(', ')}
      </p>
      {#if series.meta?.description}<p class="about">{series.meta.description}</p>{/if}
      {#if series.meta?.next}<p>Episode {series.meta.next[0]}: {onDay(series.meta.next[1])}</p>{/if}
      {#if stock}<p>You have {stock}</p>{/if}
      {#if missing.length && !story}<p class="warn">Missing: {ranges(missing)}</p>{/if}
      <div class="row actions">
        {#if !follows.length}<button class="main" disabled={task.busy} onclick={async () => { await propose(); show('following') }}>{task.busy ? 'Working…' : 'Follow'}</button>
        {:else}<a class="button" href="#following" onclick={(event) => { event.preventDefault(); event.stopPropagation(); show('following') }}>{follows.every((one) => !one.enabled) ? 'Paused' : follows.some((one) => one.standing === 'waiting') ? 'Waiting for episode 1' : `Following ${follows.find((one) => one.enabled)!.rule.group ?? 'any group'}`}</a>{/if}
        <button class={{ main: follows.length > 0 && missing.length > 0 }} onclick={() => { finding = true; show('releases') }}>Find releases</button>
        <details class="menu" bind:this={menu}>
          <summary aria-label="More"><Icon name="more" /></summary>
          <div>
            <button onclick={pick(() => (renaming = series.title))}>Rename</button>
            <button onclick={pick(search)}>Match on AniList</button>
            {#if series.meta?.anilist_id}<a href="/title/{series.kind}/{series.meta.anilist_id}">About this title</a>{/if}
            {#if series.folder_uid}
              <button onclick={pick(tidy)}>Tidy up</button>
              <button onclick={pick(mergeList)}>Merge into another</button>
              <button onclick={pick(() => (leaving = true))}>Give this {series.kind === 'anime' ? 'show' : 'series'} up…</button>
            {:else}
              <button onclick={pick(() => task.run(async () => { await remove(`/series/${id}`); go('/library') }))}>Remove</button>
            {/if}
          </div>
        </details>
      </div>
      <Say {task} />
    </div>
  </div>

  {#if found}
    <section class="card">
      <h2>Which one is it?</h2>
      <ul class="list">
        {#each found as one (one.meta.anilist_id)}
          <li class="row spread"><span>{one.title} <span class="soft small">{[one.format && (formats[one.format] ?? one.format), one.meta.year, (one.meta.count ?? 0) > 1 && plural(one.meta.count!, page.series.kind === 'manga' ? 'chapter' : 'episode')].filter(Boolean).join(', ')}</span></span><button onclick={() => choose(one.meta.anilist_id)}>This one</button></li>
        {/each}
      </ul>
      <div class="row"><button onclick={() => choose(null)}>None of these</button><button onclick={() => (found = undefined)}>Close</button></div>
    </section>
  {/if}
  {#if others}
    <section class="card">
      <p>Moves all files of {series.title} into another series. The empty folder goes to Drive’s trash.</p>
      <div class="row">
        <select bind:value={into} aria-label="Merge into">{#each others as one (one.id)}<option value={one.id}>{one.title}</option>{/each}</select>
        <button class="main" disabled={task.busy || !into} onclick={merge}>Merge</button><button onclick={() => (others = undefined)}>Keep separate</button>
      </div>
    </section>
  {/if}
  {#if changes}
    <Sheet name="{plural(changes.length, 'change')} in Drive" close={() => (changes = undefined)}>
      <ul class="list">{#each changes as change (change.uid)}<li><span class="name">{change.name}</span> <span class="soft">{describe(change)}</span></li>{/each}</ul>
      <div class="row"><button class="main" disabled={task.busy} onclick={apply}>{task.busy ? 'Working…' : 'Apply'}</button><button onclick={() => (changes = undefined)}>Leave as it is</button></div>
      <Say {task} />
    </Sheet>
  {/if}
  {#if leaving}
    <Sheet name="Give up {series.title}?" close={() => (leaving = false)}>
      <ul>
        <li>{plural(page.files.length, 'file')}, {bytes(page.files.reduce((sum, file) => sum + file.size, 0))}, with the whole folder to Drive’s trash. You can restore it there.</li>
        {#if follows.length}<li>It is not followed any more.</li>{/if}
        {#if jobs.length}<li>{plural(jobs.length, 'download')} cancelled.</li>{/if}
        <li>It leaves the library here.</li>
      </ul>
      <div class="row"><button class="main" disabled={task.busy} onclick={giveUp}>{task.busy ? 'Working…' : 'Give it up'}</button><button onclick={() => (leaving = false)}>Keep it</button></div>
      <Say {task} />
    </Sheet>
  {/if}

  {#if page.openings.length}<Openings series={id} gaps={page.openings} group={follows[0]?.rule.group ?? usual} changed={load} />{/if}
  {#if films}<section class="card"><Films {films} changed={async () => go('/collection')} /></section>{/if}
  {#if story}
    <h2>Episodes</h2>
    <section class="card">
      {#if !story.unclear && story.parts.some((part) => part.role === 'season')}<Episodes {story} {jobs} series={id} entry={series.meta?.anilist_id} />{/if}
      <Story {story} choices={all!.choices} group={follows[0]?.rule.group ?? usual} {changed} head={false} bars={story.unclear} />
    </section>
  {/if}

  {#if follows.length || editing}<h2 id="following">Following</h2>{/if}
  {#each follows as follow (follow.id)}
    <div class="card row spread">
      <span>
        {#if follow.rule.waits}
          <strong>{follow.rule.waits.title}</strong>, {due(follow.rule.waits)}
          <span class="soft small block">{wanted(follow.rule.waits.preset)}{follow.enabled ? '' : ', paused'}</span>
        {:else}
        <strong>{follow.rule.group ?? 'Any group'}</strong>{edition(follow.rule.edition, follow.rule.height) && `, ${edition(follow.rule.edition, follow.rule.height)}`}{follow.rule.season ? `, season ${follow.rule.season}` : ''}
        <span class="soft small">{doing(follow)}</span>
        {/if}
      </span>
      <span class="row">
        {#if follow.rule.waits}
          <button onclick={() => (asking = { follow, preset: $state.snapshot(follow.rule.waits!.preset) })}>Edit</button>
          {#if follow.rule.waits.out}<button disabled={task.busy} onclick={() => decide(follow)}>Choose a group</button>{/if}
        {:else}<button onclick={() => (editing = { follow, rule: follow.rule })}>Edit</button>{/if}
        <button onclick={() => pause(follow)}>{follow.enabled ? 'Pause' : 'Resume'}</button>
        <button onclick={() => stop(follow)}>Stop following</button>
      </span>
    </div>
  {/each}
  {#if asking}
    <form class="card" onsubmit={(event) => { event.preventDefault(); ask() }}>
      <PresetForm bind:value={asking.preset} needed />
      <div class="row last"><button class="main" disabled={task.busy}>Save</button><button type="button" onclick={() => (asking = undefined)}>Close</button></div>
    </form>
  {/if}
  {#if editing}
    <section class="card">
      {#key editing}<RuleForm start={editing.rule} series={id} {bound} action={editing.follow ? 'Save' : 'Follow'} {save} />{/key}
      <button class="link small" onclick={() => (editing = undefined)}>Close</button>
    </section>
  {:else if follows.length}
    <button disabled={task.busy} onclick={propose}>{task.busy ? 'Working…' : 'Add another follow'}</button>
  {/if}

  {#if finding}
    <h2 id="releases">Releases</h2>
    <Offers series={id} {missing} taken={changed} group={follows[0]?.rule.group ?? usual} start />
  {/if}

  {#if jobs.length}<p><a href="/queue">{jobs.length} in the queue</a></p>{/if}

  {#each folders as [folder, files], at (folder)}
    <details class="files" open={at === folders.length - 1}>
    <summary><h2>{folder || 'Files'}</h2> {files.length} {files.length === 1 ? 'file' : 'files'}</summary>
    <ul class="list">
      {#each files as file (file.uid)}
        <li>
          <label class="tick">
            <input type="checkbox" value={file.uid} bind:group={selected} />
            <span class="name">{file.item?.startsWith('x') ? 'Extra' : file.item ? item(file.item) : file.leftover ? 'Leftover of a broken copy' : 'Extra'} <span class="soft small">{file.name}, {bytes(file.size)}</span></span>
          </label>
        </li>
      {/each}
    </ul>
    </details>
  {/each}
  {#if selected.length}<div class="bar card row"><span>{selected.length} selected</span><button onclick={trashSelected}>Move to Drive’s trash…</button><button onclick={() => (selected = [])}>Clear</button></div>{/if}
{:else if gone}
  <h1>This series cannot be shown</h1>
  <p>{gone}</p>
  <p><a href="/library">Open the library</a></p>
{:else}
  <Say {task} />
  <Ghosts shape="rows" count={6} />
{/if}

<style>
  .head { display: flex; gap: 1.4rem; align-items: flex-start; }
  .head img { width: 9rem; border-radius: var(--radius); }
  .head h1 { margin-bottom: 0.3rem; overflow-wrap: anywhere; }
  .about { max-width: 65ch; display: -webkit-box; -webkit-line-clamp: 4; line-clamp: 4; -webkit-box-orient: vertical; overflow: hidden; }
  .actions { margin: 0.7rem 0 0.3rem; }
  h2 { scroll-margin-top: 1rem; }
  .files { margin-top: 1.4rem; }
  .files h2 { display: inline; color: var(--ink); }
  .files ul { margin-top: 0.5rem; }
  select { width: auto; max-width: 100%; }
  @media (max-width: 34rem) { .head img { width: 5rem; } }
</style>
