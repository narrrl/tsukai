<script lang="ts">
  import { get, post, put } from '../lib/api'
  import { Task } from '../lib/task.svelte'
  import type { Kind, Settings, Source } from '../lib/types'
  import Choices from '../parts/Choices.svelte'
  import PresetForm from '../parts/PresetForm.svelte'
  import ProtonLogin from '../parts/ProtonLogin.svelte'
  import Roots from '../parts/Roots.svelte'
  import Say from '../parts/Say.svelte'
  import SeedingForm from '../parts/SeedingForm.svelte'

  let settings = $state<Settings>()
  let mail = $state(false)
  let version = $state('')
  /** The day of the last copy in Drive. */
  let inDrive = $state<string | null>(null)
  let signIns = $state(0)
  const saving = new Task()
  const testing = new Task()
  const finding = new Task()
  let pasted = $state('')
  let pastedKind = $state<Kind>('anime')
  let titles = $state<string[]>([])
  saving.run(async () => {
    const all = await get<{ settings: Settings; mail: boolean; version: string; in_drive: string | null }>('/settings')
    ;({ settings, mail, version, in_drive: inDrive } = all)
  })
  const save = () => saving.run(async () => {
    await put('/settings', settings)
    return 'Saved.'
  })
  const find = () => finding.run(async () => {
    titles = []
    const found = await post<{ source: Source; titles: string[] }>('/sources/find', { address: pasted, kind: pastedKind })
    if (settings!.sources.some((one) => one.url === found.source.url)) return 'You have this source already.'
    await post('/sources', found.source)
    settings!.sources.push(found.source)
    titles = found.titles
    pasted = ''
    return `${found.source.name} is added. The latest there:`
  })
</script>

<h1>Settings</h1>
<h2>Proton</h2>
<ProtonLogin changed={() => signIns++} />
<h2>Libraries</h2>
{#key signIns}<Roots />{/key}

{#if settings}
  <form onsubmit={(event) => { event.preventDefault(); save() }}>
    <h2>Sources</h2>
    <p class="soft">Where releases are searched for. Paste the address of a site and Tsukai finds its feed. Only use sources you are allowed to download from.</p>
    <div class="row add">
      <input bind:value={pasted} aria-label="Address of a site" placeholder="https://example.org" onkeydown={(event) => { if (event.key === 'Enter') { event.preventDefault(); if (pasted.trim()) find() } }} />
      <Choices label="For" bind:value={pastedKind} options={[['anime', 'Anime'], ['manga', 'Manga']]} />
      <button type="button" disabled={finding.busy || !pasted.trim()} onclick={find}>{finding.busy ? 'Looking for its feed…' : 'Add'}</button>
    </div>
    <Say task={finding} />
    {#if titles.length}<ul class="soft small">{#each titles as title (title)}<li class="name">{title}</li>{/each}</ul>{/if}
    {#each settings.sources as source, at (at)}
      <details class="source">
        <summary><strong>{source.name || 'New source'}</strong> for {source.kind}</summary>
        <div class="fields">
          <label><span>Name</span><input bind:value={source.name} required /></label>
          <label><span>For</span><select bind:value={source.kind}><option value="anime">Anime</option><option value="manga">Manga</option></select></label>
          <label class="wide"><span>Address of its search feed, with {'{query}'} where the words go</span><input bind:value={source.url} required /></label>
          <div class="wide"><button type="button" class="link small" onclick={() => settings!.sources.splice(at, 1)}>Remove source</button> <span class="soft small">Save the settings to keep changes.</span></div>
        </div>
      </details>
    {/each}

    <h2>Downloads</h2>
    <div class="fields">
      <label><span>Read feeds every, in minutes</span><input type="number" min="5" max="1440" bind:value={settings.poll_minutes} required /></label>
      <label><span>Check the library every, in minutes</span><input type="number" min="5" max="10080" bind:value={settings.scan_minutes} required /></label>
      <label><span>Always leave free, in GB</span><input type="number" min="0" value={Math.round(settings.min_free_bytes / 1e9)} oninput={(event) => (settings!.min_free_bytes = Number(event.currentTarget.value) * 1e9)} required /></label>
      <SeedingForm bind:value={() => settings!.seeding, (value) => { if (value) settings!.seeding = value }} />
    </div>

    <h2>New shows</h2>
    <p class="soft">Who may start a show you follow before its first episode. The first of them with a good release is followed from then on. It can be changed for each show.</p>
    <PresetForm bind:value={settings.first} />

    <h2>Mail</h2>
    {#if mail}
      <div class="fields">
        <label>
          <span>Mail about new files</span>
          <select bind:value={settings.digest}><option value="each">As they arrive</option><option value="daily">Once a day</option><option value="never">Never</option></select>
        </label>
        {#if settings.digest === 'daily'}<label><span>At, hour of the day</span><input type="number" min="0" max="23" bind:value={settings.digest_hour} required /></label>{/if}
        <label><span>Tell me when a group is quiet for, in days (0 for never)</span><input type="number" min="0" bind:value={settings.late_days} required /></label>
        <label><span>VPN key runs out on</span><input type="date" value={settings.vpn_key_expires ?? ''} oninput={(event) => (settings!.vpn_key_expires = event.currentTarget.value || null)} /></label>
      </div>
      <p class="soft small">Questions and problems are always sent at once.</p>
      <div class="row"><button type="button" disabled={testing.busy} onclick={() => testing.run(async () => { await post('/settings/mail'); return 'Sent.' })}>Send a test mail</button><Say task={testing} /></div>
    {:else}
      <p class="soft">No mail server is set up. Add a <code>[mail]</code> section to <code>tsukai.toml</code> and restart.</p>
    {/if}

    <h2>Titles and covers</h2>
    <label class="tick"><input type="checkbox" bind:checked={settings.anilist} /><span>Look series up on AniList. This sends the titles in your library to AniList.</span></label>
    <label class="tick"><input type="checkbox" bind:checked={settings.numbering} disabled={!settings.anilist} /><span>Look up at ani.zip how television numbers their episodes, which most groups go by. This sends the AniList numbers of your shows to ani.zip.</span></label>

    <h2>Backup</h2>
    <p class="soft">Tsukai copies its database once a day and keeps a week of copies beside it. That does not help when the disk fails, so keep one elsewhere too.</p>
    <label class="tick"><input type="checkbox" bind:checked={settings.drive_backup} /><span>Put a copy into the folder “Tsukai backups” of your Drive once a week. The last four are kept, older ones go to Drive’s trash.{#if settings.drive_backup && inDrive}<span class="soft small">{' '}The last one is from {new Date(inDrive).toLocaleDateString(undefined, { dateStyle: 'medium' })}.</span>{/if}</span></label>
    <p><a href="/api/backup" download>Download a copy</a></p>
    <p class="soft small">A copy holds your follows, settings and history, with the addresses of your sources and any key in them, so keep it private. Your Proton session, the password of this page and its logins are not in it.</p>
    <div class="row save"><button class="main" disabled={saving.busy}>Save settings</button><Say task={saving} /></div>
  </form>
  <p class="soft small">Tsukai {version}</p>
{:else}
  <Say task={saving} />
{/if}

<style>
  .add input { flex: 1 1 14rem; width: auto; }
  .source { margin: 0.8rem 0; }
  .source .fields { margin: 0.6rem 0 0 1rem; }
  .save { margin-top: 2rem; }
</style>
