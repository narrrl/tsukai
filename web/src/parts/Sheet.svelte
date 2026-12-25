<script lang="ts">
  import type { Snippet } from 'svelte'

  /** A question above the page, wherever that is scrolled to. */
  let { name, close, children }: { name: string; close: () => void; children: Snippet } = $props()

  const open = (dialog: HTMLDialogElement) => {
    dialog.showModal()
    return () => dialog.close()
  }
</script>

<dialog {@attach open} aria-label={name} oncancel={(event) => { event.preventDefault(); close() }}>
  <h2>{name}</h2>
  {@render children()}
</dialog>

<style>
  dialog { width: min(38rem, calc(100vw - 2rem)); max-height: calc(100dvh - 4rem); overflow-y: auto; overscroll-behavior: contain; padding: 1.2rem; color: var(--ink); background: var(--card); border: 1px solid var(--line); border-radius: var(--radius); box-shadow: 0 12px 48px rgb(0 0 0 / 0.3); }
  dialog::backdrop { background: rgb(0 0 0 / 0.45); }
  h2 { margin-top: 0; }
</style>
