<script lang="ts">
  /** Empty shapes in the place of what is still being loaded. */
  let { count = 12, shape = 'tiles' }: { count?: number; shape?: 'tiles' | 'shelf' | 'rows' } = $props()
</script>

<div class={{ ghosts: true, tiles: shape === 'tiles', shelf: shape === 'shelf' }} role="status" aria-label="Loading">
  {#each { length: count } as _, at (at)}
    {#if shape === 'rows'}<span class="line"></span>{:else}<span><span class="cover"></span><span class="line"></span></span>{/if}
  {/each}
</div>

<style>
  .ghosts { overflow: hidden; }
  .ghosts:not(.tiles, .shelf) { display: grid; gap: 0.7rem; }
  .cover, .line { display: block; background: var(--line); border-radius: var(--radius); animation: breathe 1.4s ease-in-out infinite; }
  .line { height: 0.9rem; width: 70%; }
  .ghosts:not(.tiles, .shelf) .line { height: 3rem; width: 100%; }
  @keyframes breathe { 50% { opacity: 0.45; } }
  @media (prefers-reduced-motion: reduce) { .cover, .line { animation: none; } }
</style>
