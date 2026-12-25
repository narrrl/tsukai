<script lang="ts">
  import { get, post } from '../lib/api'
  import { bytes, edition, item, plural, ranges, when } from '../lib/format'
  import { go } from '../lib/route.svelte'
  import { Task } from '../lib/task.svelte'
  import type { Batch, Group, Kind, Meta, Place, Root, Version } from '../lib/types'
  import Ghosts from './Ghosts.svelte'
  import Say from './Say.svelte'
  import Sieve, { any, passes } from './Sieve.svelte'
  import TakeForm from './TakeForm.svelte'

  /** From a title to a followed group, on one screen. */
  let { title, meta, names, kind, roots, place, close, head = true }: {
    title: string
    meta: Meta | null
    names: string[]
    kind: Kind
    roots: Root[]
    /** Where it stands in its show, when it comes from the collection. */
    place?: Place
    close: () => void
    /** Whether to say what it is. A page around it may have. */
    head?: boolean
  } = $props()

  // svelte-ignore state_referenced_locally
  let folder = $state(place?.folder ?? title)
  // svelte-ignore state_referenced_locally
  let root = $state(roots[0].id)
  let groups = $state<Group[]>()
  let picked = $state<string>()
  /** Place in the group's versions. */
  let chosen = $state(0)
  let season = $state<number | null>(null)
  let wish = $state(any())
  /** Groups that have it that way, with only what they have of it. */
  const fitting = $derived((groups ?? []).filter((one) => one.versions.some((way) => passes(way, wish))))
  /** `whole` takes one finished release instead of following. */
  let start = $state<'all' | 'next' | 'whole'>('all')
  let batch = $state<string>()
  /** Whether a release for it is being looked into. Nothing is added yet. */
  let looks = $state(false)
  /** Whether the suggestion was taken as it is. */
  let straight = $state(false)
  const looking = new Task()
  const following = new Task()

  const group = $derived(groups?.find((one) => one.name === picked))
  const version = $derived(group?.versions[chosen])
  const seasons = $derived([...new Set((version?.items ?? []).map((one) => Number(one.match(/^s(\d+)e/)?.[1] ?? 0)).filter(Boolean))])
  const items = $derived((version?.items ?? []).filter((one) => !season || !one.startsWith('s') || Number(one.match(/^s(\d+)e/)?.[1]) === season))
  const last = $derived(items.at(-1))

  /** One that is over is wanted whole, and best as one release. */
  const over = $derived(meta?.status === 'FINISHED')
  const fits = (one: Batch) => !!place?.season && one.seasons.includes(place.season)
  const shared = (one: Batch) => one.seeders !== 0
  /** How likely it is to arrive: not at all, perhaps, or for sure. Some sources
      count nobody. */
  const health = (seeders: number | null) => (seeders == null || seeders > 2 ? 2 : seeders ? 1 : 0)
  const words = (text: string) => new Set(text.toLowerCase().split(/[^\p{L}\p{N}]+/u).filter(Boolean))
  /** How much of a name of this one is in the title of a release. */
  const named = (one: Batch) => {
    const all = words(one.title)
    return Math.max(...[title, ...names].map((name) => { const own = [...words(name)]; return own.filter((word) => all.has(word)).length / (own.length || 1) }))
  }
  /** Whether the number of its season is beyond doubt. The later half of one is a season of its own to many groups. */
  const sure = $derived(!!place?.season && !place.before)
  /** The best of several: by season or by name, and the first of a show before later ones. */
  const best = (batches: Batch[]) => [...batches].sort((a, b) =>
    (sure ? Number(fits(b)) - Number(fits(a)) : named(b) - named(a) || Number(fits(b)) - Number(fits(a)) || (a.seasons[0] ?? 1) - (b.seasons[0] ?? 1)) || health(b.seeders) - health(a.seeders) || (b.seeders ?? 0) - (a.seeders ?? 0))[0]
  /** Whether it is this one at all: its season, or else its name. */
  const right = (one: Batch) => (sure ? fits(one) : named(one) > 0.7)
  /** Whether single episodes make up all of it. */
  const covers = (one: { items: string[] }) => one.items.length > 0 && one.items.length >= (meta?.count ?? 1) * 0.9
  /** The place of what has the best batch, in the order given where they are alike. */
  function whole(all: { batches: Batch[] }[]): number {
    const ranked = all.map((one, at) => ({ at, batch: best(one.batches) })).filter((one) => one.batch)
    ranked.sort((a, b) => Number(right(b.batch)) - Number(right(a.batch)) || health(b.batch.seeders) - health(a.batch.seeders) || a.at - b.at)
    return ranked[0]?.at ?? -1
  }
  function pick(one: Group) {
    picked = one.name
    const own = one.versions.filter((way) => passes(way, wish))
    choose(one.versions, one.versions.indexOf(own[over ? Math.max(0, whole(own)) : 0] ?? one.versions[0]))
  }
  /** One that has ended is wanted whole, unless nobody shares that and its episodes are there. */
  function suggest(all: Group[]): Group {
    const at = over ? whole(all) : 0
    const batch = at >= 0 ? best(all[at].batches) : undefined
    const single = over && (!batch || health(batch.seeders) < 2 || !right(batch)) && all.find((one) => covers(one) && health(one.seeders) === 2)
    return single || all[Math.max(0, at)]
  }
  function choose(versions: Version[], at: number) {
    const one = versions[at]
    chosen = at
    const held = best(one.batches)
    batch = held?.source
    start = held && (!one.items.length || (over && (health(held.seeders) === 2 || !covers(one)))) ? 'whole' : 'all'
    const there = new Set(one.items.map((own) => Number(own.match(/^s(\d+)e/)?.[1] ?? 0)).filter(Boolean))
    // Which of several an entry is, only a person can tell when the show does not.
    const known = place?.season && one.items.some((own) => { const [, its, number] = own.match(/^s(\d+)e(\d+)/) ?? []; return Number(its) === place.season && Number(number) > (place.before ?? 0) })
    season = known ? place!.season! : there.size > 1 && meta ? null : ([...there].at(-1) ?? null)
  }
  looking.run(async () => {
    // Groups release under one of its names; the first with an answer will do.
    let found: Group[] = []
    const all = [...new Set([title, ...names])]
    if (place && meta?.anilist_id) found = await post<Group[]>(`/titles/${meta.anilist_id}/groups`, all)
    else for (const words of [...new Set([title, ...names, ...(meta?.titles ?? [])])].slice(0, 5)) {
      found = await get<Group[]>(`/groups?kind=${kind}&query=${encodeURIComponent(words)}`)
      if (found.length) break
    }
    groups = found
    if (found.length) pick(suggest(found))
    suggested = certain
  })
  function sift() {
    if (!fitting.length) picked = undefined
    else if (!version || !fitting.some((one) => one.name === picked) || !passes(version, wish)) pick(suggest(fitting.map((one) => ({ ...one, batches: one.versions.filter((way) => passes(way, wish)).flatMap((way) => way.batches) }))))
  }
  const release = $derived(version?.batches.find((one) => one.source === batch))
  const holds = (one: { items: string[]; batches: { size: number | null }[] }) => [
    one.items.length && ranges(one.items),
    one.batches.length === 1 ? `1 batch${one.batches[0].size ? ` of ${bytes(one.batches[0].size)}` : ''}` : one.batches.length && `${one.batches.length} batches`,
  ].filter(Boolean).join(', ')
  /** Whether what is chosen from the start can be taken without a look at the
      others: it is this one beyond doubt, and people share it. How much of a
      manga a batch has, only its files tell. */
  const certain = $derived.by(() => {
    if (!version || kind !== 'anime') return false
    if (start === 'whole') return !!release && right(release) && (sure || !release.seasons.length || release.seasons.includes(1)) && (release.seeders ?? 0) > 2
    return (version.seeders ?? 0) > 2 && (!over || covers(version)) && (seasons.length < 2 || !!season)
  })
  let suggested = $state(false)
  const getIt = () => {
    straight = true
    follow()
  }
  const follow = () => following.run(async () => {
    if (start === 'whole') {
      looks = true
      return
    }
    const next = Number(last?.match(/(\d+)(?:\.\d+)?$/)?.[1] ?? 0) + 1
    const id = await post<number>('/start', {
      root_id: root, title: folder, meta, group: picked, height: version?.height ?? null, edition: version?.edition, season, names: group?.names ?? [],
      from: start === 'next' ? next : place?.before && season === place.season ? place.before + 1 : null,
    })
    go(`/series/${id}`)
  })
