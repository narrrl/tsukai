<script lang="ts">
  import { get } from '../lib/api'
  import { recall } from '../lib/cache'
  import type { Found, Kind, Tile } from '../lib/types'
  import Ghosts from './Ghosts.svelte'

  type Slot = Found & { at: number; episode: number }

  /** The next seven days: the library's own at a glance, and all of one day. */
  const starts = Array.from({ length: 8 }, (_, ahead) => {
    const day = new Date()
    day.setHours(0, 0, 0, 0)
    day.setDate(day.getDate() + ahead)
    return day
  })
  const days = starts.slice(0, 7)
  let picked = $state(0)
  let own = $state<{ title: string; at: number; number: number; href: string; saved: boolean }[]>([])
  let slots = $state<Slot[]>()
  let mine = $state(false)
  let error = $state('')

  void Promise.all([get<Tile[]>('/series'), get<(Found & { kind: Kind })[]>('/saved')])
    .then(([tiles, saved]) => {
      own = [
        ...tiles.filter((one) => one.next).map((one) => ({ title: one.title, at: one.next![1], number: one.next![0], href: `/series/${one.id}`, saved: false })),
        ...saved.filter((one) => one.kind === 'anime' && one.meta.next && !one.series).map((one) => ({ title: one.title, at: one.meta.next![1], number: one.meta.next![0], href: `/title/anime/${one.meta.anilist_id}`, saved: true })),
      ].sort((a, b) => a.at - b.at)
    })
    .catch(() => {})

  $effect(() => {
    const at = picked
    slots = undefined
    error = ''
    recall<Slot[]>(`/airing?from=${starts[at].getTime() / 1000}&to=${starts[at + 1].getTime() / 1000}`, 60)
      .then((found) => { if (at === picked) slots = found })
      .catch((reason) => { if (at === picked) error = reason instanceof Error ? reason.message : String(reason) })
  })
  const within = (at: number, day: number) => at * 1000 >= starts[day].getTime() && at * 1000 < starts[day + 1].getTime()
  const time = (at: number) => new Date(at * 1000).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' })
  const name = (at: number) => (at === 0 ? 'Today' : at === 1 ? 'Tomorrow' : days[at].toLocaleDateString('en', { weekday: 'long' }))
  const shown = $derived((slots ?? []).filter((one) => !mine || one.series || one.saved))
</script>

<div class="week" role="group" aria-label="Day">
  {#each days as day, at (at)}
    {const there = $derived(own.filter((one) => within(one.at, at)))}
    <button aria-pressed={picked === at} onclick={() => (picked = at)}>
      <strong>{name(at)}</strong>
      <span class="soft small">{day.toLocaleDateString('en', { day: 'numeric', month: 'short' })}</span>
      <span class="own">{#each there.slice(0, 4) as one (one.href)}<span class={{ one: true, saved: one.saved }}>{one.title}</span>{/each}{#if there.length > 4}<span class="soft">{there.length - 4} more</span>{/if}</span>
      {#if there.length}<span class="count" aria-label="{there.length} of yours">{there.length}</span>{/if}
    </button>
  {/each}
</div>
<div class="row spread day">
  <h2>{name(picked)}</h2>
  <label class="tick small"><input type="checkbox" bind:checked={mine} /><span>Only what I have or saved</span></label>
</div>
{#if error}<p class="bad">{error}</p>
{:else if !slots}<Ghosts shape="rows" count={8} />
{:else}
  <ul class="list">
    {#each shown as one}
      <li>
        <a class={{ slot: true, mine: one.series || one.saved }} href={one.series ? `/series/${one.series}` : `/title/anime/${one.meta.anilist_id}`}>
          <time class={{ soft: one.at * 1000 < Date.now() }}>{time(one.at)}</time>
          {#if one.meta.cover}<img class="thumb" src={one.meta.cover} alt="" loading="lazy" />{:else}<span class="thumb"></span>{/if}
          <span class="grow"><strong class="name">{one.title}</strong><br /><span class="soft small">Episode {one.episode}{one.meta.count ? ` of ${one.meta.count}` : ''}{one.score ? `, ${one.score}%` : ''}</span></span>
          {#if one.series}<span class="good small">In your library</span>{:else if one.saved}<span class="small">Saved</span>{/if}
        </a>
      </li>
    {:else}<li class="soft">{mine ? 'Nothing of yours on this day.' : 'Nothing airs on this day.'}</li>{/each}
  </ul>
{/if}

<style>
  .week { display: grid; grid-template-columns: repeat(7, 1fr); gap: 0.5rem; }
  .week button { position: relative; display: grid; align-content: start; gap: 0.1rem; text-align: left; min-height: 9rem; min-width: 0; padding: 0.6rem; }
  .week button[aria-pressed='true'] { border-color: var(--accent); box-shadow: inset 0 0 0 1px var(--accent); }
  .own { display: grid; gap: 0.2rem; margin-top: 0.4rem; font-size: 0.8rem; line-height: 1.3; }
  .one { padding-left: 0.4rem; border-left: 3px solid var(--good); display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; overflow-wrap: anywhere; }
  .one.saved { border-color: var(--line); }
  .count { display: none; }
  .slot { display: flex; gap: 0.8rem; align-items: center; color: inherit; text-decoration: none; }
  .slot:hover strong { text-decoration: underline; }
  .slot.mine { box-shadow: -0.7rem 0 0 -0.45rem var(--good); }
  time { width: 3.2rem; }
  .tick > span { font-size: inherit; }
  .day { margin: 1.4rem 0 0.4rem; }
  .day h2 { margin: 0; }
  @media (max-width: 48rem) {
    .week { grid-template-columns: none; grid-auto-flow: column; grid-auto-columns: minmax(6rem, 1fr); overflow-x: auto; margin: 0 -1.2rem; padding: 0.1rem 1.2rem; scrollbar-width: none; }
    .week button { min-height: 0; }
    .own { display: none; }
    .count { display: block; position: absolute; top: 0.5rem; right: 0.6rem; min-width: 1.3rem; text-align: center; font-size: 0.75rem; font-weight: 600; border-radius: 1rem; background: var(--good); color: var(--paper); }
  }
</style>
