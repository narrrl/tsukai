<script module lang="ts">
  import type { Edition } from '../lib/types'

  /** One way something is put out. */
  export interface Way { edition: Edition; height: number | null }
  /** What it has to be. Empty is anything. */
  export type Wish = { medium: string; audio: string; codec: string; height: string }
  export const any = (): Wish => ({ medium: '', audio: '', codec: '', height: '' })
  const parts = (way: Way): Wish => ({ medium: way.edition.medium ?? '', audio: way.edition.audio ?? '', codec: way.edition.codec ?? '', height: way.height ? `${way.height}` : '' })
  export function passes(way: Way, wish: Wish): boolean {
    const own = parts(way)
    return (Object.keys(wish) as (keyof Wish)[]).every((key) => !wish[key] || wish[key] === own[key])
  }
</script>

<script lang="ts">
  import { codecs, mediums, sounds } from '../lib/format'

  /** Leaves only releases of one kind, by what there is among them. */
  let { ways, wish = $bindable() }: { ways: Way[]; wish: Wish } = $props()

  const names: Record<keyof Wish, [string, (key: string) => string]> = {
    medium: ['Any source', (key) => mediums[key as keyof typeof mediums]],
    audio: ['Any sound', (key) => sounds[key as keyof typeof sounds]],
    height: ['Any resolution', (key) => `${key}p`],
    codec: ['Any codec', (key) => codecs[key as keyof typeof codecs]],
  }
  const found = $derived((Object.keys(names) as (keyof Wish)[]).map((key) => {
    const all = [...new Set(ways.map((way) => parts(way)[key]))].filter(Boolean)
    return { key, all: all.sort((a, b) => b.localeCompare(a, 'en', { numeric: true })) }
  }).filter(({ key, all }) => all.length > 1 || wish[key]))
</script>

{#if found.length}
  <div class="row sieve">
    {#each found as { key, all } (key)}
      <select aria-label={names[key][0]} value={wish[key]} onchange={(event) => (wish = { ...wish, [key]: event.currentTarget.value })}>
        <option value="">{names[key][0]}</option>
        {#each all as one (one)}<option value={one}>{names[key][1](one)}</option>{/each}
      </select>
    {/each}
  </div>
{/if}

<style>
  .sieve { margin: 0.7rem 0; }
  select { width: auto; max-width: 100%; }
</style>
