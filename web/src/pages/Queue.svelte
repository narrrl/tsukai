<script lang="ts">
  import { get, picture, post } from '../lib/api'
  import { bytes, item, ranges, when } from '../lib/format'
  import { live, Task } from '../lib/task.svelte'
  import { troubles } from '../lib/trouble'
  import type { Home, Job, Torrent, Upload } from '../lib/types'
  import Ghosts from '../parts/Ghosts.svelte'
  import Say from '../parts/Say.svelte'

  let jobs = $state<Job[]>()
  let torrents = $state<Torrent[]>([])
  let upload = $state<Upload | null>(null)
  let titles = $state<Record<string, string>>({})
  const load = async () => {
    const all = await get<{ jobs: Job[]; torrents: Torrent[]; upload: Upload | null; titles: Record<string, string> }>('/jobs')
    titles = all.titles
    upload = all.upload
    measure(all.upload)
    jobs = all.jobs
    torrents = all.torrents
  }
  live(load, 4)
  /** Why nothing may move. */
  let home = $state<Home>()
  live(async () => {
    home = await get<Home>('/home')
  }, 30)

  const task = new Task()
  const names: Record<string, string> = {
    queued: 'Waiting', downloading: 'Downloading', uploading: 'Uploading to Drive', seeding: 'In Drive, seeding',
    cleaned: 'Done', held: 'Needs you', cancelled: 'Cancelled',
  }
  /** Episodes as ranges, and extras counted rather than named. */
  const summary = (job: Job) => {
    const items = [...new Set(job.files.map((file) => file.item))]
    if (items[0]?.startsWith('/')) return items.length === 1 ? item(items[0]) : `${items.length} files`
    const extras = items.filter((one) => one.startsWith('x')).length
    const run = items.filter((one) => !one.startsWith('x')).sort((a, b) => a.localeCompare(b, 'en', { numeric: true }))
    return [run.length && ranges(run), extras && `${extras} ${extras === 1 ? 'extra' : 'extras'}`].filter(Boolean).join(', ')
  }
  /** Whether what went wrong still keeps it. While it is tried again, that is over. */
  const troubled = (job: Job) => !!job.error && (job.state === 'held' || job.retry_at * 1000 > Date.now())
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
  /** `12 minutes left`, as fast as it goes now. */
  const left = (size: number, speed: number) => {
    if (speed < 1000 || size <= 0) return ''
    const minutes = size / speed / 60
    if (minutes < 1) return ', less than a minute left'
    if (minutes < 90) return `, ${Math.round(minutes)} ${Math.round(minutes) === 1 ? 'minute' : 'minutes'} left`
    return minutes < 2880 ? `, ${Math.round(minutes / 60)} hours left` : `, ${Math.round(minutes / 1440)} days left`
  }
  /** How fast the file on its way to Drive goes, from what was sent between two looks. */
  let sending = $state(0)
  let seen: { key: string; sent: number; at: number } | undefined
  function measure(now: Upload | null) {
    const at = Date.now() / 1000
    const key = now ? `${now.job} ${now.index}` : ''
    if (now && seen?.key === key && now.sent >= seen.sent && at > seen.at) {
      const speed = (now.sent - seen.sent) / (at - seen.at)
      sending = sending ? sending * 0.7 + speed * 0.3 : speed
    } else if (!now) sending = 0
    seen = now ? { key, sent: now.sent, at } : undefined
  }
  const total = $derived(open.reduce((all, job) => all + (job.state === 'downloading' ? (torrent(job)?.down_speed ?? 0) : 0), 0))
  /** Nothing at all has arrived for three minutes. */
  const unshared = (job: Job, now: Torrent) => !now.done && !now.down_speed && Date.now() / 1000 - job.updated_at > 180
  const torrent = (job: Job) => torrents.find((one) => one.info_hash === job.info_hash)
</script>

