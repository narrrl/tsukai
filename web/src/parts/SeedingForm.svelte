<script lang="ts">
  import type { Seeding } from '../lib/types'

  let { value = $bindable(), inherit = false }: { value: Seeding | null; inherit?: boolean } = $props()

  function choose(mode: string) {
    if (mode === 'inherit') value = null
    else if (mode === 'none') value = { mode }
    else if (mode === 'disk_budget') value = { mode, bytes: 50e9 }
    else value = { mode: 'ratio_or_time', ratio: 1, days: 7 }
  }
</script>

<label>
  <span>Seeding</span>
  <select value={value?.mode ?? 'inherit'} onchange={(event) => choose(event.currentTarget.value)}>
    {#if inherit}<option value="inherit">As set under Settings</option>{/if}
    <option value="ratio_or_time">Until a ratio or a time</option>
    <option value="disk_budget">While there is room</option>
    <option value="none">Not at all</option>
  </select>
</label>
{#if value?.mode === 'ratio_or_time'}
  <label><span>Ratio</span><input type="number" min="0" step="0.1" bind:value={value.ratio} /></label>
  <label><span>Days at most</span><input type="number" min="0" bind:value={value.days} /></label>
{:else if value?.mode === 'disk_budget'}
  <label>
    <span>Room for seeding, in GB</span>
    <input
      type="number" min="1" value={(value.bytes ?? 0) / 1e9}
      oninput={(event) => { if (value) value.bytes = Math.round(Number(event.currentTarget.value) * 1e9) }}
    />
  </label>
{/if}
