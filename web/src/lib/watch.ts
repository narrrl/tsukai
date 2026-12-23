import { bytes } from './format'
import type { Errand } from './types'

export const emptyErrand = (): Errand => ({
  places: [], words: '', pattern: null, excluded: [], uploader: null, min_size: null, max_size: null, new: true, past: null, seeding: null,
})

/** The host of a template address, whose braces are no part of one. */
export const host = (feed: string) => feed.match(/^https?:\/\/([^/?#]+)/)?.[1] ?? feed

/** Epoch seconds at the beginning of a day here, some days later. */
export function dayStart(day: string, later = 0): number | null {
  const [year, month, date] = day.split('-').map(Number)
  if (!year || !month || !date) return null
  return new Date(year, month - 1, date + later).getTime() / 1000
}

/** The day of a moment here, as a date field has it. */
export function dayOf(at: number | null | undefined, later = 0): string {
  if (at == null) return ''
  const day = new Date(at * 1000)
  day.setDate(day.getDate() + later)
  return [day.getFullYear(), String(day.getMonth() + 1).padStart(2, '0'), String(day.getDate()).padStart(2, '0')].join('-')
}

const date = (at: number) => new Date(at * 1000).toLocaleDateString('en', { day: 'numeric', month: 'long', year: 'numeric' })

/** `since 3 May 2026`, `until 4 June 2026` or both. */
export function span(past: NonNullable<Errand['past']>): string {
  const from = past.from != null && `from ${date(past.from)}`
  const until = past.until != null && `until ${date(past.until - 1)}`
  return [from, until].filter(Boolean).join(' ') || 'everything there is'
}

/** What a watch looks for, in one line. */
export function wants(rule: Errand): string {
  const text = [
    rule.words && `“${rule.words}”`,
    rule.pattern && `fitting ${rule.pattern}`,
    rule.uploader && `by ${rule.uploader}`,
    rule.excluded.length && `without ${rule.excluded.join(', ')}`,
    rule.min_size && `at least ${bytes(rule.min_size)}`,
    rule.max_size && `at most ${bytes(rule.max_size)}`,
  ].filter(Boolean).join(', ') || 'everything'
  return text.charAt(0).toUpperCase() + text.slice(1)
}

export { date }
