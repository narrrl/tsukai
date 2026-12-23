<script lang="ts" generics="T extends string | number">
  let { value = $bindable(), options, label }: { value: T; options: [T, string][]; label: string } = $props()
</script>

<div class="choices" role="group" aria-label={label}>
  {#each options as [key, name] (key)}
    <button type="button" aria-pressed={value === key} onclick={() => (value = key)}>{name}</button>
  {/each}
</div>
