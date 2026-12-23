<script lang="ts">
  import { item, onDay } from '../lib/format'
  import type { Job, Story, StoryPart } from '../lib/types'
  import Choices from './Choices.svelte'

  /** Every episode of a show, season by season, and where it is. */
  let { story, jobs, series, entry }: { story: Story; jobs: Job[]; series: number; entry?: number | null } = $props()

  const seasons = $derived(story.parts.filter((part) => part.role === 'season'))
  /** The season of this folder, and the last one that has something else. */
  const last = $derived([...seasons].reverse())
  const first = $derived(last.find((part) => part.series === series) ?? last.find((part) => part.id === entry) ?? last.find((part) => Object.keys(part.held).length > 0) ?? seasons[0])
  let picked = $state<number>()
  const part = $derived(seasons.find((one) => one.id === picked) ?? first)
  const name = (one: StoryPart) => {
    const line = seasons.filter((other) => other.line === one.line)
    const other = one.line === seasons[0].line ? '' : `${line[0].title}, `
    const split = line.some((other) => other !== one && other.season === one.season)
    return `${other}Season ${one.season ?? 1}${split && one.before ? `, from E${one.before + 1}` : ''}`
  }
  const coming = $derived(new Set(jobs.filter((job) => !['cleaned', 'cancelled'].includes(job.state)).flatMap((job) => job.files.filter((file) => file.state !== 'filed').map((file) => file.item))))
  const cells = $derived.by(() => {
    const held = Object.keys(part.held).map(Number)
    const next = part.next?.[0] ?? 0
    const last = Math.max(part.count ?? 0, next, ...held, ...part.missing)
    const missing = new Set(part.missing)
    return Array.from({ length: last }, (_, index) => {
      const number = index + 1
      const own = part.held[number]
      const state = own?.length ? 'here' : coming.has(part.numbers[number] ?? '') ? 'coming' : missing.has(number) ? 'missing' : 'later'
      const file = own?.length ? story.files[own[0]] : undefined
      const about = state === 'here' ? ['here', file?.group, file?.height && `${file.height}p`].filter(Boolean).join(', ')
        : state === 'coming' ? 'on its way' : state === 'missing' ? 'missing' : number === next ? `airs ${onDay(part.next![1]).replace(/^To/, 'to')}` : 'not out yet'
      return { number, state, text: `${item(part.numbers[number]) || `Episode ${number}`}: ${about}` }
    })
  })
  const count = (state: string) => cells.filter((one) => one.state === state).length
  const legend = $derived(([['here', 'here'], ['coming', 'on the way'], ['missing', 'missing'], ['later', 'not out yet']] as const).map(([state, text]) => [state, text, count(state)] as const).filter(([, , many]) => many))
  let shown = $state<number>()
  $effect(() => {
    void part.id
    shown = undefined
  })
</script>

{#if seasons.length > 1}<div class="tabs"><Choices label="Season" bind:value={() => part.id, (next) => (picked = next)} options={seasons.map((one) => [one.id, name(one)])} /></div>{/if}
{#if part}
  <p class="soft small name">{part.title}{part.year ? `, ${part.year}` : ''}</p>
  {#if !cells.length}<p class="soft">{part.status === 'NOT_YET_RELEASED' ? 'Not out yet.' : 'AniList does not say how many episodes there are.'}</p>{/if}
  <div class="cells">
    {#each cells as one (one.number)}<button class={one.state} title={one.text} aria-label={one.text} aria-pressed={shown === one.number} onclick={() => (shown = shown === one.number ? undefined : one.number)}>{one.number}</button>{/each}
  </div>
  <p class="row small legend">
    {#if shown}<strong>{cells[shown - 1]?.text}</strong>{:else}{#each legend as [state, text, many] (state)}<span><span class="key {state}"></span>{many} {text}</span>{/each}{/if}
  </p>
{/if}

<style>
  .tabs { margin-bottom: 0.7rem; }
  .cells { display: grid; grid-template-columns: repeat(auto-fill, minmax(2.5rem, 1fr)); gap: 0.35rem; max-height: 17rem; overflow-y: auto; padding: 2px; }
  .cells button { padding: 0.35rem 0; text-align: center; font-size: 0.9rem; border-radius: 6px; }
  .here { background: color-mix(in srgb, var(--good) 24%, var(--card)); border-color: color-mix(in srgb, var(--good) 45%, var(--card)); }
  .coming { background: color-mix(in srgb, var(--good) 8%, var(--card)); border: 1px dashed var(--good); }
  .missing { background: color-mix(in srgb, var(--warn) 20%, var(--card)); border-color: var(--warn); font-weight: 600; }
  .later { color: var(--soft); background: none; }
  .cells button[aria-pressed='true'] { outline: 2px solid var(--accent); outline-offset: 0; }
  .legend { min-height: 1.6rem; gap: 0.3rem 1rem; }
  .key { display: inline-block; width: 0.8rem; height: 0.8rem; margin-right: 0.35rem; border: 1px solid var(--line); border-radius: 3px; vertical-align: -0.05rem; }
  .key.here, .key.coming { border-color: var(--good); }
  .key.missing { border-color: var(--warn); }
</style>
