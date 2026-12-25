<script lang="ts">
  import { get, picture, post } from '../lib/api'
  import { bytes, onDay, plural, when } from '../lib/format'
  import { live, Task } from '../lib/task.svelte'
  import { silent as silentSites, troubles as troublesOf } from '../lib/trouble'
  import type { Home, Job, Torrent, Upload } from '../lib/types'
  import Ghosts from '../parts/Ghosts.svelte'
  import Question from '../parts/Question.svelte'
  import Say from '../parts/Say.svelte'

  let home = $state<Home>()
  const load = async () => {
    home = await get<Home>('/home')
  }
  live(load, 15)

  let jobs = $state<Job[]>([])
  let torrents = $state<Torrent[]>([])
  let upload = $state<Upload | null>(null)
  let titles = $state<Record<string, string>>({})
  live(async () => {
    ;({ jobs, torrents, upload, titles } = await get<{ jobs: Job[]; torrents: Torrent[]; upload: Upload | null; titles: Record<string, string> }>('/jobs'))
  }, 5)
  const active = $derived(jobs.filter((job) => ['queued', 'downloading', 'uploading', 'held'].includes(job.state)))
  /** What is on the way, by series, and how much of it is where it goes next. */
  const coming = $derived.by(() => {
    const all = new Map<number, Job[]>()
    for (const job of active) all.set(job.files[0]?.series_id ?? 0, [...(all.get(job.files[0]?.series_id ?? 0) ?? []), job])
    return [...all].map(([id, own]) => {
      const state = ['held', 'uploading', 'downloading', 'queued'].find((state) => own.some((job) => job.state === state))!
      let [total, there] = [0, 0]
      for (const job of own) {
        const size = job.files.reduce((sum, file) => sum + file.size, 0)
        total += size
        if (state === 'uploading') for (const file of job.files) there += file.state === 'filed' ? file.size : upload?.job === job.id && upload.index === file.index ? Math.min(upload.sent, file.size) : 0
        else there += job.state === 'uploading' ? size : Math.min(torrents.find((one) => one.info_hash === job.info_hash)?.done ?? 0, size)
      }
      return { id, state, count: own.length, title: titles[id] ?? own[0].title, share: total ? there / total : 0 }
    })
  })
  /** What came lately, each series once with how much of it. */
  const arrived = $derived.by(() => {
    const all = new Map<number, { id: number; at: number; count: number; text: string }>()
    for (const event of home?.events ?? []) {
      if (event.kind !== 'filed' || event.series_id == null) continue
      const own = all.get(event.series_id)
      if (own) own.count += 1
      else all.set(event.series_id, { id: event.series_id, at: event.at, count: 1, text: event.text })
    }
    return [...all.values()].slice(0, 12)
  })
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

  /** Series with episodes that are played with something left out. */
  const silent = $derived([...new Map((home?.openings ?? []).map((gap) => [gap.series, gap.title]))])

  const poll = new Task()

  /** Read them all, and say so when a site did not answer. */
  const readNow = () => poll.run(async () => {
    await post('/poll')
    for (let round = 0; round < 60; round++) {
      await new Promise((done) => setTimeout(done, 1000))
      await load()
      if (!home?.reading) break
    }
    if (home?.reading) return 'Still reading. What is new shows up here.'
    const failed = silentSites(home!, 0)
    if (failed.length) throw new Error(failed.join(' '))
    return 'All feeds are read.'
  })
  const troubles = $derived(home ? troublesOf(home) : [])
  /** One sentence for who only wants to know whether there is something to do. */
  const summary = $derived.by(() => {
    if (!home || !home.followed || troubles.length) return ''
    const day = Date.now() / 1000 - 86_400
    const fresh = home.events.filter((event) => event.kind === 'filed' && event.at > day).length
    const asked = home.decisions.length + home.looked_back.length
    const next = home.upcoming[0]
    return [
      asked ? `${plural(asked, 'question')} for you below.` : 'All is well, nothing needs you.',
      fresh ? 'Something new came in the last day.' : 'Nothing new since yesterday.',
      next && `Next is ${next.title}, episode ${next.number}, ${onDay(next.at).replace(/^To/, 'to')}.`,
    ].filter(Boolean).join(' ')
  })
  const read = $derived(home?.feeds.map((feed) => feed.state.read_at ?? 0).reduce((a, b) => Math.max(a, b), 0))
  /** Everything about the service in one line, and only what is worth a word. */
  const service = $derived(
    home
      ? [
          home.engine?.device && home.engine.ready ? 'VPN is up' : '',
          read ? `feeds read ${when(read)}` : home.sources ? 'feeds not read yet' : '',
          home.free_bytes != null && `${bytes(home.free_bytes)} free`,
          `${home.followed} followed`,
          home.unread > 0 && `${plural(home.unread, 'video')} left to check for missing openings`,
        ].filter(Boolean).join(', ')
      : '',
  )
</script>

