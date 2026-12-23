<script lang="ts">
  import { get, post } from './lib/api'
  import { onclick, route } from './lib/route.svelte'
  import { session } from './lib/session.svelte'
  import { Task } from './lib/task.svelte'
  import Say from './parts/Say.svelte'
  import Collection from './pages/Collection.svelte'
  import Discover from './pages/Discover.svelte'
  import Home from './pages/Home.svelte'
  import Library from './pages/Library.svelte'
  import Login from './pages/Login.svelte'
  import Queue from './pages/Queue.svelte'
  import Review from './pages/Review.svelte'
  import Series from './pages/Series.svelte'
  import Settings from './pages/Settings.svelte'

  const start = new Task()
  start.run(async () => {
    const now = await get<{ setup: boolean; signed_in: boolean }>('/session')
    session.setup = now.setup
    session.signedIn = now.signed_in
    session.known = true
  })

  const pages = [
    ['/', 'Home'],
    ['/library', 'Library'],
    ['/collection', 'Collection'],
    ['/discover', 'Discover'],
    ['/queue', 'Queue'],
    ['/settings', 'Settings'],
  ]
  const series = $derived(route.path.match(/^\/series\/(\d+)$/)?.[1])
  const entry = $derived(route.path.match(/^\/add\/(\d+)$/)?.[1])
  const here = (path: string) => route.path === path || (path === '/library' && (!!series || route.path === '/review'))

  async function leave() {
    await post('/logout')
    session.signedIn = false
  }
</script>

<svelte:document {onclick} />

{#if !session.known}
  <main><Say task={start} /></main>
{:else if !session.signedIn}
  <Login />
{:else}
  <header>
    <a class="mark" href="/"><img src="/icon.svg" alt="" width="28" height="28" />Tsukai</a>
    <nav aria-label="Pages">
      {#each pages as [path, name] (path)}
        <a href={path} aria-current={here(path) ? 'page' : undefined}>{name}</a>
      {/each}
    </nav>
    <button class="link small" onclick={leave}>Sign out</button>
  </header>
  <main>
    {#if series}
      {#key series}<Series id={Number(series)} />{/key}
    {:else if route.path === '/library'}
      <Library />
    {:else if route.path === '/collection'}
      <Collection />
    {:else if entry}
      {#key entry}<Discover entry={Number(entry)} />{/key}
    {:else if route.path === '/discover' || route.path === '/add'}
      <Discover />
    {:else if route.path === '/review'}
      <Review />
    {:else if route.path === '/queue'}
      <Queue />
    {:else if route.path === '/settings'}
      <Settings />
    {:else}
      <Home />
    {/if}
  </main>
{/if}

<style>
  header { display: flex; flex-wrap: wrap; gap: 0.4rem 1.5rem; align-items: center; padding: 0.7rem 1.2rem; border-bottom: 1px solid var(--line); }
  .mark { display: flex; gap: 0.5rem; align-items: center; font-weight: 700; color: inherit; text-decoration: none; }
  nav { display: flex; flex: 1; gap: 1.1rem; overflow-x: auto; }
  nav a { color: var(--soft); text-decoration: none; padding: 0.25rem 0; border-bottom: 2px solid transparent; }
  nav a[aria-current] { color: var(--ink); border-color: var(--accent); }
  @media (max-width: 36rem) { nav { order: 1; flex-basis: 100%; justify-content: space-between; gap: 0.6rem; } header { justify-content: space-between; } }
  main { max-width: 68rem; margin: 0 auto; padding: 1.6rem 1.2rem 4rem; }
</style>
