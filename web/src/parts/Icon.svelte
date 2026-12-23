<script lang="ts">
  let { name, size = 22 }: { name: keyof typeof shapes; size?: number } = $props()
</script>

<script lang="ts" module>
  const shapes = {
    home: 'M4 11.5 12 4l8 7.5M6.5 10v9.5h11V10',
    library: 'M5 4.5v15M9.5 4.5v15M14 5l4.5 14.5',
    discover: 'M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17Zm3.6 4.9-2.1 5.1-5.1 2.1 2.1-5.1 5.1-2.1Z',
    queue: 'M12 4v10.5m0 0 4-4m-4 4-4-4M5 19.5h14',
    settings: 'M4 7.5h9m5 0h2M4 16.5h2m5 0h9M15.5 5v5M8.5 14v5',
    search: 'M10.5 4.5a6 6 0 1 0 0 12 6 6 0 0 0 0-12Zm4.4 10.4 5 5',
    save: 'M6.5 4.5h11v15L12 15.3 6.5 19.5v-15Z',
    more: 'M5.5 12h.01M12 12h.01M18.5 12h.01',
  }
</script>

<svg viewBox="0 0 24 24" width={size} height={size} fill="none" stroke="currentColor" stroke-width={name === 'more' ? 2.6 : 1.7} stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d={shapes[name]} /></svg>
