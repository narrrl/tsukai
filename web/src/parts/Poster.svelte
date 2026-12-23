<script lang="ts">
  import { post } from '../lib/api'
  import { forget } from '../lib/cache'
  import { formats, when } from '../lib/format'
  import { toast } from '../lib/toast.svelte'
  import type { Found, Kind } from '../lib/types'
  import Icon from './Icon.svelte'

  /** One title: its picture, what it is, and a mark to come back to it. */
  let { one = $bindable(), kind, note, changed }: { one: Found; kind: Kind; note?: string; changed?: () => void } = $props()

  const id = $derived(one.meta.anilist_id)
  const about = $derived(
    note ?? (one.meta.next ? `Episode ${one.meta.next[0]} ${when(one.meta.next[1])}`
      : [one.meta.year, one.format && formats[one.format], one.meta.count && one.meta.count > 1 && `${one.meta.count} ${kind === 'anime' ? 'ep.' : 'ch.'}`].filter(Boolean).join(', ')),
  )
  let busy = $state(false)
  async function save() {
    busy = true
    try {
      if (one.saved) await post('/saved/remove', { kind, id })
      else await post('/saved', { ...one, kind })
      one.saved = !one.saved
      forget()
      toast(one.saved ? 'Saved for later.' : 'No longer saved.')
      changed?.()
    } catch (error) {
      toast(error instanceof Error ? error.message : String(error))
    }
    busy = false
  }
</script>

<a class="tile" href="/title/{kind}/{id}" title={one.title}>
  <span class="cover">
    {#if one.meta.cover}<img src={one.meta.cover} alt="" loading="lazy" />{:else}<span>{one.title.slice(0, 1)}</span>{/if}
    {#if one.score}<span class="score">{one.score}%</span>{/if}
    {#if one.series}<span class="own">In your library</span>{/if}
  </span>
  <strong>{one.title}</strong>
  <span class="small soft">{about}</span>
</a>
{#if !one.series}
  <button class={{ mark: true, on: one.saved }} disabled={busy} aria-pressed={one.saved} aria-label="Save {one.title} for later" title={one.saved ? 'Saved for later' : 'Save for later'} onclick={save}><Icon name="save" size={18} /></button>
{/if}

<style>
  .tile .cover { position: relative; }
  .tile strong { display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; font-size: 0.95rem; }
  .score, .own { position: absolute; font-size: 0.75rem; font-weight: 600; line-height: 1.5; padding: 0 0.4rem; border-radius: 4px; background: rgb(20 18 16 / 0.8); color: #fff; }
  .score { left: 0.35rem; top: 0.35rem; }
  .own { left: 0.35rem; bottom: 0.35rem; background: #2f6a3d; }
  .mark { position: absolute; top: 0.3rem; right: 0.3rem; display: grid; place-items: center; width: 2rem; height: 2rem; padding: 0; border: 0; border-radius: 50%; background: rgb(20 18 16 / 0.72); color: #fff; }
  .mark.on { background: var(--accent); color: var(--on-accent); }
  .mark.on :global(path) { fill: currentColor; }
</style>
