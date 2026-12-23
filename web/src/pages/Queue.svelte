<script lang="ts">
  import { get, post } from '../lib/api'
  import { bytes, ranges, when } from '../lib/format'
  import { live, Task } from '../lib/task.svelte'
  import type { Job, Torrent } from '../lib/types'
  import Say from '../parts/Say.svelte'

  let jobs = $state<Job[]>()
  let torrents = $state<Torrent[]>([])
  const load = async () => {
    const all = await get<{ jobs: Job[]; torrents: Torrent[] }>('/jobs')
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
  const torrent = (job: Job) => torrents.find((one) => one.info_hash === job.info_hash)
</script>

<h1>Queue</h1>
<Say {task} />
{#if jobs && !open.length}<p class="soft">Nothing in the queue.</p>{/if}

{#each open as job (job.id)}
  {const now = $derived(torrent(job))}
  <section class="card">
    <div class="row spread">
      <strong class="name">{job.title}</strong>
      <span class={job.state === 'held' ? 'warn' : 'soft'}>{names[job.state]}</span>
    </div>
    {#if job.state === 'downloading' && now}
      <progress value={now.done} max={now.total} aria-label="Downloaded"></progress>
      <p class="small soft">{bytes(now.done)} of {bytes(now.total)}, {bytes(now.down_speed)}/s from {now.peers} peers</p>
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
{/each}

{#if past.length}
  <h2>Earlier</h2>
  <ul class="list">
    {#each past as job (job.id)}
      <li><span class="name">{job.title}</span> <span class="soft small">{names[job.state].toLowerCase()}, {when(job.updated_at)}</span></li>
    {/each}
  </ul>
{/if}
