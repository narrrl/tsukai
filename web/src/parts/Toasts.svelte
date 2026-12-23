<script lang="ts">
  import { toasts } from '../lib/toast.svelte'
</script>

<div class="toasts" role="status">
  {#each toasts as one (one.id)}<p>{one.text}</p>{/each}
</div>

<style>
  .toasts { position: fixed; z-index: 30; left: 50%; bottom: calc(var(--below) + 1rem); transform: translateX(-50%); display: grid; gap: 0.4rem; width: max-content; max-width: min(92vw, 34rem); pointer-events: none; }
  p { margin: 0; padding: 0.6rem 1rem; border-radius: var(--radius); background: var(--ink); color: var(--paper); box-shadow: 0 4px 18px rgb(0 0 0 / 0.25); overflow-wrap: anywhere; animation: rise 0.18s ease-out; }
  @keyframes rise { from { opacity: 0; transform: translateY(0.5rem); } }
</style>
