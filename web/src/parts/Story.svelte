<script lang="ts">
  import { get, post } from '../lib/api'
  import { bytes, item, plural, ranges, when } from '../lib/format'
  import { Task } from '../lib/task.svelte'
  import type { Collection, Layout, Listed, Step, Story, StoryPart } from '../lib/types'
  import Offers from './Offers.svelte'
  import Say from './Say.svelte'

  /** What the library has of a show, what it lacks, and what lies oddly. */
  let { story, choices, group = story.group, changed, head = true, bars = true }: {
    story: Story
    choices: Collection['choices']
    group?: string | null
    changed: () => Promise<void>
    head?: boolean
    /** Whether to list how much of each season is here. */
    bars?: boolean
  } = $props()

  const task = new Task()
  let finding = $state<number>()
  let steps = $state<Step[]>()
  let ticked = $state<string[]>([])

  const seasons = $derived(story.parts.filter((part) => part.role === 'season'))
  const others = $derived(story.parts.filter((part) => part.role !== 'season'))
  const here = (part: StoryPart) => Object.keys(part.held).length
  const enough = (part: StoryPart) => choices.enough.includes(part.id)
  const lacks = (part: StoryPart) => part.missing.length > 0 && !enough(part) && !story.unclear
  /** What is missing: the rest of a season each, and whole seasons together,
      because one release often has them all. */
  const holes = $derived.by(() => {
    const open = seasons.filter(lacks)
    const rows = open.filter(here).map((part) => [part])
    const homes = new Map<number, StoryPart[]>()
    for (const part of open.filter((one) => !here(one))) {
      const into = story.into[part.id]
      if (!into) rows.push([part])
      else if (homes.has(into)) homes.get(into)!.push(part)
      else homes.set(into, [part])
    }
    return [...rows, ...homes.values()]
  })
  const wanted = (parts: StoryPart[]) => parts.flatMap((part) => part.wanted)
  function lack(parts: StoryPart[]): string {
    if (parts.some(here)) return `Missing in ${name(parts[0]).replace(/^(Season|Episodes)\b/, (first) => first.toLowerCase())}`
    if (parts.length === 1) return `${name(parts[0])} is not here`
    return `${parts.length} seasons are not here`
  }
  const settled = $derived(seasons.filter((part) => part.missing.length && enough(part)))
  const absent = $derived(others.filter((part) => !here(part) && part.status !== 'NOT_YET_RELEASED'))

  /** `Season 2`, or which stretch of it where it is several entries. */
  function name(part: StoryPart): string {
    if (part.role !== 'season') return part.title
    const own = seasons.filter((other) => other.line === part.line)
    // The show went on under another name, which has a first season again.
    const other = part.line === seasons[0].line ? '' : own[0].title
    if (own.length === 1 && (part.season ?? 1) === 1) return other || 'Episodes'
    const split = own.some((other) => other !== part && other.season === part.season)
    const from = part.before + 1
    return `${other && `${other}, `}Season ${part.season}${!split ? '' : part.count ? `, E${from} to E${part.before + part.count}` : `, from E${from}`}`
  }
  function told(part: StoryPart): string {
    if (part.status === 'NOT_YET_RELEASED') return 'not out yet'
    const total = part.count ? ` of ${part.count}` : ''
    return `${here(part)}${total}${part.next ? `, next ${when(part.next[1])}` : ''}`
  }
  const count = (number: number, one: string, more: string) => `${number} ${number === 1 ? one : more}`
  const cuts = (part: StoryPart) => Math.max(0, ...Object.values(part.held).map((files) => files.length))
  const share = (part: StoryPart) => Math.min(100, (100 * here(part)) / (part.count ?? Math.max(1, here(part) + part.missing.length)))

  const choose = (...all: object[]) => task.run(async () => {
    for (const choice of all) await post('/collection/choice', choice)
    await changed()
  })
  const show = () => task.run(async () => {
    steps = await get<Step[]>(`/collection/${story.key}/steps`)
  })
  const arrange = () => task.run(async () => {
    const stayed = await post<string[]>(`/collection/${story.key}/arrange`, steps!.map((step) => step.uid))
    steps = undefined
    await changed()
    return stayed.length ? `Done, but ${stayed.length} stayed because a file of that name is there: ${stayed.join(', ')}` : 'Done.'
  })
  const trash = () => task.run(async () => {
    const own = new Map<number, string[]>()
    for (const uid of ticked) own.set(story.files[uid].series, [...(own.get(story.files[uid].series) ?? []), uid])
    for (const [series, uids] of own) {
      await post(`/series/${series}/changes`, uids.map((uid) => ({ do: 'trash', uid, name: story.files[uid].name })))
    }
    ticked = []
    await changed()
    return 'In Drive’s trash.'
  })
  /** The number files share, as `S03E01`. */
  function shared(uids: string[]): { entry: number; text: string } {
    for (const part of story.parts) {
      for (const [number, held] of Object.entries(part.held)) {
        if (!held.includes(uids[0])) continue
        return { entry: part.id, text: item(part.numbers[number]) || part.title }
      }
    }
    return { entry: 0, text: '' }
  }
  /** Who the double files are from, with what would go if theirs were kept. A
      number none of theirs has is left alone, so nothing is lost by it. */
  const sides = $derived.by(() => {
    const from = (uid: string) => story.files[uid].group || story.files[uid].folder || 'No group'
    const all = [...new Set(story.twice.flatMap((files) => files.map(from)))]
    return all.map((name) => {
      const met = story.twice.filter((files) => files.some((uid) => from(uid) === name))
      const rest = met.flatMap((files) => files.filter((uid) => from(uid) !== name))
      return { name, rest, freed: rest.reduce((sum, uid) => sum + story.files[uid].size, 0) }
    }).filter((one) => one.rest.length)
  })
  const about = (file: Listed) => [file.folder, file.group, file.height && `${file.height}p`, bytes(file.size)].filter(Boolean).join(', ')
  const layouts: [Layout | '', string][] = [['', 'Like the others'], ['seasons', 'One folder for the show'], ['entries', 'A folder for each season'], ['as_is', 'Leave as it is']]