<div class="row spread">
  <h1>Queue</h1>
  {#if total || sending}<span class="soft">{[total && `${bytes(total)}/s down`, sending && `${bytes(sending)}/s to Drive`].filter(Boolean).join(', ')}</span>{/if}
</div>
<Say {task} />
{#if home && open.length}{#each troubles(home) as trouble (trouble)}<p class="card warn">{trouble}</p>{/each}{/if}
{#if !jobs}<Ghosts shape="rows" count={4} />
{:else if !open.length}<p class="soft">Nothing in the queue. <a href="/discover">Find something new</a></p>{/if}

{#snippet poster(id: number)}
  {#if id}<a class="poster" href="/series/{id}" aria-label={titles[id] ?? 'Series'}><img class="thumb" src={picture(id)} alt="" loading="lazy" onerror={(event) => ((event.currentTarget as HTMLElement).style.visibility = 'hidden')} /></a>{/if}
{/snippet}

{#snippet one(job: Job, alone = false)}
  {const now = $derived(torrent(job))}
  <section class={{ card: true, one: alone }}>
    {#if alone}{@render poster(job.files[0]?.series_id ?? 0)}{/if}
    <div class="grow">
    <div class="row spread">
      <strong class="name">{job.title}</strong>
      <span class={job.state === 'held' ? 'warn' : 'soft'}>{names[job.state]}</span>
    </div>
    {#if job.state === 'downloading' && now}
      <progress value={now.done} max={now.total} aria-label="Downloaded"></progress>
      <p class="small soft">{bytes(now.done)} of {bytes(now.total)}, {bytes(now.down_speed)}/s from {now.peers} {now.peers === 1 ? 'peer' : 'peers'}{left(now.total - now.done, now.down_speed)}</p>
      {#if unshared(job, now)}<p class="warn small">Nobody seems to share this. It goes on by itself when somebody does.</p>{/if}
    {:else if job.state === 'uploading'}
      {const all = $derived(sum([job]))}
      <progress value={all.sent} max={all.total} aria-label="Uploaded"></progress>
      <p class="small soft">{bytes(all.sent)} of {bytes(all.total)} in Drive{all.files > 1 ? `, ${all.filed} of ${all.files} files` : ''}{upload?.job === job.id ? (sending ? `, ${bytes(sending)}/s${left(all.total - all.sent, sending)}` : '') : ', waiting for its turn'}</p>
    {:else if job.state === 'seeding' && now}
      <p class="small soft">{bytes(now.uploaded)} given back, {bytes(now.up_speed)}/s</p>
    {/if}
    <p class="small soft">{summary(job)}</p>
    {#if troubled(job)}<p class="warn name">{job.error}{job.state === 'held' ? '' : `, trying again ${when(job.retry_at)}`}</p>{/if}
    {#each job.files.filter((file) => file.error) as file (file.index)}<p class="warn small name">{file.path}: {file.error}</p>{/each}
    <div class="row">
      {#if troubled(job)}<button disabled={task.busy} onclick={() => task.run(async () => { await post(`/jobs/${job.id}/retry`); await load() })}>Try again</button>{/if}
      <button
        disabled={task.busy}
        title="Stops the torrent and deletes its local copy. What is in Drive stays."
        onclick={() => task.run(async () => { await post(`/jobs/${job.id}/cancel`); await load() })}
      >{job.state === 'seeding' ? 'Stop seeding' : 'Cancel'}</button>
    </div>
    </div>
  </section>
{/snippet}

{#each groups as { id, own } (id)}
  {const early = $derived(waiting(own))}
  {const silent = $derived(own.filter((job) => { const now = torrent(job); return job.state === 'downloading' && now && unshared(job, now) }).length)}
  {#if own.length < 2}
    {#each own as job (job.id)}{@render one(job, true)}{/each}
  {:else}
    <section class="card one">
      {@render poster(id)}
      <div class="grow">
      <div class="row spread">
        <strong class="name">{titles[id] ?? own[0].title}</strong>
        <span class="soft">{own.length} downloads</span>
      </div>
      {const all = $derived(sum(own))}
      <progress value={all.here} max={all.total} aria-label="Downloaded"></progress>
      <p class="small soft">{bytes(all.here)} of {bytes(all.total)} here{all.speed ? `, ${bytes(all.speed)}/s${left(all.total - all.here, all.speed)}` : ''}</p>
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
      </div>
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

<style>
  .one { display: flex; gap: 1rem; align-items: flex-start; }
  .one > .grow { flex-basis: 0; }
  .poster .thumb { width: 4rem; }
  @media (max-width: 36rem) { .poster .thumb { width: 2.6rem; } }
</style>
