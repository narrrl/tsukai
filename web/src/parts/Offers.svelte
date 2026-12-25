<script lang="ts">
  import { untrack } from 'svelte'
  import { get, post } from '../lib/api'
  import { bytes, edition, item, plural, ranges, when } from '../lib/format'
  import { Task } from '../lib/task.svelte'
  import type { Offer } from '../lib/types'
  import Say from './Say.svelte'
  import Sieve, { any, passes } from './Sieve.svelte'
  import TakeForm from './TakeForm.svelte'

  /** Releases of one series, each a click from the queue. */
  let { series, group, missing, taken, only = false, start = false, names = [] }: {
    series: number
    group: string | null
    missing: string[]
    taken: () => Promise<void>
    /** Look for `missing` at once and for nothing else. */
    only?: boolean
    /** Look at once, for everything. */
    start?: boolean
    /** What else to search by while something is not found. */
    names?: string[]
  } = $props()

  let offers = $state<Offer[]>()
  let words = $state('')
  let got = $state<string[]>([])
  let all = $state(false)
  /** Whether releases that say they are of another season are listed too. */
  let wide = $state(false)
  let wish = $state(any())
  const task = new Task()

  const search = () => task.run(async () => {
    all = !only && !!words.trim()
    offers = undefined
    let found: Offer[] = []
    for (const query of words.trim() ? [words.trim()] : only ? ['', ...names] : ['']) {
      const next = await get<Offer[]>(`/series/${series}/offers?query=${encodeURIComponent(query)}`)
      found = [...found, ...next.filter((offer) => !found.some((own) => own.source === offer.source))]
      if (missing.every((item) => found.some((offer) => offer.item === item && same(offer)))) break
    }
    offers = found
  })
  $effect(() => {
    if (only || start) untrack(() => void search())
  })
  const same = (offer: Offer) => !!group && offer.group?.toLowerCase() === group.toLowerCase()
  /** Whether a release of several may hold something missing. */
  const lacking = $derived(new Set(missing.map((item) => Number(item.match(/^s(\d+)e/)?.[1]))))
  const fits = (offer: Offer) => !offer.seasons.length || offer.seasons.some((season) => lacking.has(season))
  const aside = $derived(only && !wide ? (offers ?? []).filter((offer) => offer.batch && !fits(offer)).length : 0)
  const listed = $derived(
    (offers ?? [])
      .filter((offer) => all || !offer.owned)
      .filter((offer) => !only || (offer.batch ? wide || fits(offer) : missing.includes(offer.item ?? '')))
      .sort((a, b) => Number(same(b)) - Number(same(a)) || (only ? Number(b.seasons.length > 0) - Number(a.seasons.length > 0) || (b.seeders ?? 0) - (a.seeders ?? 0) : 0) || (b.published ?? 0) - (a.published ?? 0)),
  )
  const shown = $derived(listed.filter((offer) => passes(offer, wish)))
  const version = (offer: Offer) => edition(offer.edition, offer.height)
  /** One release for each missing item, from the group the library has, and of
      one version as far as that goes. */
  const fill = $derived.by(() => {
    const best = new Map<string, Offer>()
    const open = (offers ?? []).filter((offer) => offer.item && !offer.owned && same(offer) && passes(offer, wish) && (!only || missing.includes(offer.item)) && !got.includes(offer.source))
    const counts = new Map<string, Set<string>>()
    for (const offer of open) counts.set(version(offer), (counts.get(version(offer)) ?? new Set()).add(offer.item!))
    const rank = (offer: Offer) => [counts.get(version(offer))!.size, offer.height ?? 0]
    for (const offer of open) {
      const now = best.get(offer.item!)
      const [count, height] = rank(offer)
      const [had, before] = now ? rank(now) : [-1, 0]
      if (count > had || (count === had && height > before)) best.set(offer.item!, offer)
    }
    return best
  })
  const grab = async (offer: Offer) => {
    const count = await post<number>('/grab', { series_id: series, source: offer.source, title: offer.title, item: offer.item })
    got = [...got, offer.source]
    return count
  }
  /** A release of several is looked into first. */
  let opened = $state<string>()
  const one = (offer: Offer) => task.run(async () => {
    const count = await grab(offer)
    await taken()
    return `${count} ${count === 1 ? 'file is' : 'files are'} in the queue.`
  })
  const every = () => task.run(async () => {
    const list = [...fill.values()]
    let count = 0
    try {
      for (const offer of list) count += await grab(offer)
    } finally {
      await taken()
    }
    return `${count} ${count === 1 ? 'file is' : 'files are'} in the queue.`
  })
</script>

<form class="row" onsubmit={(event) => { event.preventDefault(); search() }}>
  <input type="search" bind:value={words} aria-label="Other words to search for" placeholder="Other words, if its names find nothing" />
  <button disabled={task.busy}>{task.busy ? 'Working…' : missing.length && !words ? 'Find what is missing' : 'Find releases'}</button>
</form>
<Say {task} />
{#if offers}
  {#if fill.size}
    <p><button class="main" disabled={task.busy} onclick={every}>Get {fill.size} from {group}</button> <span class="soft small">{ranges([...fill.keys()].sort((a, b) => a.localeCompare(b, 'en', { numeric: true })))}</span></p>
  {/if}
  {#if !only}<label class="tick small"><input type="checkbox" bind:checked={all} /><span>Show what the library has too</span></label>{/if}
  {#if listed.length > 5}<Sieve ways={listed} bind:wish />{/if}
  <ul class="list">
    {#each shown.slice(0, 60) as offer (offer.source)}
      <li class="row spread">
        <span class="grow">
          <strong>{offer.item ? item(offer.item) : offer.batch ? 'Several' : 'Unknown'}</strong>
          <span class={same(offer) ? 'good' : ''}>{offer.group ?? ''}</span>
          <span class="soft small">{[version(offer), bytes(offer.size), offer.seeders != null && plural(offer.seeders, 'seeder'), offer.published && when(offer.published)].filter(Boolean).join(', ')}</span>
          <span class="soft small name block">{offer.title}</span>
        </span>
        {#if got.includes(offer.source)}<span class="good small">In the queue</span>
        {:else if offer.owned}<span class="soft small">In the library</span>
        {:else if offer.batch}<button onclick={() => (opened = opened === offer.source ? undefined : offer.source)}>{opened === offer.source ? 'Close' : 'Choose files'}</button>
        {:else}<button disabled={task.busy} onclick={() => one(offer)}>Get</button>{/if}
        {#if opened === offer.source}
          <div class="inside"><TakeForm {series} release={offer} taken={async () => { got = [...got, offer.source]; opened = undefined; await taken() }} /></div>
        {/if}
      </li>
    {:else}<li class="soft">{listed.length ? 'Nothing here is of that kind.' : offers.length && !only ? 'The library has all of it.' : 'Nothing was found. Try other words.'}</li>{/each}
  </ul>
  {#if aside}<p class="small"><button class="link" onclick={() => (wide = true)}>Show {aside} {aside === 1 ? 'release' : 'releases'} that {aside === 1 ? 'says it is' : 'say they are'} of another season</button> <span class="soft">Groups do not always count seasons like AniList.</span></p>{/if}
{/if}
<details>
  <summary>Use your own link or .torrent file</summary>
  <TakeForm {series} {taken} />
</details>

<style>
  form input { flex: 1 1 14rem; width: auto; }
  .block { display: block; }
  .inside { flex-basis: 100%; }
  details { margin-top: 0.8rem; }
  summary { margin-bottom: 0.5rem; }
</style>
