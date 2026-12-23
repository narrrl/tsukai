<script lang="ts">
  import { get, post, remove } from '../lib/api'
  import { bytes } from '../lib/format'
  import { go } from '../lib/route.svelte'
  import { live, Task } from '../lib/task.svelte'
  import type { Errand, Job, LibraryFile, Series, Watch } from '../lib/types'
  import AddForm from '../parts/AddForm.svelte'
  import Say from '../parts/Say.svelte'
  import Watches from '../parts/Watches.svelte'
  import WatchForm from '../parts/WatchForm.svelte'

  /** One folder of a library for anything else. */
  let { series, files, jobs, load }: { series: Series; files: LibraryFile[]; jobs: Job[]; load: () => Promise<void> } = $props()

  let watches = $state<Watch[]>()
  const look = async () => {
    watches = await get<Watch[]>(`/errands?series=${series.id}`)
  }
  live(look, 8)
  const changed = async () => {
    await Promise.all([look(), load()])
  }
  let doing = $state<'add' | 'watch'>()
  let renaming = $state<string>()
  let selected = $state<string[]>([])
  let trashing = $state(false)
  const task = new Task()

  /** Its files by torrent: the first part of where they lie. */
  const groups = $derived.by(() => {
    const all = new Map<string, LibraryFile[]>()
    for (const file of files) {
      const top = file.folder ? file.folder.split('/')[0] : ''
      all.set(top, [...(all.get(top) ?? []), file])
    }
    return [...all].sort(([a], [b]) => a.localeCompare(b, 'en', { numeric: true }))
  })
  const size = (own: LibraryFile[]) => own.reduce((sum, file) => sum + file.size, 0)
  const where = (file: LibraryFile) => [...file.folder.split('/').slice(1), file.name].join('/')
  function tick(own: LibraryFile[], on: boolean) {
    const uids = own.map((file) => file.uid)
    selected = selected.filter((uid) => !uids.includes(uid))
    if (on) selected = [...selected, ...uids]
  }
  const trash = () => task.run(async () => {
    const own = files.filter((file) => selected.includes(file.uid))
    await post(`/series/${series.id}/changes`, own.map((file) => ({ do: 'trash', uid: file.uid, name: file.name })))
    selected = []
    trashing = false
    await load()
    return 'In Drive’s trash.'
  })
  async function watch(rule: Errand) {
    await post('/errands', { series_id: series.id, rule })
    doing = undefined
    await changed()
  }
</script>

<p class="small"><a href="/other">Other</a></p>
{#if renaming === undefined}
  <div class="row spread">
    <h1 class="name">{series.title}</h1>
    <span class="row">
      <button onclick={() => (renaming = series.title)}>Rename</button>
      {#if !series.folder_uid}<button disabled={task.busy} onclick={() => task.run(async () => { await remove(`/series/${series.id}`); go('/other') })}>Remove</button>{/if}
    </span>
  </div>
{:else}
  <form class="row" onsubmit={(event) => { event.preventDefault(); task.run(async () => { await post(`/series/${series.id}/rename`, { title: renaming }); renaming = undefined; await load() }) }}>
    <input bind:value={renaming} aria-label="Folder name" required /><button class="main">Rename</button>
    <button type="button" onclick={() => (renaming = undefined)}>Keep</button>
  </form>
{/if}
<p class="soft">{files.length} {files.length === 1 ? 'file' : 'files'}, {bytes(size(files))}{#if jobs.length}, <a href="/queue">{jobs.length} in the queue</a>{/if}</p>
<Say {task} />

<div class="row">
  <button aria-expanded={doing === 'add'} class={{ main: !doing }} onclick={() => (doing = doing === 'add' ? undefined : 'add')}>Add torrents</button>
  <button aria-expanded={doing === 'watch'} class={{ main: !doing && !watches?.length }} onclick={() => (doing = doing === 'watch' ? undefined : 'watch')}>Watch a site</button>
</div>
{#if doing === 'add'}<section class="card"><AddForm series={series.id} added={load} /></section>{/if}
{#if doing === 'watch'}<section class="card"><WatchForm action="Watch" save={watch} /></section>{/if}

{#if watches?.length}
  <h2>Watches</h2>
  <Watches {watches} {changed} />
{/if}

{#if files.length}<h2>Files</h2>{/if}
{#each groups as [top, own] (top)}
  {const ticked = $derived(own.filter((file) => selected.includes(file.uid)).length)}
  <details open={!top || groups.length === 1}>
    <summary class="name"><strong>{top || 'Single files'}</strong> <span class="small">{own.length} {own.length === 1 ? 'file' : 'files'}, {bytes(size(own))}</span></summary>
    <ul class="list">
      {#if own.length > 1}<li><label class="tick"><input type="checkbox" checked={ticked > 0} indeterminate={ticked > 0 && ticked < own.length} onchange={(event) => tick(own, event.currentTarget.checked)} /><span class="soft">All of them</span></label></li>{/if}
      {#each own as file (file.uid)}
        <li><label class="tick"><input type="checkbox" value={file.uid} bind:group={selected} /><span class="name">{top ? where(file) : file.name} <span class="soft small">{bytes(file.size)}</span></span></label></li>
      {/each}
    </ul>
  </details>
{/each}
{#if selected.length}
  <div class="bar card row">
    <span>{selected.length} selected</span>
    {#if trashing}
      <button class="main" disabled={task.busy} onclick={trash}>Move {selected.length === 1 ? 'it' : 'them'} to Drive’s trash</button><button onclick={() => (trashing = false)}>Keep</button>
    {:else}
      <button onclick={() => (trashing = true)}>Move to Drive’s trash…</button><button onclick={() => (selected = [])}>Clear</button>
    {/if}
  </div>
{/if}

<style>
  details { border-top: 1px solid var(--line); padding: 0.6rem 0; }
  details ul { margin: 0.4rem 0 0 1rem; }
  summary strong { color: var(--ink); }
</style>
