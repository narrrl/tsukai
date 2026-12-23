import { get } from './api'

const held = new Map<string, { at: number; answer: Promise<unknown> }>()

/** The same as `get`, kept for some minutes so that going back is instant. */
export function recall<T>(path: string, minutes = 10): Promise<T> {
  const own = held.get(path)
  if (own && Date.now() - own.at < minutes * 60_000) return own.answer as Promise<T>
  const answer = get<T>(path)
  held.set(path, { at: Date.now(), answer })
  answer.catch(() => held.delete(path))
  return answer
}

/** Forget what was kept, once something was added or saved. */
export const forget = () => held.clear()
