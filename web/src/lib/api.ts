import { session } from './session.svelte'

/** The version of the server this page was opened with. */
let version: string | null = null

export async function call<T = null>(method: string, path: string, body?: unknown): Promise<T> {
  let response: Response
  try {
    response = await fetch(`/api${path}`, {
      method,
      headers: body === undefined ? {} : { 'Content-Type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    })
  } catch {
    throw new Error('Tsukai does not answer. Is it running?')
  }
  const now = response.headers.get('X-Tsukai-Version')
  version ??= now
  if (now && now !== version) session.updated = true
  if (response.status === 401) session.signedIn = false
  const answer = await response.json().catch(() => null)
  if (!response.ok) throw new Error(answer?.error ?? `The server answered ${response.status}.`)
  return answer as T
}

/** The cover of a series. Without `v`, browsers may still hold for a day what
    another series with that number had. */
/** `of` is the entry it is matched with, where that may change on the page. */
export const picture = (series: number, of?: number | null) => `/api/series/${series}/cover?v=2${of ? `&of=${of}` : ''}`

export const get = <T>(path: string) => call<T>('GET', path)
export const post = <T = null>(path: string, body?: unknown) => call<T>('POST', path, body)
export const put = <T = null>(path: string, body: unknown) => call<T>('PUT', path, body)
export const remove = (path: string) => call('DELETE', path)
