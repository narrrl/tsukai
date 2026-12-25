<script lang="ts">
  import { get, post, remove } from '../lib/api'
  import { when } from '../lib/format'
  import { Task } from '../lib/task.svelte'
  import type { Kind, Root } from '../lib/types'
  import Say from './Say.svelte'

  interface Folder { uid: string; name: string }
  let roots = $state<Root[]>()
  let trail = $state<Folder[]>()
  let folders = $state<Folder[]>([])
  let leaving = $state<number>()
  let typed = $state('')
  const task = new Task()
  const load = async () => {
    roots = await get<Root[]>('/roots')
  }
  task.run(load)

  const open = (to: Folder[]) => task.run(async () => {
    const at = to.at(-1)
    const found = await get<{ volumes: Folder[]; folders: Folder[] }>(at ? `/drive?folder=${encodeURIComponent(at.uid)}` : '/drive')
    folders = at ? found.folders : found.volumes
    trail = to
  })
  const add = (kind: Kind) => task.run(async () => {
    await post('/roots', { uid: trail!.at(-1)!.uid, kind })
    trail = undefined
    await load()
    return 'Added. It is being read now, which can take a few minutes.'
  })
</script>

<ul class="list">
  {#each roots ?? [] as root (root.id)}
    <li class="row spread">
      <span><strong>{root.name}</strong> <span class="soft small">{root.kind === 'other' ? 'anything else' : root.kind}, read {when(root.scanned_at)}</span></span>
      <span class="row">
        {#if leaving === root.id}
          <label class="small">Its follows and watches are forgotten too. Drive stays as it is. Type {root.name} to go on. <input bind:value={typed} autocomplete="off" /></label>
          <button disabled={task.busy || typed.trim() !== root.name.trim()} onclick={() => task.run(async () => { await remove(`/roots/${root.id}`); leaving = undefined; await load() })}>Remove</button>
          <button onclick={() => (leaving = undefined)}>Keep</button>
        {:else}
          <button disabled={task.busy} onclick={() => task.run(async () => { await post(`/roots/${root.id}/scan`); await load(); return 'Read again.' })}>Read again</button>
          <button onclick={() => { leaving = root.id; typed = '' }}>Remove…</button>
        {/if}
      </span>
    </li>
  {:else}<li class="soft">No library yet.</li>{/each}
</ul>
{#if trail}
  <div class="card">
    <p class="row small">
      <button class="link" onclick={() => open([])}>Drive</button>
      {#each trail as step, at (step.uid)}<span>/</span><button class="link" onclick={() => open(trail!.slice(0, at + 1))}>{step.name}</button>{/each}
    </p>
    <ul class="folders">{#each folders as folder (folder.uid)}<li><button class="link" disabled={task.busy} onclick={() => open([...trail!, folder])}>{folder.name}</button></li>{:else}<li class="soft">No folders in here.</li>{/each}</ul>
    <div class="row">
      {#if trail.length}
        <button class="main" disabled={task.busy} onclick={() => add('anime')}>Use for anime</button>
        <button class="main" disabled={task.busy} onclick={() => add('manga')}>Use for manga</button>
        <button class="main" disabled={task.busy} onclick={() => add('other')}>Use for anything else</button>
      {/if}
      <button onclick={() => (trail = undefined)}>Close</button>
    </div>
  </div>
{:else}
  <button disabled={task.busy} onclick={() => open([])}>Add a library folder</button>
{/if}
<Say {task} />

<style>
  .folders { list-style: none; padding: 0; max-height: 20rem; overflow-y: auto; }
  .folders li { padding: 0.2rem 0; }
</style>
