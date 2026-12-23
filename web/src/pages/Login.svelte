<script lang="ts">
  import { post } from '../lib/api'
  import { session } from '../lib/session.svelte'
  import { Task } from '../lib/task.svelte'
  import Say from '../parts/Say.svelte'

  let code = $state('')
  let password = $state('')
  const task = new Task()

  function submit(event: SubmitEvent) {
    event.preventDefault()
    task.run(async () => {
      if (session.setup) await post('/setup', { code, password })
      else await post('/login', { password })
      password = code = ''
      session.setup = false
      session.signedIn = true
    })
  }
</script>

<form class="card" onsubmit={submit}>
  <h1>{session.setup ? 'Set up Tsukai' : 'Tsukai'}</h1>
  {#if session.setup}
    <p class="soft">The setup code is in the log of the application container.</p>
    <label><span>Setup code</span><input bind:value={code} autocomplete="off" required /></label>
  {/if}
  <label>
    <span>{session.setup ? 'New password, at least 10 characters' : 'Password'}</span>
    <input
      type="password"
      bind:value={password}
      autocomplete={session.setup ? 'new-password' : 'current-password'}
      minlength={session.setup ? 10 : undefined}
      required
    />
  </label>
  <button class="main" disabled={task.busy}>{session.setup ? 'Set password' : 'Sign in'}</button>
  <Say {task} />
</form>

<style>
  form { max-width: 24rem; margin: 15vh auto 0; display: grid; gap: 0.9rem; padding: 1.5rem; }
  h1 { margin: 0; }
</style>
