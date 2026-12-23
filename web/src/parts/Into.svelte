<script lang="ts">
  import { get } from '../lib/api'
  import type { NewSeries, Root, Tile } from '../lib/types'

  /** Choose a folder of a library for anything else by its name, new or not. */
  let { value = $bindable(), folders }: { value: NewSeries; folders: Tile[] } = $props()
  const own = $props.id()
  let roots = $state<Root[]>([])
  get<Root[]>('/roots').then((all) => {
    roots = all.filter((one) => one.kind === 'other')
    if (!value.root_id && roots.length) value.root_id = roots[0].id
  }).catch(() => {})
  const known = $derived(folders.some((one) => one.root_id === value.root_id && one.title.toLowerCase() === value.title.trim().toLowerCase()))
</script>

<label>
  <span>Folder{value.title.trim() ? (known ? ', which is there already' : ', which will be new') : ''}</span>
  <input bind:value={value.title} list="{own}-folders" placeholder="A name for what goes together" required />
  <datalist id="{own}-folders">{#each folders.filter((one) => one.root_id === value.root_id) as one (one.id)}<option value={one.title}></option>{/each}</datalist>
</label>
{#if roots.length > 1}
  <label><span>Library</span><select bind:value={value.root_id}>{#each roots as root (root.id)}<option value={root.id}>{root.name}</option>{/each}</select></label>
{/if}