</script>

<button class="link" onclick={() => (looks ? (looks = straight = false) : close())}>{looks || head ? 'Back' : 'Close'}</button>
{#if head}
<div class="head">
  {#if meta?.cover}<img src={meta.cover} alt="" />{/if}
  <div class="grow">
    <h1>{title}</h1>
    {#if meta?.description}<p class="about">{meta.description}</p>{/if}
  </div>
</div>
{/if}

{#if looks && release}
  <h2>What should be downloaded?</h2>
  <p class="soft small name">{release.title}</p>
  <TakeForm series={{ root_id: root, title: folder, meta }} {release} straight={straight ? { season: place?.season ?? null, after: place?.before ?? 0, count: meta?.count ?? 1 } : undefined} wanted={place?.wanted} taken={async (id) => go(`/series/${id}`)} />
{:else}
{#if suggested && group && version}
  <section class="best">
    <h2>Best match</h2>
    <p class="name"><strong>{group.name}</strong>, {edition(version.edition, version.height)}<span class="soft small block">{start === 'whole' && release ? release.title : group.example}</span></p>
    <p class="soft small">{start === 'whole' && release ? `One batch${release.size ? ` of ${bytes(release.size)}` : ''}, ${plural(release.seeders ?? 0, 'seeder')}` : `${ranges(items)}${over ? '' : ', and what comes after'}, ${plural(version.seeders, 'seeder')}`}. {start === 'whole' && (meta?.count ?? 1) > 1 ? `Only the ${meta!.count} episodes are taken, not what else is in it. ` : ''}Goes to the folder “{folder}”{roots.length > 1 ? ` in ${roots.find((one) => one.id === root)?.name}` : ''}.</p>
    <div class="row"><button class="main" disabled={following.busy} onclick={getIt}>{following.busy ? 'Setting it up…' : 'Get it'}</button><button disabled={following.busy} onclick={() => (suggested = false)}>Choose another</button><Say task={following} /></div>
  </section>
{:else}
<details class="own">
  <summary>Use your own link or .torrent file</summary>
  <TakeForm series={{ root_id: root, title: folder, meta }} wanted={place?.wanted} taken={async (id) => go(`/series/${id}`)} />
</details>
<h2>Who should it come from?</h2>
{#if looking.busy}<p class="soft">Asking your sources…</p><Ghosts shape="rows" count={3} />{/if}
<Say task={looking} />
{#if groups && !groups.length}
  <p>Nobody has released this under a name your sources know.</p>
{:else if groups}
  {#if groups.length > 3}<Sieve ways={groups.flatMap((one) => one.versions)} bind:wish={() => wish, (next) => { wish = next; sift() }} />{/if}
  {#if !fitting.length}<p>Nobody has it that way.</p>{/if}
  <ul class="list groups">
    {#each fitting as one (one.name)}
      <li>
        <label class="tick">
          <input type="radio" name="group" checked={picked === one.name} onchange={() => pick(one)} />
          <span>
            <strong>{one.name}</strong>
            {holds(one)}
            <span class="soft small block">{[kind === 'anime' && (one.versions.length > 1 ? `${one.versions.length} versions` : edition(one.versions[0].edition, one.versions[0].height)), plural(one.seeders, 'seeder'), one.latest && `latest ${when(one.latest)}`].filter(Boolean).join(', ')}</span>
            {#if picked === one.name}<span class="soft small block name">{one.example}</span>{/if}
          </span>
        </label>
      </li>
    {/each}
  </ul>

  {#if group}
    <form onsubmit={(event) => { event.preventDefault(); follow() }}>
      {#if group.versions.length > 1}
        <h3>Which version?</h3>
        <p class="soft small">{group.name} has it more than once. Only the one you pick is downloaded.</p>
        <ul class="list versions">
          {#each group.versions as one, at (at)}
            <li>
              <label class="tick">
                <input type="radio" name="version" checked={chosen === at} onchange={() => choose(group.versions, at)} />
                <span>
                  <strong>{edition(one.edition, one.height)}</strong>
                  <span class="soft small block">{[holds(one), plural(one.seeders, 'seeder'), one.latest && `latest ${when(one.latest)}`].filter(Boolean).join(', ')}</span>
                </span>
              </label>
            </li>
          {/each}
        </ul>
      {/if}
      <div class="fields">
        <label>
          <span>Start with</span>
          <select bind:value={start}>
            <option value="all">{group.versions.length > 1 ? 'Everything in this version' : `Everything ${group.name} has`}</option>
            {#if version?.batches.length}<option value="whole">One finished batch</option>{/if}
            <option value="next">Only what comes after {last ? item(last) : 'now'}</option>
          </select>
        </label>
        {#if start === 'whole'}
          <label class="wide"><span>Release</span><select bind:value={batch}>{#each version?.batches ?? [] as one (one.source)}<option value={one.source}>{[one.title, bytes(one.size), one.seeders != null && plural(one.seeders, 'seeder')].filter(Boolean).join(', ')}</option>{/each}</select></label>
          {#if release && health(release.seeders) < 2}<p class="warn small wide">{shared(release) ? 'Hardly anybody shares this one, so it may take very long.' : 'Nobody shares this one right now, so it may never arrive.'}</p>{/if}
          {#if release && sure && release.seasons.length && !fits(release)}<p class="warn small wide">This says it is season {release.seasons.join(' and ')}. You are looking for season {place?.season}.</p>{/if}
        {/if}
        {#if start !== 'whole' && kind === 'anime' && seasons.length > 1}
          <label><span>Season</span><select bind:value={season} required>{#if !season}<option value={null} disabled>Which one is it?</option>{/if}{#each seasons as one (one)}<option value={one}>{one}</option>{/each}</select></label>
        {/if}
        <label><span>Folder name</span><input bind:value={folder} required /></label>
        {#if roots.length > 1}
          <label><span>Library</span><select bind:value={root}>{#each roots as one (one.id)}<option value={one.id}>{one.name}</option>{/each}</select></label>
        {/if}
      </div>
      <div class="row go">
        <button class="main" disabled={following.busy || (start !== 'whole' && kind === 'anime' && seasons.length > 1 && !season)}>{following.busy ? 'Setting it up…' : start === 'whole' ? 'Choose its files' : `Follow ${group.name}`}</button>
        <Say task={following} />
      </div>
    </form>
  {/if}
{/if}
{/if}
{/if}

<style>
  .head { display: flex; gap: 1.2rem; margin-top: 0.8rem; }
  .head img { width: 7rem; aspect-ratio: 2 / 3; object-fit: cover; border-radius: var(--radius); }
  .head h1 { margin-bottom: 0.3rem; overflow-wrap: anywhere; }
  .about { max-width: 65ch; display: -webkit-box; -webkit-line-clamp: 4; line-clamp: 4; -webkit-box-orient: vertical; overflow: hidden; }
  .groups { max-height: 26rem; overflow-y: auto; }
  .block { display: block; }
  .go { margin-top: 1rem; }
  .own { margin-top: 1rem; }
  .wide { grid-column: 1 / -1; min-width: 0; }
  form { margin-top: 1.2rem; }
</style>
