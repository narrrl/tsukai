<script lang="ts">
  import { untrack } from 'svelte'
  import { get, post } from '../lib/api'
  import { bytes, codecs, item, mediums, plural, ranges, sounds, when } from '../lib/format'
  import { lines, words } from '../lib/rule'
  import { Task } from '../lib/task.svelte'
  import type { Group, Rule, Verdict } from '../lib/types'
  import Say from './Say.svelte'
  import SeedingForm from './SeedingForm.svelte'

  let { start, series, action, bound = false, save }: {
    start: Rule
    series: number
    action: string
    /** The series has volumes and no chapter beside them. */
    bound?: boolean
    save: (rule: Rule) => Promise<void>
  } = $props()

  // A copy: closing the form without saving changes nothing.
  // svelte-ignore state_referenced_locally
  let rule = $state<Rule>($state.snapshot(start))
  let verdicts = $state<Verdict[]>()
  let all = $state(false)
  const preview = new Task()
  const saving = new Task()

  let groups = $state<Group[]>([])
  untrack(() => void suggest())
  async function suggest() {
    if (groups.length || !rule.titles.length) return
    for (const title of rule.titles.slice(0, 3)) {
      groups = await get<Group[]>(`/groups?kind=${rule.kind}&query=${encodeURIComponent(title)}`).catch(() => [])
      if (groups.length) return
    }
  }
  /** The search of a feed usually names the group, so it has to change along. */
  function regroup(next: string | null) {
    const encode = (text: string) => encodeURIComponent(text).replace(/%20/g, '+')
    const before = rule.group
    rule.group = next
    // Another group may not have the version of the one before.
    rule.edition = { medium: null, audio: null, codec: null }
    const heights = groups.find((one) => one.name.toLowerCase() === next?.toLowerCase())?.versions.map((one) => one.height).filter((one) => one != null).sort((a, b) => a - b) ?? []
    if (rule.height && !heights.includes(rule.height)) rule.height = heights.at(-1) ?? null
    if (before) rule.feeds = rule.feeds.map((feed) => feed.replace(`+${encode(before)}`, next ? `+${encode(next)}` : ''))
    else if (next) verdicts = undefined
  }

  /** Nobody can tell which chapters the volumes hold, so somebody has to say where to go on. */
  // svelte-ignore state_referenced_locally
  const asks = $derived(rule.kind === 'manga' && rule.unit === 'chapters' && (bound || start.unit === 'volumes'))
  const number = (text: string) => (text.trim() === '' ? null : Number(text))
  const taken = $derived((verdicts ?? []).filter((one) => !one.refused && !one.owned))
  const size = $derived(taken.reduce((sum, one) => sum + (one.size ?? 0), 0))
  const others = $derived(groups.filter((one) => one.name.toLowerCase() !== rule.group?.toLowerCase()).slice(0, 8))
  const shown = $derived(all ? (verdicts ?? []) : taken)

  /** Look again a moment after the last change, so the answer is always there. */
  $effect(() => {
    const now = $state.snapshot(rule)
    if (!now.feeds.length || !now.titles.length) return
    let timer = 0
    const again = () => {
      if (untrack(() => preview.busy)) timer = setTimeout(again, 300)
      else look()
    }
    timer = setTimeout(again, 500)
    return () => clearTimeout(timer)
  })
  /** Why nothing fits, when that is not because the library has it all. */
  const mismatch = $derived.by(() => {
    // Older ones being passed over is how an up-to-date series looks.
    if (!verdicts || verdicts.some((one) => !one.refused || one.refused === 'before the first one wanted')) return ''
    if (!verdicts.length) return 'The feeds show no release. Check the names and feeds under details.'
    const counts = new Map<string, number>()
    for (const { refused } of verdicts) counts.set(refused!, (counts.get(refused!) ?? 0) + 1)
    const reasons = [...counts].sort((a, b) => b[1] - a[1]).map(([why, count]) => `${why} (${count})`)
    return `No release fits: ${reasons.join(', ')}.`
  })
  const look = () =>
    preview.run(async () => {
      verdicts = await post<Verdict[]>('/preview', { series_id: series, rule })
    })
</script>

