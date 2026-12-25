<script lang="ts">
  import { get, post } from './lib/api'
  import { closeMenus } from './lib/menu'
  import { onclick, route } from './lib/route.svelte'
  import { session } from './lib/session.svelte'
  import { Task } from './lib/task.svelte'
  import Icon from './parts/Icon.svelte'
  import Say from './parts/Say.svelte'
  import Search from './parts/Search.svelte'
  import Toasts from './parts/Toasts.svelte'
  import Discover from './pages/Discover.svelte'
  import Home from './pages/Home.svelte'
  import Library from './pages/Library.svelte'
  import Login from './pages/Login.svelte'
  import Queue from './pages/Queue.svelte'
  import Review from './pages/Review.svelte'
  import Series from './pages/Series.svelte'
  import Settings from './pages/Settings.svelte'
  import Title from './pages/Title.svelte'

  const start = new Task()
  start.run(async () => {
    const now = await get<{ setup: boolean; signed_in: boolean }>('/session')
    session.setup = now.setup
    session.signedIn = now.signed_in
    session.known = true
  })

  const pages = [
    ['/', 'Home', 'home'],
    ['/library', 'Library', 'library'],
    ['/discover', 'Discover', 'discover'],
    ['/queue', 'Queue', 'queue'],
    ['/settings', 'Settings', 'settings'],
  ] as const
  const series = $derived(route.path.match(/^\/series\/(\d+)$/)?.[1])
  const entry = $derived(route.path.match(/^\/add\/(\d+)$/)?.[1])
  const title = $derived(route.path.match(/^\/title\/(anime|manga)\/(\d+)$/))
  const here = (path: string) =>
    route.path === path ||
    (path === '/library' && (!!series || ['/review', '/collection', '/other'].includes(route.path))) ||
    (path === '/discover' && (!!title || !!entry || route.path === '/add'))

  let searching = $state(false)
  function onkeydown(event: KeyboardEvent) {
    closeMenus(event)
    const typing = (event.target as Element).closest?.('input, textarea, select, [contenteditable]')
    if (!session.signedIn || typing || event.altKey) return
    if ((event.key === '/' && !event.ctrlKey && !event.metaKey) || (event.key === 'k' && (event.ctrlKey || event.metaKey))) {
      event.preventDefault()
      searching = true
    }
  }

  async function leave() {
    await post('/logout')
    session.signedIn = false
  }
</script>

<svelte:document {onclick} {onkeydown} onpointerdown={closeMenus} />
<Toasts />

{#if !session.known}
  <main><Say task={start} /></main>
{:else if !session.signedIn}
  <Login />
{:else}
  <header>
    <a class="mark" href="/"><img src="/icon.svg" alt="" width="28" height="28" />Tsukai</a>
    <nav aria-label="Pages">
      {#each pages as [path, name, icon] (path)}
        <a href={path} aria-current={here(path) ? 'page' : undefined}><span class="icon"><Icon name={icon} /></span>{name}</a>
      {/each}
    </nav>
    <button class="find" onclick={() => (searching = true)}><Icon name="search" size={18} /><span class="wide">Search</span> <kbd>/</kbd></button>
    <button class="link small" onclick={leave}>Sign out</button>
  </header>
  {#if searching}<Search close={() => (searching = false)} />{/if}
  {#if session.updated}
    <p class="updated" role="status">Tsukai was updated. This page is still the old one. <button class="main" onclick={() => location.reload()}>Reload</button></p>
  {/if}
  <main>
    {#if series}
      {#key series}<Series id={Number(series)} />{/key}
    {:else if ['/library', '/collection', '/other'].includes(route.path)}
      <Library />
    {:else if title}
      {#key route.path}<Title kind={title[1] as 'anime' | 'manga'} id={Number(title[2])} />{/key}
    {:else if entry}
      {#key entry}<Title kind="anime" id={Number(entry)} getting />{/key}
    {:else if route.path === '/discover' || route.path === '/add'}
      <Discover />
    {:else if route.path === '/review'}
      <Review />
    {:else if route.path === '/queue'}
      <Queue />
    {:else if route.path === '/settings'}
      <Settings />
    {:else if route.path === '/'}
      <Home />
    {:else}
      <h1>There is no such page</h1>
      <p><a href="/">Go home</a></p>
    {/if}
  </main>
{/if}

<style>
  header { display: flex; gap: 0.4rem 1.5rem; align-items: center; padding: 0.7rem 1.2rem; border-bottom: 1px solid var(--line); }
  .mark { display: flex; gap: 0.5rem; align-items: center; font-weight: 700; color: inherit; text-decoration: none; }
  nav { display: flex; flex: 1; gap: 1.1rem; }
  nav a { color: var(--soft); text-decoration: none; padding: 0.25rem 0; border-bottom: 2px solid transparent; }
  nav a:hover { color: var(--ink); }
  nav a[aria-current] { color: var(--ink); border-color: var(--accent); }
  .icon { display: none; }
  .find { display: flex; gap: 0.4rem; align-items: center; color: var(--soft); padding: 0.3rem 0.6rem; }
  kbd { font: inherit; font-size: 0.75rem; border: 1px solid var(--line); border-radius: 4px; padding: 0 0.35rem; }
  .updated { position: sticky; top: 0; z-index: 25; display: flex; flex-wrap: wrap; gap: 0.5rem 1rem; align-items: center; justify-content: center; margin: 0; padding: 0.6rem 1.2rem; background: var(--card); border-bottom: 1px solid var(--accent); }
  main { max-width: 68rem; margin: 0 auto; padding: 1.6rem 1.2rem calc(4rem + var(--below)); }
  @media (max-width: 44rem) {
    header { justify-content: space-between; }
    .find { margin-left: auto; }
    .wide, kbd { display: none; }
    nav { position: fixed; z-index: 20; inset: auto 0 0; gap: 0; justify-content: space-around; background: var(--card); border-top: 1px solid var(--line); padding-bottom: env(safe-area-inset-bottom); }
    nav a { flex: 1; display: grid; justify-items: center; gap: 0.1rem; padding: 0.45rem 0 0.4rem; font-size: 0.72rem; border: 0; }
    nav a[aria-current] { color: var(--accent); }
    .icon { display: block; height: 1.4rem; }
  }
</style>
