<script lang="ts">
  import type { Found, Kind } from '../lib/types'
  import Poster from './Poster.svelte'

  /** Titles in one row, to be moved sideways. */
  let { name, titles = $bindable(), kind, all, note }: {
    name: string
    titles: (Found & { kind?: Kind })[]
    kind: Kind
    /** Where the rest of them is. */
    all?: string
    note?: (one: Found) => string | undefined
  } = $props()
</script>

<section>
  <div class="row spread head"><h2>{name}</h2>{#if all}<a class="small" href={all}>Show all</a>{/if}</div>
  <ul class="shelf">
    {#each titles as one, at}<li><Poster bind:one={titles[at]} kind={one.kind ?? kind} note={note?.(one)} /></li>{/each}
  </ul>
</section>

<style>
  .head { margin: 1.8rem 0 0.6rem; }
  .head h2 { margin: 0; }
</style>
