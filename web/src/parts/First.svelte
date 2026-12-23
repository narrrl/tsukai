<script lang="ts">
  import { get, post } from '../lib/api'
  import { forget } from '../lib/cache'
  import { onDay, wanted } from '../lib/format'
  import { go } from '../lib/route.svelte'
  import { Task } from '../lib/task.svelte'
  import type { Found, Preset, Root } from '../lib/types'
  import Ghosts from './Ghosts.svelte'
  import PresetForm from './PresetForm.svelte'
  import Say from './Say.svelte'

  /** Follow a show from its first episode, before anybody has released it. */
  let { one, roots, close }: { one: Found; roots: Root[]; close: () => void } = $props()

  interface Prospect { folder: string; season: number | null; into: [number, string] | null; known: string | null; preset: Preset; waiting: number | null }
  let prospect = $state<Prospect>()
  // svelte-ignore state_referenced_locally
  let root = $state(roots[0].id)
  let open = $state(false)
  const looking = new Task()
  looking.run(async () => {
    prospect = await get<Prospect>(`/upcoming/${one.meta.anilist_id}`)
    open = !prospect.preset.groups.length
  })
  const following = new Task()
  const follow = () => following.run(async () => {
    const id = await post<number>(`/upcoming/${one.meta.anilist_id}`, { root_id: root, folder: prospect!.folder, preset: prospect!.preset })
    forget()
    go(`/series/${id}`)
  })
  const next = $derived(one.meta.next?.[0] === 1 ? onDay(one.meta.next[1]).replace(/^To/, 'to') : undefined)
</script>

<div class="row spread"><h2>Follow from episode 1</h2><button class="link" onclick={close}>Close</button></div>
{#if prospect?.waiting}
  <p>You follow it already. <a href="/series/{prospect.waiting}">Open its page</a></p>
{:else if prospect}
  <form onsubmit={(event) => { event.preventDefault(); follow() }}>
    <p>
      {next ? `Episode 1 airs ${next}.` : one.meta.status === 'NOT_YET_RELEASED' ? 'Nobody knows the day yet. It is looked up until there is one.' : 'It has begun.'}
      The first good release decides, and only that group and version is taken from then on.
    </p>
    {#if prospect.preset.groups.length && !open}
      <p><strong>{wanted(prospect.preset)}</strong> <button type="button" class="link small" onclick={() => (open = true)}>Change</button></p>
    {:else}
      <PresetForm bind:value={prospect.preset} needed />
      <p class="soft small">Your usual groups are kept under <a href="/settings">Settings</a>.</p>
    {/if}
    {#if prospect.known}<p class="soft small">The season before is from {prospect.known}, so it comes first.</p>{/if}
    {#if prospect.into}
      <p class="soft small">It goes into {prospect.into[1]}{prospect.season ? `, as season ${prospect.season}` : ''}.</p>
    {:else}
      <div class="fields place">
        <label><span>Folder name</span><input bind:value={prospect.folder} required /></label>
        {#if roots.length > 1}<label><span>Library</span><select bind:value={root}>{#each roots as own (own.id)}<option value={own.id}>{own.name}</option>{/each}</select></label>{/if}
      </div>
    {/if}
    <div class="row go"><button class="main" disabled={following.busy}>{following.busy ? 'Setting it up…' : 'Follow'}</button><Say task={following} /></div>
  </form>
{:else if looking.error}
  <Say task={looking} />
{:else}
  <Ghosts shape="rows" count={2} />
{/if}

<style>
  h2 { margin: 0; }
  .place, .go { margin-top: 1rem; }
</style>
