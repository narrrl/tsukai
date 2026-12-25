<script lang="ts">
  import { post } from '../lib/api'
  import { item, ranges } from '../lib/format'
  import { Task } from '../lib/task.svelte'
  import type { Decision } from '../lib/types'
  import Say from './Say.svelte'

  let { decision, answered }: { decision: Decision; answered: () => Promise<void> } = $props()

  const question = $derived(decision.question)
  const volumes = $derived(question.volumes?.map((one) => one.volume) ?? (question.volume ? [question.volume] : []))
  const many = $derived(volumes.length > 1)
  const answers = $derived(
    question.chapters
      ? [['replace', 'Move them to the trash'], ['keep', 'Keep them']]
      : [['replace', 'Replace chapters'], ['keep', 'Keep both'], ['ignore', many ? 'Ignore volumes' : 'Ignore volume']],
  )
  let first = $state('')
  /** What each volume holds, once somebody asked for it. */
  let inside = $state<Record<string, { chapters: string[]; here: string[] } | string>>({})
  const looking = new Task()
  const lookInside = () => looking.run(async () => {
    for (const volume of volumes) {
      if (typeof inside[volume] === 'object') continue
      try {
        inside[volume] = await post(`/decisions/${decision.id}/covers`, { volume })
      } catch (error) {
        inside[volume] = error instanceof Error ? error.message : String(error)
      }
    }
  })
  const listed = (items: string[]) => ranges(items).toLowerCase()
  const task = new Task()
  const decide = (answer: string) => task.run(async () => {
    await post(`/decisions/${decision.id}`, { answer })
    await answered()
  })
</script>

<section class="card">
  {#if question.first}
    <p class="name"><strong>{question.title}</strong>: which chapter comes after your volumes?</p>
    <p>A release has {item(question.low).toLowerCase()} to {item(question.high).toLowerCase()}. Your volumes may hold some of them, so none are taken yet. Go by the numbers of this group, which can differ from the ones in the volumes. <a href="/series/{decision.series_id}">Show the series</a></p>
    <form class="row" onsubmit={(event) => { event.preventDefault(); decide(String(first)) }}>
      <label><span>First chapter to take</span><input type="number" min="0" step="1" required bind:value={first} /></label>
      <button class="main" disabled={task.busy}>Take chapters from there</button>
      <button type="button" disabled={task.busy} onclick={() => decide('volumes')}>Only take volumes</button>
      <Say {task} />
    </form>
  {:else}
    {#if question.chapters}
      <p class="name"><strong>{question.title}</strong> says it covers chapters you have.</p>
      <p>They are not as long as the ones in it, so they may be others with the same numbers: {ranges(question.chapters.map((one) => one.item)).toLowerCase()}. Compare a page before you move them to Drive’s trash. <a href="/series/{decision.series_id}">Show the series</a></p>
    {:else}
      <p class="name"><strong>{question.title}</strong> is out.</p>
      <p>{many ? `It has ${ranges(volumes).toLowerCase()}. ` : ''}Replacing moves the chapters {many ? 'they cover' : `${item(volumes[0]).toLowerCase()} covers`} to Drive’s trash, once {many ? 'each volume' : 'the volume'} is in Drive.</p>
      {#each volumes.filter((volume) => inside[volume]) as volume (volume)}
        {const one = $derived(inside[volume])}
        <p class="small">
          {#if typeof one === 'string'}<span class="warn">{item(volume)} could not be read: {one}</span>
          {:else if !one.chapters.length}{item(volume)} does not say which chapters it has, so replacing would move none.
          {:else}{item(volume)} has {listed(one.chapters)}. {one.here.length ? `Of these you have ${listed(one.here)}.` : 'You have none of these by themselves.'}{/if}
        </p>
      {/each}
      {#if volumes.some((volume) => typeof inside[volume] !== 'object')}
        <p class="small"><button class="link" disabled={looking.busy} onclick={lookInside}>{looking.busy ? 'Looking inside, which can take a minute…' : 'Which chapters are these?'}</button></p>
      {/if}
    {/if}
    <div class="row">
      {#each answers as [answer, name] (answer)}<button disabled={task.busy} onclick={() => decide(answer)}>{name}</button>{/each}
      <Say {task} />
    </div>
  {/if}
</section>

<style>
  form { align-items: end; }
</style>
