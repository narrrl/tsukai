<script lang="ts">
  import { post } from '../lib/api'
  import { bytes, item, plural } from '../lib/format'
  import { Task } from '../lib/task.svelte'
  import type { Looked, NewSeries } from '../lib/types'
  import Say from './Say.svelte'

  /** Choose files of one release. Without `release`, its address is asked for. */
  let { series, release, taken, wanted = [], straight }: {
    /** One there is, or one to add with the first download. */
    series: number | NewSeries
    release?: { source: string; title: string }
    taken: (series: number) => Promise<void>
    /** What it is about, when a release may hold more than that. */
    wanted?: string[]
    /** Take this many episodes, after those of the season before them, and ask
        nothing. Where they are not all there, or there are other seasons or
        films to have, a person chooses. */
    straight?: { season: number | null; after: number; count: number }
  } = $props()
  const goal = $derived(typeof series === 'number' ? { series_id: series } : { new: series })

  type File = Looked['files'][number]

  let pasted = $state('')
  let looked = $state<Looked>()
  /** The season of each part, which a person may correct. */
  let seasons = $state<(number | null)[]>([])
  let chosen = $state<number[]>([])
  /** Whether there is more to have than what it was looked into for. */
  let others = $state(false)
  const task = new Task()
  /** A `.torrent` from this computer, as an address that holds all of it. */
  let file = $state('')
  const source = $derived(release?.source ?? (file || pasted.trim()))
  async function open(event: Event & { currentTarget: HTMLInputElement }) {
    const given = event.currentTarget.files?.[0]
    event.currentTarget.value = ''
    if (!given) return
    if (given.size > 1_000_000) {
      task.error = 'This is too large for a .torrent file.'
      return
    }
    const bytes = new Uint8Array(await given.arrayBuffer())
    file = `data:application/x-bittorrent;base64,${btoa(Array.from(bytes, (byte) => String.fromCharCode(byte)).join(''))}`
    pasted = ''
    look()
  }

  const two = (number: number) => String(number).padStart(2, '0')
  function read(file: File): string | null {
    if (file.of || looked?.parts[file.part].sort !== 'season') return file.item
    const season = seasons[file.part]
    return season == null || file.number == null ? null : `s${two(season)}e${two(file.number)}`
  }
  const owned = (file: File) => {
    const one = read(file)
    return file.here || (!file.of && !!one && !!looked?.owned.includes(one))
  }
  /** What a file is, and of which show: two shows both have a first episode. */
  function place(file: File): string | null {
    const one = read(file)
    return one && `${file.of ?? ''} ${one}`
  }
  const parts = $derived(
    (looked?.parts ?? []).map((part, at) => ({ ...part, at, files: looked!.files.filter((file) => file.part === at) })),
  )
  const picked = $derived((looked?.files ?? []).filter((file) => chosen.includes(file.index)))
  const total = $derived(picked.reduce((sum, file) => sum + file.size, 0))
  const unknown = $derived(parts.filter((part) => part.sort === 'season' && seasons[part.at] == null && part.files.some((file) => chosen.includes(file.index))))
  /** The folders the files of a part go to, where that is another than the one it is for. */
  const folders = (files: File[]) => [...new Set(files.map((file) => file.folder).filter((folder) => folder !== null))]
  /** Two files cannot both be one episode. */
  const twice = $derived.by(() => {
    const places = picked.map(place)
    const again = picked.find((_, at) => places[at] && places.indexOf(places[at]) !== at)
    return again && read(again)
  })

  /** Everything the library lacks, once each. */
  function fresh(files: File[]): number[] {
    const seen = new Set<string | null>()
    return files.filter((file) => {
      const one = place(file)
      if (owned(file) || (one && seen.has(one))) return false
      seen.add(one)
      return true
    }).map((file) => file.index)
  }
  const look = () =>
    task.run(async () => {
      looked = undefined
      others = false
      const found = await post<Looked>('/look', { ...goal, source, title: release?.title })
      seasons = found.parts.map((part) => part.season)
      looked = found
      const about = found.files.filter((file) => !file.of && wanted.includes(read(file) ?? ''))
      chosen = fresh(about.length ? about : found.files)
      if (!straight) return
      const { season, after, count } = straight
      const main = found.files.filter((file) => {
        const part = found.parts[file.part]
        if (file.of || !(part.sort === 'season' || file.item === 'film')) return false
        return !season || (part.season === season && (file.number ?? 0) > after && (file.number ?? 0) <= after + count)
      })
      if (main.length < count * 0.9 || main.length > count * 1.1) return
      chosen = fresh(main)
      others = fresh(found.files.filter((file) => ['season', 'film'].includes(found.parts[file.part].sort))).some((index) => !main.some((file) => file.index === index))
      if (others) return
      if (chosen.length && !unknown.length && !twice) return download()
    })
  async function download() {
    if (!looked) return
    const into = await post<number>('/take', { ...goal, source, title: looked.title, files: picked.map((file) => ({ index: file.index, item: read(file), of: file.of })) })
    looked = undefined
    pasted = file = ''
    await taken(into)
    return 'In the queue.'
  }
  const take = () => task.run(download)
  /** Episodes that are here, for who has found better ones. */
  const again = $derived((looked?.files ?? []).filter((file) => looked!.parts[file.part].sort === 'season' && read(file) && owned(file)))
  const doubled = $derived(again.filter((file) => chosen.includes(file.index)).length)
  function replace() {
    const places = new Set(picked.map(place))
    for (const file of again) {
      if (places.has(place(file))) continue
      places.add(place(file))
      chosen = [...chosen, file.index]
    }
  }
  function toggle(files: File[], on: boolean) {
    const own = files.map((file) => file.index)
    chosen = chosen.filter((index) => !own.includes(index))
    if (on) chosen = [...chosen, ...fresh(files)]
  }
  const names = { season: 'Episodes', film: 'Film', extras: 'OVAs and specials', books: 'Chapters and volumes', files: 'Files' }
  // svelte-ignore state_referenced_locally
  if (release) look()