</script>

<article>
  {#if head}<h3><a href="/series/{story.series[0]}">{story.title}</a></h3>{/if}
  {#if bars}<ul class="parts">
    {#each seasons as part (part.id)}
      <li title={part.title}>
        <span class="small"><strong>{name(part)}</strong> <span class={lacks(part) ? 'warn' : 'soft'}>{told(part)}</span></span>
        <span class="meter" aria-hidden="true"><span class={{ part: lacks(part) }} style:width="{share(part)}%"></span></span>
      </li>
    {/each}
  </ul>{/if}

  <ul class="list">
    {#each holes as parts (parts[0].id)}
      {const first = $derived(parts[0])}
      {const into = $derived(story.into[first.id])}
      <li>
        <div class="row spread">
          <span class="grow">{lack(parts)}: <span class="warn">{parts.map((part) => ranges(part.wanted)).join(', ')}</span> <span class="soft small block">{parts.map((part) => part.title).join(', ')}</span></span>
          <span class="row">
            {#if parts.every((part) => story.coming.includes(part.id))}<a href="/queue">On its way</a>
            {:else if into}<button onclick={() => (finding = finding === first.id ? undefined : first.id)}>{finding === first.id ? 'Close' : parts.some(here) ? 'Find episodes' : parts.length > 1 ? 'Find seasons' : 'Find season'}</button>
            {:else}<a class="button" href="/add/{first.id}">Find season</a>{/if}
            <button class="link small" disabled={task.busy} onclick={() => choose(...parts.map((part) => ({ set: 'enough', entry: part.id, on: true })))}>I have enough</button>
          </span>
        </div>
        {#if finding === first.id && into}
          <div class="inside"><Offers series={into} missing={wanted(parts)} {group} taken={changed} only names={[...(group ? [`${story.title} ${group}`] : []), ...parts.slice(0, 2).map((part) => part.title), ...parts.slice(0, 2).filter((part) => part.season).map((part) => `${story.title} S${String(part.season).padStart(2, '0')}`)]} /></div>
        {/if}
      </li>
    {/each}
    {#if story.twice.length > 1 && sides.length > 1}
      <li>
        <p>{story.twice.length} episodes are here more than once. Keep those of one group and tick the others:</p>
        <div class="row">
          {#each sides as one (one.name)}
            <button aria-pressed={ticked.length === one.rest.length && one.rest.every((uid) => ticked.includes(uid))} onclick={() => (ticked = one.rest)}>Keep {one.name} <span class="soft small">{plural(one.rest.length, 'other')}, {bytes(one.freed)}</span></button>
          {/each}
        </div>
      </li>
    {/if}
    {#each story.twice as files (files[0])}
      {const own = $derived(shared(files))}
      <li>
        <div class="row spread"><span>{files.length} files for {own.text}</span><button class="link small" disabled={task.busy} onclick={() => choose({ set: 'several', entry: own.entry, on: true })}>Keep them all</button></div>
        {#each files as uid (uid)}
          <label class="tick small"><input type="checkbox" value={uid} bind:group={ticked} /><span class="name">{story.files[uid].name} <span class="soft">{about(story.files[uid])}</span></span></label>
        {/each}
      </li>
    {/each}
    {#if story.leftovers.length}
      <li>
        <span>Left behind by a broken copy</span>
        {#each story.leftovers as uid (uid)}
          <label class="tick small"><input type="checkbox" value={uid} bind:group={ticked} /><span class="name">{story.files[uid].name} <span class="soft">{about(story.files[uid])}</span></span></label>
        {/each}
      </li>
    {/if}
    {#if ticked.length}
      <li class="row"><button class="main" disabled={task.busy} onclick={trash}>Move {plural(ticked.length, 'file')} to Drive’s trash, {bytes(ticked.reduce((sum, uid) => sum + (story.files[uid]?.size ?? 0), 0))}</button><button onclick={() => (ticked = [])}>Clear</button></li>
    {/if}
    {#if story.moves}
      <li>
        <div class="row spread">
          <span>{story.moves} {story.moves === 1 ? 'file lies' : 'files lie'} in another folder than you chose</span>
          <button disabled={task.busy} onclick={() => (steps ? (steps = undefined) : show())}>{steps ? 'Close' : 'Show the changes'}</button>
        </div>
        {#if steps}
          <ol class="steps small">{#each steps as step (step.uid)}<li><span class="soft name">{step.from}</span><span class="name">{step.to}</span></li>{/each}</ol>
          <p class="soft small">The files stay the same, so what you have watched is kept. Folders left empty go to Drive’s trash.</p>
          <div class="row"><button class="main" disabled={task.busy} onclick={arrange}>{task.busy ? 'Moving…' : `Move ${plural(steps.length, 'file')}`}</button><button onclick={() => (steps = undefined)}>Not now</button></div>
        {/if}
      </li>
    {/if}
    {#if story.lost.length}
      <li>
        <details>
          <summary>{story.lost.length} {story.lost.length === 1 ? 'file fits' : 'files fit'} no season AniList knows{story.unclear ? ', so nothing is said about what is missing' : ''}</summary>
          <ul class="list small">{#each story.lost.slice(0, 50) as uid (uid)}<li class="name">{story.files[uid].name}</li>{/each}</ul>
        </details>
      </li>
    {/if}
  </ul>
  <Say {task} />

  <details class="more small">
    <summary>{absent.length ? `${absent.length} more around this show` : 'Folders'}{others.some(here) ? `, ${count(others.filter(here).length, 'film or special', 'films and specials')} here` : ''}</summary>
    {#if others.length}
      <ul class="list">
        {#each others as part (part.id)}
          <li class="row spread">
            <span class="grow">{part.title} <span class="soft">{[part.format === 'MOVIE' ? 'Film' : part.format === 'ONA' || part.format === 'TV' ? 'Show' : 'Special', part.year, (part.count ?? 0) > 1 && `${part.count} episodes`].filter(Boolean).join(', ')}</span></span>
            {#if here(part)}<span>{#if cuts(part) > 1}<span class="soft">{cuts(part)} cuts,</span>{' '}{/if}<a href="/series/{part.series}">In your library</a></span>
            {:else if part.status === 'NOT_YET_RELEASED'}<span class="soft">Not out yet</span>
            {:else}<a href="/add/{part.id}">Find it</a>{/if}
          </li>
        {/each}
      </ul>
    {/if}
    {#each settled as part (part.id)}
      <p>{ranges(part.wanted)} left out. <button class="link" onclick={() => choose({ set: 'enough', entry: part.id, on: false })}>Look for them again</button></p>
    {/each}
    {#each story.renames as own (own.series)}
      <p>“{own.from}” could be called “{own.to}”, like the other seasons. <button class="link" disabled={task.busy} onclick={() => task.run(async () => { await post(`/series/${own.series}/rename`, { title: own.to }); await changed() })}>Rename it</button></p>
    {/each}
    <label class="layout"><span>Folders of this show</span>
      <select value={choices.own[story.key] ?? ''} onchange={(event) => { steps = undefined; choose({ set: 'own', key: story.key, to: event.currentTarget.value || null }) }}>
        {#each layouts as [key, text] (key)}<option value={key}>{text}</option>{/each}
      </select>
    </label>
  </details>
</article>

<style>
  .block { display: block; }
  h3 { margin: 0 0 0.5rem; font-size: 1.1rem; overflow-wrap: anywhere; }
  h3 a { color: inherit; text-decoration: none; }
  h3 a:hover { text-decoration: underline; }
  .parts { list-style: none; margin: 0 0 0.6rem; padding: 0; display: grid; gap: 0.5rem 1rem; grid-template-columns: repeat(auto-fill, minmax(11rem, 1fr)); }
  .meter { display: block; height: 0.35rem; margin-top: 0.25rem; border-radius: 1rem; background: var(--line); overflow: hidden; }
  .meter span { display: block; height: 100%; background: var(--good); }
  .meter span.part { background: var(--warn); }
  .inside { margin-top: 0.6rem; }
  .steps { margin: 0.6rem 0; padding: 0; list-style: none; max-height: 22rem; overflow-y: auto; }
  .steps li { display: grid; padding: 0.35rem 0; border-top: 1px solid var(--line); }
  .tick { margin-top: 0.35rem; }
  .tick > span { font-size: inherit; }
  .more { margin-top: 0.5rem; }
  .layout { margin-top: 0.8rem; }
  .layout select { width: auto; max-width: 100%; }
</style>
