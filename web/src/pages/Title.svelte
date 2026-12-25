<script lang="ts">
  import { get, post } from '../lib/api'
  import { forget, recall } from '../lib/cache'
  import { formats, onDay } from '../lib/format'
  import { Task } from '../lib/task.svelte'
  import type { Found, Kind, Place, Root, Settings, Told } from '../lib/types'
  import Chooser from '../parts/Chooser.svelte'
  import First from '../parts/First.svelte'
  import Ghosts from '../parts/Ghosts.svelte'
  import Icon from '../parts/Icon.svelte'
  import Say from '../parts/Say.svelte'
  import Shelf from '../parts/Shelf.svelte'

  /** All about one title before it is in the library. */
  let { kind, id, getting = false }: { kind: Kind; id: number; getting?: boolean } = $props()

  let told = $state<Told>()
  let roots = $state<Root[]>()
  let sourced = $state(true)
  let place = $state<Place>()
  // svelte-ignore state_referenced_locally
  let open = $state(getting)
  let first = $state(false)
  let whole = $state(false)
  const task = new Task()
  const placing = new Task()
  task.run(async () => {
    const [found, all, own] = await Promise.all([recall<Told>(`/explore/${kind}/${id}`), get<Root[]>('/roots'), get<{ settings: Settings }>('/settings')])
    told = { ...found }
    roots = all.filter((root) => root.kind === kind)
    sourced = own.settings.sources.some((source) => source.kind === kind)
    if (open) look()
  })
  /** Where it stands in its show decides which release fits. For a show nobody
      asked about yet it takes seconds, so it begins as the button is reached. */
  const prepare = () => {
    if (kind === 'anime') recall(`/titles/${id}`, 1).catch(() => {})
  }
  const look = () => placing.run(async () => {
    open = true
    if (kind === 'anime') place = await recall<Found & Place>(`/titles/${id}`, 1)
    ready = true
  })
  let ready = $state(false)

  const states: Record<string, string> = { FINISHED: 'Finished', RELEASING: 'Coming out now', NOT_YET_RELEASED: 'Not out yet', CANCELLED: 'Cancelled', HIATUS: 'On hiatus' }
  const words = (text: string) => text.charAt(0) + text.slice(1).toLowerCase().replaceAll('_', ' ')
  const facts = $derived(
    told
      ? [
          told.format && (formats[told.format] ?? words(told.format)),
          told.meta.count && told.meta.count > 1 && `${told.meta.count} ${kind === 'anime' ? 'episodes' : 'chapters'}`,
          told.duration && `${told.duration} minutes${(told.meta.count ?? 2) > 1 ? ' each' : ''}`,
          told.aired ? words(told.aired).replace('Fall', 'Autumn') : told.meta.year,
          told.studios.join(', '),
          told.source && told.source !== 'ORIGINAL' && `from a ${words(told.source).toLowerCase()}`,
        ].filter(Boolean).join(', ')
      : '',
  )
  const relations: Record<string, string> = {
    PARENT: 'Main story', SIDE_STORY: 'Side story', SPIN_OFF: 'Spin-off', ALTERNATIVE: 'Another version', SUMMARY: 'Recap', ADAPTATION: 'Adaptation',
    SOURCE: 'What it is based on', COMPILATION: 'Compilation', CONTAINS: 'Part of it', OTHER: 'Related', PREQUEL: 'Before this', SEQUEL: 'After this',
  }
  let line = $state<(Found & { relation?: string; kind: Kind })[]>([])
  let around = $state<(Found & { relation: string; kind: Kind })[]>([])
  $effect(() => {
    if (!told) return
    const direct = (one: { relation: string }) => ['PREQUEL', 'SEQUEL'].includes(one.relation)
    const own = told.related.filter(direct)
    line = own.length ? [...own.filter((one) => one.relation === 'PREQUEL'), told, ...own.filter((one) => one.relation === 'SEQUEL')] : []
    around = told.related.filter((one) => !direct(one))
  })
  const relation = (one: Found) => relations[(one as { relation?: string }).relation ?? ''] ?? 'This one'

  const saving = new Task()
  const save = () => saving.run(async () => {
    if (told!.saved) await post('/saved/remove', { kind, id })
    else await post('/saved', { ...told })
    told!.saved = !told!.saved
    forget()
    return told!.saved ? 'Saved for later.' : 'No longer saved.'
  })
  const early = $derived(told?.meta.status === 'NOT_YET_RELEASED')
  /** Few have a release yet, so who is first is still open. */
  const fresh = $derived(kind === 'anime' && (early || (told?.meta.status === 'RELEASING' && (told.meta.next?.[0] ?? 9) <= 2)))
</script>