</script>

{#if !release}
  <form class="row" onsubmit={(event) => { event.preventDefault(); file = ''; look() }}>
    <input bind:value={pasted} aria-label="Magnet link, or address of a torrent" placeholder="Magnet link, or address of a torrent or its page" required />
    <button disabled={task.busy}>{task.busy && !looked ? 'Reading…' : 'Show files'}</button>
    <label class="file">or <input type="file" accept=".torrent,application/x-bittorrent" disabled={task.busy} onchange={open} /></label>
  </form>
{:else if task.busy && !looked}<p class="soft">Reading what is in it…</p>{/if}
<Say {task} />
{#if looked}
  {#if !release}<p class="name"><strong>{looked.title}</strong></p>{/if}
  {#if others}<p>There is more in it than what you came for. Tick what you want as well.</p>{/if}
  {#each parts as part (part.at)}
    {const own = $derived(part.files.filter((file) => chosen.includes(file.index)))}
    <div class="part">
      <div class="row spread">
        <label class="tick grow">
          <input
            type="checkbox"
            checked={own.length > 0}
            indeterminate={own.length > 0 && own.length < part.files.length}
            onchange={(event) => toggle(part.files, event.currentTarget.checked)}
          />
          <span class="name">
            <strong>{part.name || names[part.sort]}</strong>
            <span class="soft small">{own.length} of {part.files.length} {part.files.length === 1 ? 'file' : 'files'}, {bytes(own.reduce((sum, file) => sum + file.size, 0))}{part.files.some((file) => file.item?.startsWith('x') && !file.folder) ? ', kept in the folder Extras' : ''}</span>
            {#if folders(part.files).length}<br /><span class="soft small">Goes to {folders(part.files).join(', ')}</span>{/if}
          </span>
        </label>
        {#if part.sort === 'season' && !part.files.every((file) => file.of)}
          <label class="season">Season <input type="number" min="0" max="99" value={seasons[part.at] ?? ''} class={{ asked: seasons[part.at] == null }} oninput={(event) => { const { value, valueAsNumber } = event.currentTarget; seasons[part.at] = value === '' ? null : valueAsNumber }} /></label>
        {/if}
      </div>
      <details>
        <summary class="small">Files</summary>
        <ul class="list">
          {#each part.files as file (file.index)}
            <li>
              <label class="tick">
                <input type="checkbox" value={file.index} bind:group={chosen} />
                <span class="name">{item(read(file)) || `Episode ${file.number}`} <span class="soft small">{part.sort === 'extras' ? '' : `${file.path}, `}{bytes(file.size)}{owned(file) ? ', in the library' : ''}</span></span>
              </label>
            </li>
          {/each}
        </ul>
      </details>
    </div>
  {:else}<p class="soft">No file here is an episode, chapter or volume.</p>{/each}
  {#if doubled}<p class="soft">{plural(doubled, 'episode')} of these {doubled === 1 ? 'is' : 'are'} here already. Nothing is overwritten: both stay until you put one in the trash, on the page of the series.</p>
  {:else if again.length}<p><button class="link" onclick={replace}>Take the {plural(again.length, 'episode')} you have as well</button> <span class="soft small">to replace them with these</span></p>{/if}
  {#if unknown.length}<p class="warn">Which season is {unknown.map((part) => part.name || 'this').join(', and which ')}? Fill in its number, or leave it out.</p>
  {:else if twice}<p class="warn">Two of these files would be {item(twice)}. Check the season numbers.</p>{/if}
  {#if parts.length}
    <button class="main" disabled={task.busy || !chosen.length || !!unknown.length || !!twice} onclick={take}>Download {chosen.length} {chosen.length === 1 ? 'file' : 'files'}, {bytes(total)}</button>
  {/if}
{/if}

<style>
  form input { flex: 1 1 18rem; width: auto; }
  .file { display: flex; align-items: center; gap: 0.5rem; }
  .part { padding: 0.6rem 0; }
  .season { display: flex; align-items: center; gap: 0.5rem; }
  .season input { width: 4.5rem; }
  .asked { border-color: var(--warn); }
  details { margin-left: 1.7rem; }
  summary { margin: 0.2rem 0; }
</style>
