<script lang="ts">
  import { get, post } from '../lib/api'
  import { bytes, plural } from '../lib/format'
  import { Task } from '../lib/task.svelte'
  import type { Gap, Offer } from '../lib/types'
  import Say from './Say.svelte'

  /** Openings and endings that episodes of a series are played with and lack. */
  let { series, gaps, group, changed }: { series: number; gaps: Gap[]; group: string | null; changed: () => Promise<void> } = $props()

  /** How many files a move brings to where they belong. */
  const apart = $derived(gaps.reduce((sum, gap) => sum + gap.near.length + gap.strays.length, 0))
  const gone = $derived(gaps.reduce((sum, gap) => sum + gap.gone, 0))
  const shared = $derived(gaps.reduce((sum, gap) => sum + gap.shared, 0))
  const origins = $derived(gaps.flatMap((gap) => gap.origins).filter((one, at, all) => all.findIndex((own) => own.source === one.source) === at))
  const files = (count: number) => `${count} ${count === 1 ? 'file' : 'files'}`

  const task = new Task()
  let offers = $state<Offer[]>()
  let words = $state('')
  let pasted = $state('')
  let got = $state<string[]>([])
  const same = (offer: Offer) => !!group && offer.group?.toLowerCase() === group.toLowerCase()
  const shown = $derived((offers ?? []).filter((offer) => offer.batch).sort((a, b) => Number(same(b)) - Number(same(a)) || (b.seeders ?? 0) - (a.seeders ?? 0)))

  const bring = () => task.run(async () => {
    try {
      const count = await post<number>(`/series/${series}/openings/bring`)
      return `${files(count)} moved.`
    } finally {
      await changed()
    }
  })
  const fetch = (source: string, title: string) => task.run(async () => {
    const count = await post<number>(`/series/${series}/openings`, { source, title })
    got = [...got, source]
    pasted = ''
    await changed()
    return `${files(count)} in the queue. The ones that fit are put beside the episodes.`
  })
  const search = () => task.run(async () => {
    offers = await get<Offer[]>(`/series/${series}/offers?query=${encodeURIComponent(words.trim())}`)
  })
</script>

<section class="card">
  <h2>Openings and endings are missing</h2>
  <p>These episodes are played with openings or endings from files of their own. Without them, the player leaves those parts out.</p>
  <ul class="list">
    {#each gaps as gap (gap.folder)}
      <li>
        <strong>{gap.folder || 'Series folder'}</strong>: {gap.episodes} {gap.episodes === 1 ? 'episode' : 'episodes'}
        {#each gap.near as file (file.uid)}<span class="soft small name block">{file.name} lies in {[file.series, file.folder].filter(Boolean).join(', ')}</span>{/each}
        {#each gap.strays as file (file.uid)}<span class="soft small name block">{file.name} has its openings and endings in {file.to || 'the series folder'}</span>{/each}
      </li>
    {/each}
  </ul>
  {#if apart}<p><button class="main" disabled={task.busy} onclick={bring}>Move {files(apart)}, so that they lie together</button></p>{/if}
  {#if gone || shared}
    {#if gone}<p>{files(gone)} {gone === 1 ? 'is' : 'are'} not in your library.</p>{/if}
    {#if shared}<p>{files(shared)} {shared === 1 ? 'lies' : 'lie'} in another folder, where other episodes need {shared === 1 ? 'it' : 'them'}. These episodes need a copy.</p>{/if}
    <p>Take what is missing from the release your episodes came from: others do not fit.</p>
    {#each origins as one (one.source)}
      <p class="row spread">
        <span class="name grow">{one.title}</span>
        {#if got.includes(one.source)}<span class="good small">In the queue</span>{:else}<button class="main" disabled={task.busy} onclick={() => fetch(one.source, one.title)}>Get from this one</button>{/if}
      </p>
    {/each}
    <form class="row" onsubmit={(event) => { event.preventDefault(); search() }}>
      <input type="search" bind:value={words} aria-label="Other words to search for" placeholder="Other words, if its names find nothing" />
      <button disabled={task.busy}>{task.busy ? 'Working…' : 'Find releases'}</button>
    </form>
    {#if offers}
      <ul class="list">
        {#each shown.slice(0, 30) as offer (offer.source)}
          <li class="row spread">
            <span class="grow">
              <span class={same(offer) ? 'good' : ''}>{offer.group ?? ''}</span>
              <span class="soft small">{[bytes(offer.size), offer.seeders != null && plural(offer.seeders, 'seeder')].filter(Boolean).join(', ')}</span>
              <span class="soft small name block">{offer.title}</span>
            </span>
            {#if got.includes(offer.source)}<span class="good small">In the queue</span>{:else}<button disabled={task.busy} onclick={() => fetch(offer.source, offer.title)}>Get its openings</button>{/if}
          </li>
        {:else}<li class="soft">No release of several episodes was found. Try other words.</li>{/each}
      </ul>
    {/if}
    <form class="row" onsubmit={(event) => { event.preventDefault(); fetch(pasted.trim(), '') }}>
      <input bind:value={pasted} aria-label="Magnet link, or address of a torrent" placeholder="Or a magnet link, or address of a torrent" required />
      <button disabled={task.busy}>Get its openings</button>
    </form>
  {/if}
  <Say {task} />
</section>

<style>
  form { margin-top: 0.6rem; }
  form input { flex: 1 1 14rem; width: auto; }
  .block { display: block; }
</style>
