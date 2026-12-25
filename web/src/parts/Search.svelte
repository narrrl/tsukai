<script lang="ts">
  import { get, picture } from '../lib/api'
  import { begins, called } from '../lib/names'
  import { go } from '../lib/route.svelte'
  import type { Tile } from '../lib/types'

  /** From anywhere to a series, a page or a search on AniList. */
  let { close }: { close: () => void } = $props()

  let dialog: HTMLDialogElement
  let words = $state('')
  let tiles = $state<Tile[]>([])
  let at = $state(0)
  get<Tile[]>('/series').then((all) => (tiles = all)).catch(() => {})
  $effect(() => dialog.showModal())

  const pages: [string, string][] = [['Home', '/'], ['Library', '/library'], ['Seasons and gaps', '/collection'], ['Other', '/other'], ['Follow your library', '/review'], ['Discover', '/discover'], ['Calendar', '/discover?view=calendar'], ['Saved', '/discover?view=saved'], ['Queue', '/queue'], ['Settings', '/settings']]
  const hits = $derived.by(() => {
    const own = words.trim()
    const first = (text: string) => Number(!begins(text, own))
    const series = own
      ? tiles.flatMap((one) => { const name = called(one, own); return name ? [{ one, name }] : [] })
          .sort((a, b) => Number(a.name !== a.one.title) - Number(b.name !== b.one.title) || first(a.name) - first(b.name) || a.one.title.localeCompare(b.one.title)).slice(0, 7)
      : []
    const kinds = new Set(tiles.map((one) => one.kind))
    return [
      ...series.map(({ one, name }) => ({ name: one.title, about: name !== one.title ? name : { anime: 'Anime', manga: 'Manga', other: 'Other' }[one.kind], href: `/series/${one.id}`, cover: one.cover ? picture(one.id) : '' })),
      ...pages.filter(([title]) => called({ title }, own)).slice(0, own ? 3 : 9).map(([name, href]) => ({ name, about: 'Page', href, cover: '' })),
      ...(own ? (['anime', 'manga'] as const).filter((kind) => !kinds.size || kinds.has(kind)).map((kind) => ({ name: `Look for “${own}”`, about: `New ${kind}`, href: `/discover?kind=${kind}&query=${encodeURIComponent(own)}`, cover: '' })) : []),
    ]
  })
  $effect(() => {
    void words
    at = 0
  })
  function open(href: string) {
    dialog.close()
    go(href)
  }
  function onkeydown(event: KeyboardEvent) {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key]
    if (step && hits.length) {
      event.preventDefault()
      at = (at + step + hits.length) % hits.length
      document.getElementById(`hit-${at}`)?.scrollIntoView({ block: 'nearest' })
    } else if (event.key === 'Enter' && hits[at]) {
      event.preventDefault()
      open(hits[at].href)
    }
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
<dialog bind:this={dialog} onclose={close} onclick={(event) => { if (event.target === dialog) dialog.close() }} aria-label="Search">
  <!-- svelte-ignore a11y_autofocus -->
  <input type="search" bind:value={words} {onkeydown} autofocus placeholder="A series, a page, or something new" aria-label="Search" role="combobox" aria-expanded="true" aria-controls="hits" aria-activedescendant="hit-{at}" />
  <div id="hits" role="listbox" aria-label="Results">
    {#each hits as one, place}
      <button id="hit-{place}" role="option" aria-selected={at === place} tabindex="-1" onpointermove={() => (at = place)} onclick={() => open(one.href)}>
        {#if one.cover}<img class="thumb" src={one.cover} alt="" />{/if}
        <span class="grow name">{one.name}</span><span class="soft small">{one.about}</span>
      </button>
    {/each}
  </div>
</dialog>

<style>
  dialog { width: min(36rem, 94vw); margin: 10vh auto auto; padding: 0; border: 1px solid var(--line); border-radius: 12px; background: var(--card); color: var(--ink); box-shadow: 0 16px 60px rgb(0 0 0 / 0.35); overflow: hidden; }
  dialog::backdrop { background: rgb(0 0 0 / 0.45); }
  dialog input { border: 0 !important; border-bottom: 1px solid var(--line) !important; border-radius: 0 !important; padding: 0.9rem 1rem !important; font-size: 1.05rem; outline: 0; }
  #hits { max-height: 60vh; overflow-y: auto; padding: 0.4rem; }
  #hits button { display: flex; width: 100%; gap: 0.7rem; align-items: center; text-align: left; border: 0; background: none; padding: 0.45rem 0.6rem; border-radius: 6px; }
  #hits button[aria-selected='true'] { background: var(--line); }
  #hits .thumb { width: 1.9rem; }
</style>
