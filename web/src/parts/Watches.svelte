<script lang="ts">
  import { put, remove } from '../lib/api'
  import { when } from '../lib/format'
  import { Task } from '../lib/task.svelte'
  import type { Errand, Watch } from '../lib/types'
  import { date, host, span, wants } from '../lib/watch'
  import Finds from './Finds.svelte'
  import Say from './Say.svelte'
  import WatchForm from './WatchForm.svelte'

  /** Watches with how they are getting on. */
  let { watches, named = false, changed }: { watches: Watch[]; named?: boolean; changed: () => Promise<void> } = $props()

  let editing = $state<number>()
  let leaving = $state<number>()
  const task = new Task()
  const update = async (watch: Watch, rule: Errand, enabled: boolean) => {
    await put(`/errands/${watch.id}`, { rule, enabled })
    editing = undefined
    await changed()
  }
  const back = (watch: Watch) => watch.progress.trails.filter((one) => !one.catching_up)
  const reached = (watch: Watch) => Math.min(...back(watch).map((one) => one.reached ?? Infinity))
  const read = (watch: Watch) => back(watch).reduce((sum, one) => sum + one.entries, 0)
  /** Sites that ended more than a day before the time that was asked for. */
  const short = (watch: Watch) => back(watch).filter((one) => one.done && one.reached != null && (one.span.from == null ? false : one.reached > one.span.from + 86_400))
  const doing = (watch: Watch) => [
    watch.rule.places.map((place) => host(place.feed)).join(', '),
    watch.rule.new ? 'from now on' : '',
    watch.rule.past && `earlier: ${span(watch.rule.past)}`,
  ].filter(Boolean).join('; ')
  const lately = (watch: Watch) => [
    !watch.enabled && 'paused',
    watch.queued[0] && `${watch.queued[0]} taken`,
    watch.rule.new && (watch.found_at ? `last found something ${when(watch.found_at)}` : 'nothing new yet'),
    watch.read_at && `read ${when(watch.read_at)}`,
  ].filter(Boolean).join(', ')
</script>

{#each watches as watch (watch.id)}
  <section class="card">
    <div class="row spread">
      <span class="grow name">
        {#if named}<a href="/series/{watch.series_id}"><strong>{watch.title}</strong></a>: {/if}<strong>{wants(watch.rule)}</strong>
        <span class="soft small block">{doing(watch)}</span>
        <span class="soft small block">{lately(watch)}</span>
      </span>
      <span class="row">
        {#if leaving === watch.id}
          <span class="small">What it downloaded stays.</span>
          <button disabled={task.busy} onclick={() => task.run(async () => { await remove(`/errands/${watch.id}`); leaving = undefined; await changed() })}>Remove</button>
          <button onclick={() => (leaving = undefined)}>Keep</button>
        {:else}
          <button onclick={() => (editing = editing === watch.id ? undefined : watch.id)}>{editing === watch.id ? 'Close' : 'Edit'}</button>
          <button disabled={task.busy} onclick={() => task.run(() => update(watch, watch.rule, !watch.enabled))}>{watch.enabled ? 'Pause' : 'Resume'}</button>
          <button onclick={() => (leaving = watch.id)}>Remove…</button>
        {/if}
      </span>
    </div>
    {#if watch.trouble}<p class="warn small name">{watch.trouble}</p>{/if}
    {#if watch.looking_back && watch.enabled}
      <p class="small">Looking back: {read(watch)} releases read{Number.isFinite(reached(watch)) ? `, to ${date(reached(watch))}` : ''}, {watch.found[0]} fit so far</p>
    {/if}
    {#each short(watch) as one (one.feed)}
      <p class="warn small">{host(one.feed)} shows nothing from before {date(one.reached!)}. More words or an uploader make a shorter list, which goes further back.</p>
    {/each}
    {#if editing === watch.id}<WatchForm start={watch.rule} action="Save" save={(rule) => update(watch, rule, watch.enabled)} />
    {:else}<Finds {watch} {changed} />{/if}
  </section>
{/each}
<Say {task} />

<style>
  .block { display: block; }
</style>