<form onsubmit={(event) => { event.preventDefault(); saving.run(() => save($state.snapshot(rule))) }}>
  <div class="fields">
    <label>
      <span>Group</span>
      <input value={rule.group ?? ''} list="groups" onfocus={suggest} onchange={(event) => regroup(event.currentTarget.value.trim() || null)} placeholder="Any group" />
      <datalist id="groups">{#each groups as one (one.name)}<option value={one.name}>{ranges(one.items)}</option>{/each}</datalist>
    </label>
    {#if rule.kind === 'anime'}
      <label>
        <span>Resolution</span>
        <select value={rule.height ?? ''} onchange={(event) => (rule.height = number(event.currentTarget.value))}>
          <option value="">Any</option>
          {#each [480, 720, 1080, 2160] as height (height)}<option value={height}>{height}p</option>{/each}
        </select>
      </label>
      <label>
        <span>Source</span>
        <select bind:value={rule.edition.medium}>
          <option value={null}>Any</option>
          {#each Object.entries(mediums) as [value, text] (value)}<option {value}>{text}</option>{/each}
        </select>
      </label>
      <label>
        <span>Sound</span>
        <select bind:value={rule.edition.audio}>
          <option value={null}>Any</option>
          {#each Object.entries(sounds) as [value, text] (value)}<option {value}>{text}</option>{/each}
        </select>
      </label>
      <label><span>Season</span><input type="number" min="0" value={rule.season ?? ''} oninput={(event) => (rule.season = number(event.currentTarget.value))} placeholder="Numbered straight through" /></label>
    {:else}
      <label>
        <span>Follow by</span>
        <select bind:value={rule.unit} onchange={() => (rule.from = null)}><option value="chapters">Chapter</option><option value="volumes">Volume</option></select>
      </label>
      {#if rule.unit === 'chapters'}
        <label>
          <span>When a volume covers chapters</span>
          <select bind:value={rule.volumes}>
            <option value="ask">Ask me</option>
            <option value="replace">Replace the chapters</option>
            <option value="keep_both">Keep both</option>
            <option value="ignore">Ignore the volume</option>
          </select>
        </label>
      {/if}
    {/if}
    <label><span>First {rule.kind === 'anime' ? 'episode' : rule.unit === 'volumes' ? 'volume' : 'chapter'} to take</span><input type="number" min="0" required={asks} value={rule.from ?? ''} oninput={(event) => (rule.from = number(event.currentTarget.value))} placeholder={asks ? 'After your last volume' : 'Everything missing'} /></label>
    {#if others.length}
      <div class="wide">
        <span class="soft small">Others that release it</span>
        <div class="choices">{#each others as one (one.name)}<button type="button" title={one.items.length ? ranges(one.items) : undefined} onclick={() => regroup(one.name)}>{one.name} <span class="soft small">{one.items.length || plural(one.batches.length, 'batch', 'batches')}</span></button>{/each}</div>
      </div>
    {/if}
    {#if rule.also?.length}<p class="soft small wide">Also taken, because it was missing: {rule.also.join(', ')}. <button type="button" class="link" onclick={() => (rule.also = [])}>Leave it out</button></p>{/if}
    {#if asks}<p class="soft small wide">You have volumes. Enter the first chapter that is in none of them, as this group numbers its chapters, or it comes twice.</p>{/if}
  </div>
  <details>
    <summary>Names, feeds and details</summary>
    <div class="fields">
    <label class="wide">
      <span>Feeds, one address a line</span>
      <textarea rows="2" value={rule.feeds.join('\n')} onchange={(event) => (rule.feeds = lines(event.currentTarget.value))}></textarea>
    </label>
    <label class="wide">
      <span>Names it is released under, one a line</span>
      <textarea rows="3" value={rule.titles.join('\n')} onchange={(event) => (rule.titles = lines(event.currentTarget.value))}></textarea>
    </label>
      <label><span>Required words, with commas between</span><input value={rule.required.join(', ')} onchange={(event) => (rule.required = words(event.currentTarget.value))} /></label>
      <label><span>Excluded words, with commas between</span><input value={rule.excluded.join(', ')} onchange={(event) => (rule.excluded = words(event.currentTarget.value))} /></label>
      {#if rule.kind === 'anime'}
        <label>
          <span>Codec</span>
          <select bind:value={rule.edition.codec}>
            <option value={null}>Any</option>
            {#each Object.entries(codecs) as [value, text] (value)}<option {value}>{text}</option>{/each}
          </select>
        </label>
        <label><span>Episodes before this season, when the group counts on</span><input type="number" min="0" value={rule.offset ?? ''} oninput={(event) => (rule.offset = number(event.currentTarget.value))} /></label>
      {/if}
      <label><span>Packs of many series, by words in their title</span><input value={rule.packs.join(', ')} onchange={(event) => (rule.packs = words(event.currentTarget.value))} /></label>
      <label><span>File name, if not the release’s own</span><input value={rule.rename ?? ''} oninput={(event) => (rule.rename = event.currentTarget.value.trim() || null)} placeholder={'{series} - S{season}E{number} [{group}]'} /></label>
      <SeedingForm bind:value={rule.seeding} inherit />
      <label class="tick"><input type="checkbox" bind:checked={rule.corrections} /><span>Take corrected releases (v2)</span></label>
    </div>
  </details>
  <div class="row">
    <button type="button" class="last" disabled={preview.busy || !rule.feeds.length} onclick={look}>{preview.busy ? 'Looking…' : 'Look again'}</button>
    <button class="main" disabled={saving.busy}>{action}</button>
    <Say task={preview} /><Say task={saving} />
  </div>
</form>

{#if verdicts}
  <div class="row spread">
    <p class={mismatch ? 'warn' : ''}><strong>{mismatch ? mismatch : taken.length ? `${plural(taken.length, 'release')} would be taken now${size ? `, up to ${bytes(size)}` : ''}` : 'Nothing new right now. The next release will be taken'}</strong>{taken.some((one) => one.look) ? ', some after a look at their files' : ''}{mismatch ? '' : '.'}</p>
    <label class="tick"><input type="checkbox" bind:checked={all} /><span>Show the others</span></label>
  </div>
  <div class="scroll">
    <table>
      <tbody>
        {#each shown as one (one.source)}
          <tr>
            <td class="name">{one.title}</td>
            <td class={one.refused || one.owned ? 'soft' : 'good'}>{one.refused ?? (one.owned ? 'in the library' : one.look ? 'looks inside' : item(one.item))}</td>
            <td class="soft small">{bytes(one.size)}</td>
            <td class="soft small">{one.published ? when(one.published) : ''}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
{/if}

<style>
  details { margin: 1rem 0; }
  summary { margin-bottom: 0.6rem; }
  .last { order: 2; }
</style>
