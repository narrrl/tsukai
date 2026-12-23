<script lang="ts">
  import type { Task } from '../lib/task.svelte'
  let { task }: { task: Task } = $props()
</script>

<span role="status">
  {#if task.error}<span class="bad">{task.error}</span>{:else if task.done}<span class="good">{task.done}</span>{/if}
</span>
