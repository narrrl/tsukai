<script lang="ts">
  import { get, picture, post } from '../lib/api'
  import { bytes, item, plural, ranges, when } from '../lib/format'
  import { live, Task } from '../lib/task.svelte'
  import type { Review, Suggestion } from '../lib/types'
  import Say from '../parts/Say.svelte'

  let review = $state<Review>()
  let left = $state<number[]>([])
  let gaps = $state(true)
  let followed = $state(false)
  let done = $state(0)
  live(async () => {
    review = await get<Review>('/review')
  }, 2)

  const task = new Task()
  const chosen = $derived((review?.found ?? []).filter((one) => !left.includes(one.series)))
  /** What following one of them brings now. */
  const wanted = (one: Suggestion) => [...one.new, ...(gaps ? one.gaps : [])]
  const files = $derived(chosen.flatMap((one) => wanted(one).map((own) => one.sizes[own])))
  /** `, 4.2 GB`, or what is known of it. */
  function size(all: (number | undefined)[]): string {
    const known = all.filter((own) => own !== undefined)
    if (!known.length) return ''
    return `, ${known.length < all.length ? 'at least ' : ''}${bytes(known.reduce((sum, own) => sum + own, 0))}`
  }
  const start = () => task.run(async () => {
    left = []
    review = await post<Review>('/review')
  })
  const follow = () => task.run(async () => {
    const answer = await post<{ followed: number }>('/follow-all', { series: chosen.map((one) => one.series), gaps })
    review = await get<Review>('/review')
    followed = true
    done = answer.followed
    return `${plural(answer.followed, 'series', 'series')} followed.`
  })
  const toggle = (id: number) => (left = left.includes(id) ? left.filter((one) => one !== id) : [...left, id])
</script>

<h1>Follow your library</h1>
<p>Tsukai looks up every series you do not follow yet, with the group its files come from, and shows which ones go on.</p>
{#if review}
  {#if review.running}
    <progress value={review.done} max={review.total || 1} aria-label="Checked"></progress>
    <p class="soft small">{review.total ? `${review.done} of ${review.total} series checked` : 'Starting…'}</p>
  {:else}
    <div class="row">
      <button class={{ main: !review.at }} disabled={task.busy} onclick={start}>{review.at ? 'Check again' : 'Check my library'}</button>
      {#if review.at}<span class="soft small">Checked {when(review.at)}</span>{/if}
    </div>
    {#if review.error}<p class="bad">Stopped early: {review.error}</p>{/if}
  {/if}
  <Say {task} />
  {#if followed}<p class="card row spread"><span>{plural(done, 'series', 'series')} followed. What is new comes by itself from now on.</span><a class="button" href="/queue">Open the queue</a></p>{/if}

  {#if review.found.length}
    <ul class="list found">
      {#each review.found as one (one.series)}
        <li>
          <label class="row">
            <input type="checkbox" checked={!left.includes(one.series)} onchange={() => toggle(one.series)} />
            {#if one.cover}<img class="thumb" src={picture(one.series)} alt="" loading="lazy" />{:else}<span class="thumb"></span>{/if}
            <span class="grow">
              <strong>{one.title}</strong> <span class="soft small">{one.group}{one.last ? `, you have up to ${item(one.last)}` : ''}</span><br />
              {#if one.new.length}<span class="good">New: {ranges(one.new)}</span>{:else}<span class="soft">{one.airing ? 'Up to date, still running' : 'Nothing newer'}</span>{/if}
              {#if one.gaps.length}<span class="warn">Missing: {ranges(one.gaps)}</span>{/if}
              {#if wanted(one).length}<span class="soft small">{plural(wanted(one).length, 'file')}{size(wanted(one).map((own) => one.sizes[own]))}</span>{/if}
            </span>
          </label>
        </li>
      {/each}
    </ul>
    <div class="bar card row spread">
      <label class="tick"><input type="checkbox" bind:checked={gaps} /><span>Fetch what is missing in between too</span></label>
      <button class="main" disabled={task.busy || !chosen.length} onclick={follow}>Follow {chosen.length}{files.length ? `, get ${plural(files.length, 'file')}${size(files)}` : ''}</button>
    </div>
  {:else if review.at && !review.running && !review.error && !followed}
    <p>Nothing to follow: every series is followed already, is over, or its group has nothing new.</p>
  {/if}
{/if}

<style>
  .found { margin-top: 1.2rem; }
  .found label { flex-wrap: nowrap; cursor: pointer; }
  .found .grow { font-size: 1rem; color: var(--ink); margin: 0; }
  .found .thumb { margin: 0; }
</style>
