<script lang="ts">
  import { get, post } from '../lib/api'
  import { bytes, edition, item, ranges, when } from '../lib/format'
  import { go } from '../lib/route.svelte'
  import { Task } from '../lib/task.svelte'
  import type { Group, Kind, Meta, Root, Version } from '../lib/types'
  import Say from './Say.svelte'
  import TakeForm from './TakeForm.svelte'

  /** From a title to a followed group, on one screen. */
  let { title, meta, names, kind, roots, close }: {
    title: string
    meta: Meta | null
    names: string[]
    kind: Kind
    roots: Root[]
    close: () => void
  } = $props()

  // svelte-ignore state_referenced_locally
  let folder = $state(title)
  // svelte-ignore state_referenced_locally
  let root = $state(roots[0].id)
  let groups = $state<Group[]>()
  let picked = $state<string>()
  /** Place in the group's versions. */
  let chosen = $state(0)
  let season = $state<number | null>(null)
  /** `whole` takes one finished release instead of following. */
  let start = $state<'all' | 'next' | 'whole'>('all')
  let batch = $state<string>()
  /** The new series, once a release for it is being looked into. */
  let made = $state<number>()
  const looking = new Task()
  const following = new Task()

  const group = $derived(groups?.find((one) => one.name === picked))
  const version = $derived(group?.versions[chosen])
  const seasons = $derived([...new Set((version?.items ?? []).map((one) => Number(one.match(/^s(\d+)e/)?.[1] ?? 0)).filter(Boolean))])
  const items = $derived((version?.items ?? []).filter((one) => !season || !one.startsWith('s') || Number(one.match(/^s(\d+)e/)?.[1]) === season))
  const last = $derived(items.at(-1))

  function pick(one: Group) {
    picked = one.name
    choose(one.versions, 0)
  }
  function choose(versions: Version[], at: number) {
    const one = versions[at]
    chosen = at
    batch = one.batches[0]?.source
    start = !one.items.length && batch ? 'whole' : 'all'
    season = Number(one.items.at(-1)?.match(/^s(\d+)e/)?.[1] ?? 0) || null
  }
  looking.run(async () => {
    // Groups release under one of its names; the first with an answer will do.
    let found: Group[] = []
    for (const words of [...new Set([title, ...names, ...(meta?.titles ?? [])])].slice(0, 5)) {
      found = await get<Group[]>(`/groups?kind=${kind}&query=${encodeURIComponent(words)}`)
      if (found.length) break
    }
    groups = found
    if (found.length) pick(found[0])
  })
  const release = $derived(version?.batches.find((one) => one.source === batch))
  const holds = (one: { items: string[]; batches: { size: number | null }[] }) => [
    one.items.length && ranges(one.items),
    one.batches.length === 1 ? `1 batch${one.batches[0].size ? ` of ${bytes(one.batches[0].size)}` : ''}` : one.batches.length && `${one.batches.length} batches`,
  ].filter(Boolean).join(', ')
  const follow = () => following.run(async () => {
    if (start === 'whole') {
      made = await post<number>('/series', { root_id: root, title: folder, meta })
      return
    }
    const next = Number(last?.match(/(\d+)(?:\.\d+)?$/)?.[1] ?? 0) + 1
    const id = await post<number>('/start', {
      root_id: root, title: folder, meta, group: picked, height: version?.height ?? null, edition: version?.edition, season, names: group?.names ?? [],
      from: start === 'next' ? next : null,
    })
    go(`/series/${id}`)
  })
</script>

<button class="link" onclick={close}>Back</button>
<div class="head">
  {#if meta?.cover}<img src={meta.cover} alt="" />{/if}
  <div class="grow">
    <h1>{title}</h1>
    {#if meta?.description}<p class="about">{meta.description}</p>{/if}
  </div>
</div>

{#if made && release}
  <h2>What should be downloaded?</h2>
  <TakeForm series={made} {release} taken={async () => go(`/series/${made}`)} />
{:else}
<h2>Who should it come from?</h2>
{#if looking.busy}<p class="soft">Asking your sources…</p>{/if}
<Say task={looking} />
{#if groups && !groups.length}
  <p>Nobody has released this under a name your sources know.</p>
{:else if groups}
  <ul class="list groups">
    {#each groups as one (one.name)}
      <li>
        <label class="tick">
          <input type="radio" name="group" checked={picked === one.name} onchange={() => pick(one)} />
          <span>
            <strong>{one.name}</strong>
            {holds(one)}
            <span class="soft small block">{[kind === 'anime' && (one.versions.length > 1 ? `${one.versions.length} versions` : edition(one.versions[0].edition, one.versions[0].height)), `${one.seeders} seeders`, one.latest && `latest ${when(one.latest)}`].filter(Boolean).join(', ')}</span>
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
                  <span class="soft small block">{[holds(one), `${one.seeders} seeders`, one.latest && `latest ${when(one.latest)}`].filter(Boolean).join(', ')}</span>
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
          <label class="wide"><span>Release</span><select bind:value={batch}>{#each version?.batches ?? [] as one (one.source)}<option value={one.source}>{[one.title, bytes(one.size), one.seeders != null && `${one.seeders} seeders`].filter(Boolean).join(', ')}</option>{/each}</select></label>
        {/if}
        {#if start !== 'whole' && kind === 'anime' && seasons.length > 1}
          <label><span>Season</span><select bind:value={season}>{#each seasons as one (one)}<option value={one}>{one}</option>{/each}</select></label>
        {/if}
        <label><span>Folder name</span><input bind:value={folder} required /></label>
        {#if roots.length > 1}
          <label><span>Library</span><select bind:value={root}>{#each roots as one (one.id)}<option value={one.id}>{one.name}</option>{/each}</select></label>
        {/if}
      </div>
      <div class="row go">
        <button class="main" disabled={following.busy}>{following.busy ? 'Setting it up…' : start === 'whole' ? 'Choose its files' : `Follow ${group.name}`}</button>
        <Say task={following} />
      </div>
    </form>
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
  .wide { grid-column: 1 / -1; min-width: 0; }
  form { margin-top: 1.2rem; }
</style>
