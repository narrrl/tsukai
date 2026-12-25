<script lang="ts">
  import { get, post } from '../lib/api'
  import { bytes } from '../lib/format'
  import { focus } from '../lib/focus'
  import { Task } from '../lib/task.svelte'
  import Say from './Say.svelte'

  let { changed }: { changed: () => void } = $props()

  interface Proton { username: string | null; quota: { used: number; total: number } | null; disclosure: string }
  type Ask = { ask: 'captcha'; url: string } | { ask: 'code'; again: boolean } | { ask: 'mailbox_password' }
  type Step = 'done' | { asks: Ask }

  const VERIFY = 'https://verify.proton.me'
  let proton = $state<Proton>()
  let ask = $state<Ask>()
  let username = $state('')
  let password = $state('')
  let answer = $state('')
  let height = $state(560)
  /** Proton has ended a sign-in that was half done. */
  let again = $state(false)
  const task = new Task()
  const load = async () => {
    proton = await get<Proton>('/proton')
  }
  task.run(load)

  async function next(step: Step) {
    answer = ''
    if (step !== 'done') {
      ask = step.asks
      return
    }
    ask = undefined
    username = ''
    again = false
    await load()
    changed()
  }
  const signIn = () => task.run(async () => {
    const step = await post<Step>('/proton/login', { username, password })
    password = ''
    await next(step)
  })
  const send = (text: string) => task.run(async () => {
    try {
      await next(await post<Step>('/proton/answer', { answer: text }))
    } catch (error) {
      // Only a mailbox password can be tried again; the rest starts over.
      if (ask?.ask !== 'mailbox_password') {
        ask = undefined
        again = true
      }
      throw error
    }
  })

  function onmessage(event: MessageEvent) {
    if (event.origin !== VERIFY || ask?.ask !== 'captcha') return
    let data = event.data
    if (typeof data === 'string') {
      try { data = JSON.parse(data) } catch { return }
    }
    if (data?.type === 'HUMAN_VERIFICATION_SUCCESS' && typeof data.payload?.token === 'string') send(data.payload.token)
    else if (data?.type === 'RESIZE' && typeof data.payload?.height === 'number') height = Math.min(Math.max(data.payload.height, 320), 900)
  }
</script>

<svelte:window {onmessage} />

{#if proton?.username}
  <div class="row spread">
    <span>Signed in as <strong>{proton.username}</strong>{#if proton.quota}<span class="soft small">, {bytes(proton.quota.used)} of {bytes(proton.quota.total)} used</span>{/if}</span>
    <button disabled={task.busy} onclick={() => task.run(async () => { try { await post('/proton/logout') } finally { await load(); changed() } })}>Sign out of Proton</button>
  </div>
{:else if ask?.ask === 'captcha'}
  <p>Proton asks for a check that you are a person.</p>
  <iframe title="Proton human verification" src={ask.url} style:height="{height}px" sandbox="allow-scripts allow-same-origin allow-forms allow-popups" referrerpolicy="no-referrer"></iframe>
{:else if ask}
  <form class="fields" onsubmit={(event) => { event.preventDefault(); send(answer) }}>
    {#if ask.ask === 'code'}
      {#if ask.again}<p class="warn wide">That code was wrong. Wait until your app shows the next one.</p>{/if}
      <label><span>Code from your authenticator app</span><input bind:value={answer} {@attach focus} inputmode="numeric" autocomplete="one-time-code" required /></label>
    {:else}
      <label><span>Mailbox password</span><input {@attach focus} type="password" bind:value={answer} autocomplete="off" required /></label>
    {/if}
    <div class="wide"><button class="main" disabled={task.busy}>Continue</button></div>
  </form>
{:else if proton}
  <p><strong>{proton.disclosure}</strong></p>
  <p class="soft small">Your password is only used to sign in and is not stored. The session is kept encrypted on this server.</p>
  {#if again}<p class="warn">This sign-in is over, so Proton asks for the password again.</p>{/if}
  <form class="fields" onsubmit={(event) => { event.preventDefault(); signIn() }}>
    <label><span>Proton address</span><input bind:value={username} autocomplete="off" required /></label>
    <label><span>Password</span><input type="password" bind:value={password} autocomplete="off" required /></label>
    <div class="wide"><button class="main" disabled={task.busy}>{task.busy ? 'Signing in…' : 'Sign in to Proton'}</button></div>
  </form>
{/if}
<Say {task} />

<style>
  iframe { display: block; width: 100%; max-width: 32rem; border: 0; border-radius: var(--radius); background: #fff; }
  form { margin-top: 0.8rem; }
</style>
