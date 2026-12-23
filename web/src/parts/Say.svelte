<script lang="ts">
  import type { Task } from '../lib/task.svelte'
  /** What went wrong. What went well is said by a toast. */
  let { task }: { task: Task } = $props()
</script>

<span role="alert">{#if task.error}<span class="bad">{task.error}</span>{/if}</span>