{#snippet cover(id: number, title: string)}
  <span class="cover"><span>{title.slice(0, 1)}</span><img src={picture(id)} alt="" loading="lazy" onerror={(event) => (event.currentTarget as HTMLElement).remove()} /></span>
{/snippet}

<div class="row spread">
  <h1>Home</h1>
  <div class="row">
    {#if service}<span class="soft small">{service.charAt(0).toUpperCase() + service.slice(1)}</span>{/if}
    <button
      disabled={poll.busy || home?.reading}
      onclick={readNow}
    >{poll.busy || home?.reading ? 'Reading feeds…' : 'Read feeds now'}</button>
  </div>
</div>
<Say task={poll} />
{#if summary}<p>{summary}</p>{/if}

{#if home}
  {#each home.decisions as decision (decision.id)}
    <Question {decision} answered={load} />
  {/each}
  {#each home.looked_back as one (one.series)}
    <p class="card row spread"><span><strong>{one.title}</strong>: the look back found {one.count} {one.count === 1 ? 'release' : 'releases'}{one.bytes ? `, ${bytes(one.bytes)}` : ''}</span><a class="button main" href="/series/{one.series}">Choose</a></p>
  {/each}
  {#if silent.length}
    <section class="card">
      <p>Episodes of {silent.length === 1 ? 'one series' : `${silent.length} series`} lack an opening or ending they are played with:</p>
      <p class="row">{#each silent as [id, title] (id)}<a class="button" href="/series/{id}">{title}</a>{/each}</p>
    </section>
  {/if}
  {#each troubles as trouble (trouble)}<p class="card warn">{trouble}</p>{/each}

  {#if steps.some(([done]) => !done)}
    <section class="card">
      <h2 class="first">Getting started</h2>
      <ol>{#each steps as [done, path, name] (name)}<li class={done ? 'soft' : ''}>{#if done}{name}, done{:else}<a href={path}>{name}</a>{/if}</li>{/each}</ol>
    </section>
  {/if}

  {#if coming.length}
    <div class="row spread head"><h2>On the way</h2><a class="small" href="/queue">Queue</a></div>
    <ul class="way">
      {#each coming.slice(0, 6) as one (one.id)}
        <li>
          <a class="card" href="/queue">
            {#if one.id}<span class="mini">{@render cover(one.id, one.title)}</span>{/if}
            <span class="grow">
              <strong>{one.title}</strong>
              <span class={one.state === 'held' ? 'warn small' : 'soft small'}>{doing[one.state]}{one.count > 1 ? `, ${one.count} downloads` : ''}{['downloading', 'uploading'].includes(one.state) ? `, ${Math.floor(one.share * 100)}%` : ''}</span>
              {#if ['downloading', 'uploading'].includes(one.state)}<progress value={one.share} max="1" aria-label="Done"></progress>{/if}
            </span>
          </a>
        </li>
      {/each}
    </ul>
    {#if coming.length > 6}<p><a href="/queue">{coming.length - 6} more in the queue</a></p>{/if}
  {/if}

  {#if arrived.length}
    <div class="head"><h2>Just arrived</h2></div>
    <ul class="shelf">
      {#each arrived as one (one.id)}
        {const title = $derived(titles[one.id] ?? one.text)}
        <li><a class="tile" href="/series/{one.id}">{@render cover(one.id, title)}<strong>{title}</strong><span class="small soft">{one.count > 1 ? `${one.count} files` : one.text.replace(title, '').replace(/^:/, '').trim() || 'New'}, {when(one.at)}</span></a></li>
      {/each}
    </ul>
  {/if}

  {#if home.upcoming.length}
    <div class="row spread head"><h2>Airing next</h2><a class="small" href="/discover?view=calendar">Calendar</a></div>
    <ul class="shelf">
      {#each home.upcoming as next (next.series)}
        {const day = $derived(onDay(next.at))}
        <li><a class="tile" href="/series/{next.series}">{@render cover(next.series, next.title)}<strong>{next.title}</strong><span class={['small', day.startsWith('Today') ? 'good' : 'soft']}>Episode {next.number}, {day.replace(/^To/, 'to')}</span></a></li>
      {/each}
    </ul>
  {/if}

  <details class="activity">
    <summary><h2>Everything that happened</h2></summary>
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
  </details>
{:else}
  <Ghosts shape="shelf" />
{/if}

<style>
  .first { margin-top: 0; }
  ol { margin: 0; padding-left: 1.3rem; }
  .head { margin: 1.8rem 0 0.6rem; }
  .head h2 { margin: 0; }
  .cover { position: relative; }
  .cover img { position: absolute; inset: 0; }
  .shelf strong { display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; font-size: 0.95rem; }
  .way { list-style: none; margin: 0; padding: 0; display: grid; gap: 0.6rem; grid-template-columns: repeat(auto-fill, minmax(min(100%, 19rem), 1fr)); }
  .way .card { display: flex; gap: 0.8rem; margin: 0; height: 100%; color: inherit; text-decoration: none; }
  .way .card:hover { border-color: var(--soft); }
  .way .grow { flex-basis: 0; display: grid; align-content: center; }
  .way strong { overflow-wrap: anywhere; }
  .mini { width: 3rem; flex: none; }
  .mini .cover { margin: 0; font-size: 1.4rem; border-radius: 4px; }
  .activity { margin-top: 1.8rem; }
  .activity h2 { display: inline; margin: 0; }
  .activity ul { margin-top: 0.6rem; }
</style>