{#if told && roots}
  {#if told.banner}<div class="banner" style:background-image="url({JSON.stringify(told.banner)})"></div>{/if}
  <div class={{ head: true, over: told.banner }}>
    {#if told.meta.cover}<img src={told.meta.cover} alt="" />{/if}
    <div class="grow">
      <h1>{told.title}</h1>
      {#if told.meta.titles[1]}<p class="soft small name">{told.meta.titles.slice(1, 3).join(', ')}</p>{/if}
      <p>{#if told.score}<strong>{told.score}%</strong>{', '}{/if}{states[told.meta.status ?? ''] ?? ''}{#if told.meta.next}, episode {told.meta.next[0]} airs {onDay(told.meta.next[1]).replace(/^To/, 'to')}{/if}</p>
      <p class="soft small">{facts}</p>
      <div class="row actions">
        {#if told.series}<a class="button main" href="/series/{told.series}">Open in your library</a>
        {:else if roots.length}
          {#if fresh}<button class="main" disabled={first} onclick={() => { first = true; open = false }}>Follow from episode 1</button>{/if}
          {#if !early}<button class={{ main: !fresh }} disabled={open} onpointerenter={prepare} onfocus={prepare} onclick={() => { first = false; look() }}>Add to the library</button>{/if}
        {/if}
        {#if !told.series}<button class={{ main: early && !fresh && !told.saved }} disabled={saving.busy} aria-pressed={told.saved} onclick={save}><span class="row icon"><Icon name="save" size={18} />{told.saved ? 'Saved' : 'Save for later'}</span></button>{/if}
        {#if told.trailer}<a class="button" href={told.trailer} target="_blank" rel="noreferrer">Trailer</a>{/if}
        <a class="small" href="https://anilist.co/{kind}/{id}" target="_blank" rel="noreferrer">AniList</a>
      </div>
      <Say task={saving} />
    </div>
  </div>

  {#if first}
    <section class="card get">
      {#if !sourced}<p class="warn">No source for {kind} yet, so no release can be found. Paste a site’s address under <a href="/settings">Settings</a>.</p>
      {:else}<First one={told} {roots} close={() => (first = false)} />{/if}
    </section>
  {/if}
  {#if open}
    <section class="card get">
      {#if !roots.length}<p>Choose a folder for {kind} under <a href="/settings">Settings</a> first.</p>
      {:else if !sourced}<p class="warn">No source for {kind} yet, so no release can be found. Paste a site’s address under <a href="/settings">Settings</a>.</p>
      {:else if ready}<Chooser title={told.title} meta={told.meta} names={told.meta.titles} {kind} {roots} {place} head={false} close={() => (open = false)} />
      {:else}<Ghosts shape="rows" count={3} />{/if}
      <Say task={placing} />
    </section>
  {/if}

  {#if told.genres.length}<p class="row genres">{#each told.genres as genre (genre)}<a class="tag" href="/discover?kind={kind}&genre={encodeURIComponent(genre)}">{genre}</a>{/each}</p>{/if}
  {#if told.meta.description}
    <p class={{ about: true, short: !whole }}>{told.meta.description}</p>
    {#if told.meta.description.length > 420}<button class="link small" onclick={() => (whole = !whole)}>{whole ? 'Less' : 'Read more'}</button>{/if}
  {/if}
  {#if line.length}<Shelf name="In order" bind:titles={line} {kind} note={relation} />{/if}
  {#if around.length}<Shelf name="Around it" bind:titles={around} {kind} note={relation} />{/if}
  {#if told.similar.length}<Shelf name="People who like it also like" bind:titles={told.similar} {kind} />{/if}
{:else if task.error}
  <Say {task} />
{:else}
  <Ghosts shape="rows" count={4} />
{/if}

<style>
  .banner { height: 13rem; margin: -1.6rem calc(50% - 50vw) 0; background-size: cover; background-position: center; mask-image: linear-gradient(#000 45%, transparent); }
  .head { display: flex; gap: 1.4rem; align-items: flex-start; }
  .head.over { position: relative; margin-top: -4.5rem; align-items: flex-end; }
  .head img { width: 10rem; aspect-ratio: 2 / 3; object-fit: cover; border-radius: var(--radius); box-shadow: 0 6px 24px rgb(0 0 0 / 0.25); }
  .head h1 { margin-bottom: 0.2rem; overflow-wrap: anywhere; }
  .actions { margin-top: 0.8rem; }
  .icon { gap: 0.35rem; }
  .get { margin-top: 1.4rem; }
  .genres { margin-top: 1.2rem; gap: 0.4rem; }
  .about { max-width: 70ch; }
  .short { display: -webkit-box; -webkit-line-clamp: 5; line-clamp: 5; -webkit-box-orient: vertical; overflow: hidden; }
  @media (max-width: 36rem) {
    .banner { height: 9rem; }
    .head, .head.over { align-items: flex-start; }
    .head.over { margin-top: -2.5rem; }
    .head img { width: 6rem; }
    .head h1 { font-size: 1.3rem; }
    .over h1 { margin-top: 2.7rem; }
  }
</style>
