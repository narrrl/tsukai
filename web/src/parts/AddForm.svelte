<script lang="ts">
  import { post } from '../lib/api'
  import { bytes, item } from '../lib/format'
  import { Task } from '../lib/task.svelte'
  import type { Looked, NewSeries, Tile } from '../lib/types'
  import Into from './Into.svelte'
  import Say from './Say.svelte'

  /** Add torrents to a folder of anything else, one with a choice of its files or several as they are. */
  let { series, folders = [], added }: { series?: number; folders?: Tile[]; added: (series: number) => Promise<void> } = $props()

  let into = $state<NewSeries>({ root_id: 0, title: '', meta: null })
  const goal = $derived(series ? { series_id: series } : { new: into })
  let pasted = $state('')
  let files = $state<{ name: string; source: string }[]>([])
  const lines = $derived(pasted.split(/\s+/).filter(Boolean))
  const sources = $derived([...lines.map((source) => ({ name: source.length > 80 ? `${source.slice(0, 80)}…` : source, source })), ...files])
  let looked = $state<Looked & { source: string }>()
  let chosen = $state<number[]>([])
  let done = $state(0)
  let failed = $state<string[]>([])
  const task = new Task()
  const total = $derived((looked?.files ?? []).filter((file) => chosen.includes(file.index)).reduce((sum, file) => sum + file.size, 0))

  async function open(event: Event & { currentTarget: HTMLInputElement }) {
    const given = [...(event.currentTarget.files ?? [])]
    event.currentTarget.value = ''
    task.error = ''
    for (const file of given) {
      if (file.size > 1_000_000) {
        task.error = `${file.name} is too large for a .torrent file.`
        continue
      }
      const raw = new Uint8Array(await file.arrayBuffer())
      const source = `data:application/x-bittorrent;base64,${btoa(Array.from(raw, (byte) => String.fromCharCode(byte)).join(''))}`
      if (!files.some((one) => one.source === source)) files.push({ name: file.name, source })
    }
  }
  const begin = () => task.run(async () => {
    failed = []
    looked = undefined
    if (sources.length === 1) {
      const { source } = sources[0]
      const found = await post<Looked>('/look', { ...goal, source })
      chosen = found.files.filter((file) => !found.owned.includes(file.item ?? '')).map((file) => file.index)
      looked = { ...found, source }
      return
    }
    // Taken away one by one, so that what failed is left to try again.
    const all = [...sources]
    let last = 0
    done = 0
    for (const one of all) {
      try {
        last = (await post<{ series: number }>('/add', { ...goal, source: one.source })).series
        files = files.filter((file) => file.source !== one.source)
        pasted = pasted.split(/\s+/).filter((line) => line && line !== one.source).join('\n')
      } catch (error) {
        failed.push(`${one.name}: ${error instanceof Error ? error.message : error}`)
      }
      done += 1
    }
    if (last) await added(last)
    if (last) return `${all.length - failed.length} in the queue.`
  })
  const take = () => task.run(async () => {
    const { source, title } = looked!
    const own = await post<{ series: number }>('/add', { ...goal, source, title, files: chosen })
    looked = undefined
    pasted = ''
    files = []
    await added(own.series)
    return 'In the queue.'
  })
</script>

<form onsubmit={(event) => { event.preventDefault(); begin() }}>
  {#if !series}<div class="fields"><Into bind:value={into} {folders} /></div>{/if}
  <label>
    <span>Magnet links, or addresses of torrents or their pages, one to a line</span>
    <textarea rows="3" bind:value={pasted} required={!files.length} disabled={task.busy} oninput={() => (looked = undefined)}></textarea>
  </label>
  {#if files.length}
    <ul class="list small">{#each files as file (file.source)}<li class="row spread"><span class="name">{file.name}</span><button type="button" class="link" onclick={() => { files = files.filter((one) => one !== file); looked = undefined }}>Leave out</button></li>{/each}</ul>
  {/if}
  <div class="row last">
    <button class={{ main: !looked }} disabled={task.busy || !sources.length}>{task.busy && !looked ? (sources.length > 1 ? `Adding, ${done} done…` : 'Reading…') : sources.length > 1 ? `Download all ${sources.length}` : 'Show files'}</button>
    <label class="file">or <input type="file" multiple accept=".torrent,application/x-bittorrent" disabled={task.busy} onchange={open} /></label>
  </div>
</form>
<Say {task} />
{#each failed as one (one)}<p class="warn small name">{one}</p>{/each}
{#if looked}
  <p class="name"><strong>{looked.title}</strong></p>
  <ul class="list files">
    {#each looked.files as file (file.index)}
      <li>
        <label class="tick">
          <input type="checkbox" value={file.index} bind:group={chosen} />
          <span class="name">{item(file.item)} <span class="soft small">{bytes(file.size)}{looked.owned.includes(file.item ?? '') ? ', in the library' : ''}</span></span>
        </label>
      </li>
    {:else}<li class="soft">There is no file in it.</li>{/each}
  </ul>
  <div class="row last">
    <button class="main" disabled={task.busy || !chosen.length} onclick={take}>Download {chosen.length} {chosen.length === 1 ? 'file' : 'files'}, {bytes(total)}</button>
    <button class="link small" onclick={() => (chosen = looked!.files.map((file) => file.index))}>All</button>
    <button class="link small" onclick={() => (chosen = [])}>None</button>
  </div>
{/if}

<style>
  .last { margin-top: 0.8rem; }
  .fields { margin-bottom: 0.8rem; }
  .file { display: flex; align-items: center; gap: 0.5rem; }
  .files { max-height: 24rem; overflow-y: auto; margin-top: 0.4rem; }
  textarea { resize: vertical; }
</style>
