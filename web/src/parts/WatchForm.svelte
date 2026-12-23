<script lang="ts">
  import { untrack } from 'svelte'
  import { post } from '../lib/api'
  import { bytes, when } from '../lib/format'
  import { Task } from '../lib/task.svelte'
  import type { Errand, Judged, Site } from '../lib/types'
  import { dayOf, dayStart, emptyErrand, host } from '../lib/watch'
  import Choices from './Choices.svelte'
  import Say from './Say.svelte'
  import SeedingForm from './SeedingForm.svelte'

  /** What a watch looks for, with what it would find now. */
  let { start, action, save }: { start?: Errand; action: string; save: (rule: Errand) => Promise<void> } = $props()

  // svelte-ignore state_referenced_locally
  let rule = $state<Errand>(start ? $state.snapshot(start) : emptyErrand())
  let address = $state('')
  // svelte-ignore state_referenced_locally
  let excluded = $state(rule.excluded.join(', '))
  // svelte-ignore state_referenced_locally
  let which = $state<'new' | 'both' | 'past'>(!rule.new ? 'past' : rule.past ? 'both' : 'new')
  // svelte-ignore state_referenced_locally
  let range = $state<'days' | 'dates' | 'all'>(!rule.past ? 'days' : rule.past.from == null && rule.past.until == null ? 'all' : 'dates')
  let days = $state(30)
  // svelte-ignore state_referenced_locally
  let from = $state(dayOf(rule.past?.from))
  // svelte-ignore state_referenced_locally
  let until = $state(dayOf(rule.past?.until, -1))

  const past = $derived.by(() => {
    if (which === 'new') return null
    if (range === 'all') return { from: null, until: null }
    // From the beginning of a day, so that it is the same when it is edited.
    if (range === 'days') return { from: dayStart(dayOf(Date.now() / 1000), -(days || 0)), until: null }
    return { from: dayStart(from), until: dayStart(until, 1) }
  })
  const whole = $derived<Errand>({
    ...$state.snapshot(rule),
    excluded: excluded.split(',').map((word) => word.trim()).filter(Boolean),
    new: which !== 'past',
    past,
  })
  const stuck = $derived(rule.places.filter((place) => !place.pages))
  const vague = $derived(rule.places.some((place) => place.feed.includes('{query}')) && !rule.words.trim() && !rule.pattern?.trim() && !rule.uploader?.trim())

  const finding = new Task()
  const find = () => finding.run(async () => {
    const found = await post<{ place: Site; words: string; uploader: string | null; titles: string[] }>('/sites/find', { address })
    if (rule.places.some((place) => place.feed === found.place.feed)) throw new Error('This site is there already.')
    rule.places.push(found.place)
    rule.words ||= found.words
    rule.uploader ||= found.uploader
    address = ''
  })

  let judged = $state<Judged[]>()
  let trying = $state(false)
  let trouble = $state('')
  const fits = $derived((judged ?? []).filter((one) => !one.refused))
  /** What decides about an entry. The time and the seeding do not. */
  const asked = $derived(JSON.stringify({ ...whole, new: true, past: null, seeding: null }))
  $effect(() => {
    const rule = asked
    if (untrack(() => !whole.places.length || vague)) {
      judged = undefined
      trouble = ''
      return
    }
    let over = false
    // Not at each letter: the site is asked every time the words change.
    const timer = setTimeout(async () => {
      trying = true
      try {
        const found = await post<Judged[]>('/errands/preview', { rule: JSON.parse(rule) })
        if (!over) [judged, trouble] = [found, '']
      } catch (error) {
        if (!over) [judged, trouble] = [undefined, error instanceof Error ? error.message : String(error)]
      } finally {
        if (!over) trying = false
      }
    }, 900)
    return () => {
      over = true
      trying = false
      clearTimeout(timer)
    }
  })

  const task = new Task()
  const size = (text: string) => (Number(text) > 0 ? Math.round(Number(text) * 1e6) : null)
</script>

