<script lang="ts">
  import { codecs } from '../lib/format'
  import { words } from '../lib/rule'
  import type { Preset } from '../lib/types'

  /** Who may start a show, and in which versions. */
  let { value = $bindable(), needed = false }: { value: Preset; needed?: boolean } = $props()

  type Codec = Preset['codecs'][number]
  const order: Codec[] = ['hevc', 'av1', 'avc']
  const tick = (codec: Codec, on: boolean) => {
    value.codecs = order.filter((one) => (one === codec ? on : value.codecs.includes(one)))
  }
</script>

<div class="fields">
  <label class="wide">
    <span>Groups, the best first, with commas between</span>
    <input value={value.groups.join(', ')} onchange={(event) => (value.groups = words(event.currentTarget.value))} required={needed} autocomplete="off" />
  </label>
  <label>
    <span>Picture</span>
    <select value={value.min_height ?? ''} onchange={(event) => (value.min_height = Number(event.currentTarget.value) || null)}>
      <option value="">Any</option>
      {#each [720, 1080, 2160] as height (height)}<option value={height}>{height}p or more</option>{/each}
    </select>
  </label>
  <label><span>Wait for a group higher on the list, in hours (0 takes the first)</span><input type="number" min="0" max="336" bind:value={value.wait_hours} required /></label>
  <div class="wide">
    <span class="small soft">Codec</span>
    <div class="row">
      {#each order as codec (codec)}<label class="tick"><input type="checkbox" checked={value.codecs.includes(codec)} onchange={(event) => tick(codec, event.currentTarget.checked)} /><span>{codecs[codec]}</span></label>{/each}
      <span class="soft small">{value.codecs.length ? 'A release that does not name its codec is left out.' : 'None chosen, so any will do.'}</span>
    </div>
  </div>
</div>
