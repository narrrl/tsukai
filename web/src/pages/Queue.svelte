<script lang="ts">
  import { get, post } from '../lib/api'
  import { bytes, ranges, when } from '../lib/format'
  import { live, Task } from '../lib/task.svelte'
  import type { Job, Torrent, Upload } from '../lib/types'
  import Say from '../parts/Say.svelte'

  let jobs = $state<Job[]>()
  let torrents = $state<Torrent[]>([])
  let upload = $state<Upload | null>(null)
  let titles = $state<Record<string, string>>({})
  const load = async () => {
    const all = await get<{ jobs: Job[]; torrents: Torrent[]; upload: Upload | null; titles: Record<string, string> }>('/jobs')
    titles = all.titles
    upload = all.upload
    jobs = all.jobs
    torrents = all.torrents
  }
  live(load, 4)

  const task = new Task()
  const names: Record<string, string> = {
    queued: 'Waiting', downloading: 'Downloading', uploading: 'Uploading to Drive', seeding: 'In Drive, seeding',
    cleaned: 'Done', held: 'Needs you', cancelled: 'Cancelled',
  }
  /** Episodes as ranges, and extras counted rather than named. */
  const summary = (job: Job) => {
    const items = [...new Set(job.files.map((file) => file.item))]
    const extras = items.filter((one) => one.startsWith('x')).length
    const run = items.filter((one) => !one.startsWith('x')).sort((a, b) => a.localeCompare(b, 'en', { numeric: true }))
    return [run.length && ranges(run), extras && `${extras} ${extras === 1 ? 'extra' : 'extras'}`].filter(Boolean).join(', ')
  }
  const over = (job: Job) => job.state === 'cleaned' || job.state === 'cancelled'
  const open = $derived((jobs ?? []).filter((job) => !over(job)))
  const past = $derived((jobs ?? []).filter(over))
  /** What is open, by series. */
  const groups = $derived.by(() => {
    const all = new Map<number, Job[]>()
    for (const job of open) {
      const id = job.files[0]?.series_id ?? 0
      all.set(id, [...(all.get(id) ?? []), job])
    }
    return [...all].map(([id, own]) => ({ id, own }))
  })
  /** What of some downloads is here, and what of it is in Drive. */
  const sum = (own: Job[]) => {
    const all = { total: 0, here: 0, sent: 0, files: 0, filed: 0, speed: 0 }
    for (const job of own) {
      const now = torrent(job)
      const size = job.files.reduce((sum, file) => sum + file.size, 0)
      all.total += size
      all.here += job.state === 'downloading' ? Math.min(now?.done ?? 0, size) : ['uploading', 'seeding'].includes(job.state) ? size : 0
      all.speed += job.state === 'downloading' ? (now?.down_speed ?? 0) : 0
      for (const file of job.files) {
        all.files += 1
        if (file.state === 'filed') all.filed += 1
        all.sent += file.state === 'filed' ? file.size : upload?.job === job.id && upload.index === file.index ? Math.min(upload.sent, file.size) : 0
      }
    }
    return all
  }
  const waiting = (own: Job[]) => own.filter((job) => ['queued', 'downloading', 'held'].includes(job.state))
  const followed = (own: Job[]) => own.some((job) => job.files.some((file) => file.follow_id != null))
  const stop = (own: Job[], unfollow: boolean) => task.run(async () => {
    await post('/jobs/cancel', { ids: own.map((job) => job.id), unfollow })
    await load()
  })
  /** Nothing at all has arrived for ten minutes. */
  const unshared = (job: Job, now: Torrent) => !now.done && !now.down_speed && Date.now() / 1000 - job.updated_at > 600
  const torrent = (job: Job) => torrents.find((one) => one.info_hash === job.info_hash)
</script>