<form onsubmit={(event) => { event.preventDefault(); task.run(() => save(whole)) }}>
  {#each rule.places as place (place.feed)}
    <p class="row spread">
      <span class="name"><strong>{host(place.feed)}</strong> <span class="soft small">{place.pages ? 'earlier releases can be reached' : 'shows only its latest releases'}{place.feed.includes('{user}') ? ', knows its uploaders' : ''}</span></span>
      <button type="button" class="link small" onclick={() => (rule.places = rule.places.filter((one) => one !== place))}>Leave out</button>
    </p>
  {/each}
  <label>
    <span>{rule.places.length ? 'Another site, if one is not enough' : 'Address of a site, of a search there, or of a feed'}</span>
    <span class="row paste">
      <input bind:value={address} placeholder="example.org" onkeydown={(event) => { if (event.key === 'Enter') { event.preventDefault(); if (address.trim()) find() } }} />
      <button type="button" class={{ main: !rule.places.length }} disabled={finding.busy || !address.trim()} onclick={find}>{finding.busy ? 'Looking for its feed…' : 'Add site'}</button>
    </span>
  </label>
  <Say task={finding} />

  {#if rule.places.length}
    <div class="fields">
      <label><span>Words, which all have to be in the title</span><input bind:value={rule.words} /></label>
      <label><span>Uploader, or empty for anybody</span><input bind:value={() => rule.uploader ?? '', (text) => (rule.uploader = text || null)} /></label>
    </div>
    <details open={!!(rule.pattern || rule.excluded.length || rule.min_size || rule.max_size || rule.seeding)}>
      <summary class="small">Pattern, size and seeding</summary>
      <div class="fields">
        <label class="wide"><span>Regular expression that fits somewhere in the title, in capitals or not</span><input class="code" bind:value={() => rule.pattern ?? '', (text) => (rule.pattern = text || null)} placeholder="v\d+\.\d+" autocapitalize="off" spellcheck="false" /></label>
        <label class="wide"><span>Words that must not be in it, with commas between</span><input bind:value={excluded} /></label>
        <label><span>Smallest size, in MB</span><input type="number" min="0" step="any" value={rule.min_size == null ? '' : rule.min_size / 1e6} oninput={(event) => (rule.min_size = size(event.currentTarget.value))} /></label>
        <label><span>Largest size, in MB</span><input type="number" min="0" step="any" value={rule.max_size == null ? '' : rule.max_size / 1e6} oninput={(event) => (rule.max_size = size(event.currentTarget.value))} /></label>
        <SeedingForm bind:value={rule.seeding} inherit />
      </div>
    </details>

    <div class="block"><Choices label="Which releases" bind:value={which} options={[['new', 'From now on'], ['both', 'From now on and earlier'], ['past', 'Earlier only']]} /></div>
    {#if which !== 'new'}
      <div class="block"><Choices label="How far back" bind:value={range} options={[['days', 'The last days'], ['dates', 'Between two days'], ['all', 'Everything']]} /></div>
      {#if range === 'days'}<div class="fields"><label><span>Days back</span><input type="number" min="1" max="20000" required bind:value={days} /></label></div>
      {:else if range === 'dates'}
        <div class="fields">
          <label><span>From</span><input type="date" required={!until} max={until} bind:value={from} /></label>
          <label><span>Until, or empty for today</span><input type="date" min={from} bind:value={until} /></label>
        </div>
      {/if}
      <p class="small soft">Earlier releases are listed first. Nothing of them is downloaded until you choose.</p>
      {#if stuck.length}<p class="small warn">{stuck.map((place) => host(place.feed)).join(' and ')} can only be read as far back as {stuck.length === 1 ? 'its feed goes' : 'their feeds go'}.</p>{/if}
    {/if}

    {#if vague}<p class="soft">Say what to look for: words, a pattern or an uploader.</p>
    {:else if trouble}<p class="warn">{trouble}</p>
    {:else if judged}
      <p>{fits.length} of the {judged.length} latest {judged.length === 1 ? 'release fits' : 'releases fit'}{trying ? ', looking again…' : ''}</p>
      <ul class="list tried">
        {#each fits.slice(0, 50) as one}<li class="name">{one.title} <span class="soft small">{[one.size && bytes(one.size), one.published && when(one.published)].filter(Boolean).join(', ')}</span></li>{/each}
      </ul>
      {#if fits.length < judged.length}
        <details><summary class="small">What does not fit</summary>
          <ul class="list tried">{#each judged.filter((one) => one.refused).slice(0, 50) as one}<li class="name soft">{one.title} <span class="small">{one.refused}</span></li>{/each}</ul>
        </details>
      {/if}
    {:else if trying}<p class="soft">Looking what fits…</p>{/if}
    <div class="block"><button class="main" disabled={task.busy || vague}>{action}</button></div>
  {/if}
</form>
<Say {task} />

<style>
  .fields, .block { margin-top: 0.8rem; }
  details { margin-top: 0.8rem; }
  .paste input { flex: 1 1 14rem; width: auto; }
  .paste { margin: 0; }
  .code { font-family: ui-monospace, monospace; }
  .tried { max-height: 16rem; overflow-y: auto; }
</style>
