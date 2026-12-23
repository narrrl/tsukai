<script lang="ts">
  import { get, post } from '../lib/api'
  import { Task } from '../lib/task.svelte'
  import type { Collection, Step } from '../lib/types'
  import Say from './Say.svelte'

  let { films, changed }: { films: Collection['boxes'][number]; changed: () => Promise<void> } = $props()

  let steps = $state<Step[]>()
  const task = new Task()
  const show = () => task.run(async () => {
    steps = await get<Step[]>(`/collection/films/${films.series}/steps`)
  })
  const arrange = () => task.run(async () => {
    const stayed = await post<string[]>(`/collection/films/${films.series}/arrange`, steps!.map((step) => step.uid))
    steps = undefined
    await changed()
    return stayed.length ? `Done, but ${stayed.length} stayed because a file of that name is there: ${stayed.join(', ')}` : 'Done.'
  })
</script>

<div class="row spread">
  <span class="grow">
    <strong>{films.title}</strong><br />
    <span class="small soft">{films.all} films of their own in one folder{films.known < films.all ? `, ${films.known} of them found on AniList` : ''}</span>
  </span>
  <button disabled={task.busy} onclick={() => (steps ? (steps = undefined) : show())}>{steps ? 'Close' : 'Give each its folder'}</button>
</div>
<Say {task} />
{#if steps}
  <ol class="small">{#each steps as step (step.uid)}<li><span class="soft">{step.from}</span><span>{step.to}</span></li>{/each}</ol>
  <p class="soft small">The files stay the same, so what you have watched is kept. Folders left empty go to Drive’s trash.</p>
  <div class="row"><button class="main" disabled={task.busy} onclick={arrange}>{task.busy ? 'Moving…' : `Move ${steps.length} ${steps.length === 1 ? 'file' : 'files'}`}</button><button onclick={() => (steps = undefined)}>Not now</button></div>
{/if}

<style>
  ol { margin: 0.6rem 0; padding: 0; list-style: none; }
  li { display: grid; padding: 0.35rem 0; border-top: 1px solid var(--line); overflow-wrap: anywhere; }
</style>
