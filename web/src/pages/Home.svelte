<script lang="ts">
  import { get, post } from '../lib/api'
  import { bytes, item, when } from '../lib/format'
  import { live, Task } from '../lib/task.svelte'
  import type { Home, Job, Torrent } from '../lib/types'
  import Say from '../parts/Say.svelte'

  let home = $state<Home>()
  const load = async () => {
    home = await get<Home>('/home')
  }
  live(load, 15)

  let jobs = $state<Job[]>([])
  let torrents = $state<Torrent[]>([])
  live(async () => {
    ;({ jobs, torrents } = await get<{ jobs: Job[]; torrents: Torrent[] }>('/jobs'))
  }, 5)
  const active = $derived(jobs.filter((job) => ['queued', 'downloading', 'uploading', 'held'].includes(job.state)))
  const share = (job: Job) => {
    const torrent = torrents.find((one) => one.info_hash === job.info_hash)
    return torrent?.total ? torrent.done / torrent.total : 0
  }
  const doing: Record<string, string> = { queued: 'waiting', downloading: 'downloading', uploading: 'uploading to Drive', held: 'needs you' }
  /** What is left to set up, in the order it is needed. */
  const steps = $derived(
    home
      ? ([
          [!!home.proton, '/settings', 'Sign in to Proton'],
          [home.roots > 0, '/settings', 'Choose your library folders'],
          [home.sources > 0, '/settings', 'Paste the address of a source'],
          [home.followed > 0, home.series ? '/review' : '/discover', home.series ? 'Follow the series you have' : 'Find a series to follow'],
        ] as [boolean, string, string][])
      : [],
  )

  const poll = new Task()
  const decide = new Task()

  const troubles = $derived.by(() => {
    if (!home) return []
    const list: string[] = []
    if (!home.proton && home.followed) list.push('Not signed in to Proton. Downloads wait until you do, under Settings.')
    if (!home.engine) list.push(`Nothing is downloaded: ${home.engine_error}`)
    else if (!home.engine.ready) list.push('Nothing is downloaded: the VPN is down.')
    else if (!home.engine.device) list.push('Downloads run without a VPN. Every peer sees this server’s address.')
    else if (!home.engine.forwarded) list.push('The VPN forwards no port, so fewer peers can be reached.')
    if (home.mail_error) list.push(`Mail is not sent: ${home.mail_error}`)
    if (home.scan_error) list.push(`The library could not be read: ${home.scan_error}`)
    for (const feed of home.feeds)
      if (feed.state.failures > 2) list.push(`${new URL(feed.url).host} does not answer: ${feed.state.error}`)
    return list
  })
  const read = $derived(home?.feeds.map((feed) => feed.state.read_at ?? 0).reduce((a, b) => Math.max(a, b), 0))
</script>

<div class="row spread">
  <h1>Home</h1>
  <div class="row">
    <Say task={poll} />
    <button
      disabled={poll.busy || home?.reading}
      onclick={() => poll.run(async () => { await post('/poll'); await new Promise((done) => setTimeout(done, 800)); await load() })}
    >{poll.busy || home?.reading ? 'Reading feeds…' : 'Read feeds now'}</button>
  </div>
</div>

{#if home}
  {#each troubles as trouble (trouble)}<p class="card warn">{trouble}</p>{/each}

  {#if steps.some(([done]) => !done)}
    <section class="card">
      <h2 class="first">Getting started</h2>
      <ol>{#each steps as [done, path, name] (name)}<li class={done ? 'soft' : ''}>{#if done}{name}, done{:else}<a href={path}>{name}</a>{/if}</li>{/each}</ol>
    </section>
  {/if}

  {#each home.decisions as decision (decision.id)}
    <section class="card">
      <p class="name"><strong>{decision.question.title}</strong> is out.</p>
      <p>Replacing moves the chapters {item(decision.question.volume).toLowerCase()} covers to Drive’s trash, once the volume is in Drive.</p>
      <div class="row">
        {#each [['replace', 'Replace chapters'], ['keep', 'Keep both'], ['ignore', 'Ignore volume']] as [answer, name] (answer)}
          <button
            disabled={decide.busy}
            onclick={() => decide.run(async () => { await post(`/decisions/${decision.id}`, { answer }); await load() })}
          >{name}</button>
        {/each}
        <Say task={decide} />
      </div>
    </section>
  {/each}

  {#if active.length}
    <h2>On the way</h2>
    <ul class="list">
      {#each active.slice(0, 6) as job (job.id)}
        <li>
          <div class="row spread"><a class="name grow" href="/queue">{job.title}</a><span class={job.state === 'held' ? 'warn small' : 'soft small'}>{doing[job.state]}{job.state === 'downloading' ? `, ${Math.floor(share(job) * 100)}%` : ''}</span></div>
          {#if job.state === 'downloading'}<progress value={share(job)} max="1" aria-label="Downloaded"></progress>{/if}
        </li>
      {/each}
    </ul>
    {#if active.length > 6}<p><a href="/queue">{active.length - 6} more in the queue</a></p>{/if}
  {/if}

  <div class="columns">
    <section>
      <h2>Activity</h2>
      <ul class="list">
        {#each home.events as event (event.id)}
          <li>
            {#if event.series_id}<a href="/series/{event.series_id}">{event.text}</a>{:else}{event.text}{/if}
            <span class="soft small">{when(event.at)}</span>
          </li>
        {:else}
          <li class="soft">Nothing yet.</li>
        {/each}
      </ul>
    </section>
    <aside>
      {#if home.upcoming.length}
        <h2>Upcoming</h2>
        <ul class="list">
          {#each home.upcoming as next (next.series)}
            <li><a href="/series/{next.series}">{next.title}</a> <span class="soft small">episode {next.number}, {when(next.at)}</span></li>
          {/each}
        </ul>
      {/if}
      <h2>Service</h2>
      <ul class="list small">
        <li>{home.series} series, {home.followed} followed, {home.open_jobs} in the queue</li>
        <li>Feeds read {read ? when(read) : 'not yet'}</li>
        <li>{bytes(home.free_bytes)} free for downloads</li>
        {#if home.engine?.device}<li>VPN on {home.engine.device}, port {home.engine.port}</li>{/if}
      </ul>
    </aside>
  </div>
{/if}

<style>
  .first { margin-top: 0; }
  ol { margin: 0; padding-left: 1.3rem; }
  .columns { display: grid; gap: 0 3rem; grid-template-columns: repeat(auto-fit, minmax(min(100%, 19rem), 1fr)); }
</style>