<h1>Queue</h1>
<Say {task} />
{#if jobs && !open.length}<p class="soft">Nothing in the queue.</p>{/if}

{#snippet one(job: Job)}
  {const now = $derived(torrent(job))}
  <section class="card">
    <div class="row spread">
      <strong class="name">{job.title}</strong>
      <span class={job.state === 'held' ? 'warn' : 'soft'}>{names[job.state]}</span>
    </div>
    {#if job.state === 'downloading' && now}
      <progress value={now.done} max={now.total} aria-label="Downloaded"></progress>
      <p class="small soft">{bytes(now.done)} of {bytes(now.total)}, {bytes(now.down_speed)}/s from {now.peers} peers</p>
      {#if unshared(job, now)}<p class="warn small">Nobody seems to share this. It goes on by itself when somebody does.</p>{/if}
    {:else if job.state === 'uploading'}
      {const all = $derived(sum([job]))}
      <progress value={all.sent} max={all.total} aria-label="Uploaded"></progress>
      <p class="small soft">{bytes(all.sent)} of {bytes(all.total)} in Drive{all.files > 1 ? `, ${all.filed} of ${all.files} files` : ''}{upload?.job === job.id ? '' : ', waiting for its turn'}</p>
    {:else if job.state === 'seeding' && now}
      <p class="small soft">{bytes(now.uploaded)} given back, {bytes(now.up_speed)}/s</p>
    {/if}
    <p class="small soft">{summary(job)}</p>
    {#if job.error}<p class="warn name">{job.error}{job.retry_at * 1000 > Date.now() ? `, trying again ${when(job.retry_at)}` : ''}</p>{/if}
    {#each job.files.filter((file) => file.error) as file (file.index)}<p class="warn small name">{file.path}: {file.error}</p>{/each}
    <div class="row">
      {#if job.error}<button disabled={task.busy} onclick={() => task.run(async () => { await post(`/jobs/${job.id}/retry`); await load() })}>Try again</button>{/if}
      <button
        disabled={task.busy}
        title="Stops the torrent and deletes its local copy. What is in Drive stays."
        onclick={() => task.run(async () => { await post(`/jobs/${job.id}/cancel`); await load() })}
      >{job.state === 'seeding' ? 'Stop seeding' : 'Cancel'}</button>
    </div>
  </section>
{/snippet}

{#each groups as { id, own } (id)}
  {const early = $derived(waiting(own))}
  {const silent = $derived(own.filter((job) => { const now = torrent(job); return job.state === 'downloading' && now && unshared(job, now) }).length)}
  {#if own.length < 2}
    {#each own as job (job.id)}{@render one(job)}{/each}
  {:else}
    <section class="card">
      <div class="row spread">
        <strong class="name">{titles[id] ?? own[0].title}</strong>
        <span class="soft">{own.length} downloads</span>
      </div>
      {const all = $derived(sum(own))}
      <progress value={all.here} max={all.total} aria-label="Downloaded"></progress>
      <p class="small soft">{bytes(all.here)} of {bytes(all.total)} here{all.speed ? `, ${bytes(all.speed)}/s` : ''}</p>
      {#if all.sent || own.some((job) => job.state === 'uploading')}
        <progress value={all.sent} max={all.total} aria-label="Uploaded"></progress>
        <p class="small soft">{bytes(all.sent)} in Drive, {all.filed} of {all.files} files</p>
      {/if}
      {#if silent}<p class="warn small">Nobody seems to share {silent === own.length ? 'any of these' : `${silent} of these`}. They go on by themselves when somebody does.</p>{/if}
      {#if early.length}
        <div class="row">
          <button disabled={task.busy} onclick={() => stop(early, false)}>Cancel {early.length === own.length ? 'all' : `the ${early.length} not here yet`}</button>
          {#if followed(early)}<button disabled={task.busy} title="Otherwise the same episodes may be taken from another release." onclick={() => stop(early, true)}>Cancel and stop following</button>{/if}
        </div>
      {/if}
      <details><summary class="small">Each download</summary>{#each own as job (job.id)}{@render one(job)}{/each}</details>
    </section>
  {/if}
{/each}

{#if past.length}
  <h2>Earlier</h2>
  <ul class="list">
    {#each past as job (job.id)}
      <li><span class="name">{job.title}</span> <span class="soft small">{names[job.state].toLowerCase()}, {when(job.updated_at)}</span></li>
    {/each}
  </ul>
{/if}
