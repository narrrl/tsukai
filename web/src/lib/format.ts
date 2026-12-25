import type { Edition, Preset } from './types'

export function bytes(count: number | null | undefined): string {
  if (count == null) return ''
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  let unit = 0
  while (count >= 1000 && unit < units.length - 1) {
    count /= 1000
    unit++
  }
  return `${unit > 1 && count < 100 ? count.toFixed(1) : Math.round(count)} ${units[unit]}`
}

/** `1 file`, `3 files`. */
export const plural = (count: number, one: string, many = `${one}s`) => `${count} ${count === 1 ? one : many}`

const relative = new Intl.RelativeTimeFormat('en', { numeric: 'auto' })

/** Epoch seconds as `3 hours ago` or `in 2 days`. */
export function when(at: number | null | undefined): string {
  if (at == null) return 'never'
  const seconds = at - Date.now() / 1000
  const size = Math.abs(seconds)
  if (size < 60) return 'just now'
  if (size < 3600) return relative.format(Math.round(seconds / 60), 'minute')
  if (size < 86400) return relative.format(Math.round(seconds / 3600), 'hour')
  if (size < 86400 * 60) return relative.format(Math.round(seconds / 86400), 'day')
  return new Date(at * 1000).toLocaleDateString()
}

/** `s03e12`, `c12.5`, `v3` as people write them. */
export function item(text: string | null | undefined): string {
  if (!text) return ''
  if (text === 'film') return 'Film'
  if (text.startsWith('s')) return text.toUpperCase()
  if (text.startsWith('x')) return text.slice(1)
  if (text.startsWith('/')) return text.slice(1)
  return text.startsWith('c') ? `Chapter ${text.slice(1)}` : `Volume ${text.slice(1)}`
}

/** A long list of numbers as ranges: `1–4, 7`. */
export function ranges(items: string[]): string {
  const out: string[] = []
  let start = ''
  let last = ''
  const split = (text: string) => text.match(/^(.*?)(\d+)$/)
  const flush = () => start && out.push(start === last ? item(start) : `${item(start)} to ${item(last)}`)
  for (const next of items) {
    const [a, b] = [split(last), split(next)]
    if (a && b && a[1] === b[1] && Number(b[2]) === Number(a[2]) + 1) {
      last = next
    } else {
      flush()
      start = last = next
    }
  }
  flush()
  return out.join(', ')
}

export const formats: Record<string, string> = {
  TV: 'Series', TV_SHORT: 'Short series', MOVIE: 'Film', OVA: 'OVA', ONA: 'Web series', SPECIAL: 'Special', MUSIC: 'Music', MANGA: 'Manga', ONE_SHOT: 'One shot',
}

/** `Today 17:30`, `Tomorrow 14:00`, `Friday 09:15`, or the date. */
export function onDay(at: number): string {
  const day = new Date(at * 1000)
  const midnight = new Date()
  midnight.setHours(0, 0, 0, 0)
  const days = Math.round((new Date(day).setHours(0, 0, 0, 0) - midnight.getTime()) / 86_400_000)
  const time = day.toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' })
  if (days === 0) return `Today ${time}`
  if (days === 1) return `Tomorrow ${time}`
  if (days > 1 && days < 7) return `${day.toLocaleDateString('en', { weekday: 'long' })} ${time}`
  return day.toLocaleDateString('en', { day: 'numeric', month: 'long' })
}

export const mediums = { web: 'Web or TV', dvd: 'DVD', bluray: 'Blu-ray' }
export const sounds = { original: 'Original sound', dual: 'Dual audio', dub: 'Dubbed' }
export const codecs = { avc: 'H.264', hevc: 'HEVC', av1: 'AV1' }

/** A version in words: `Blu-ray, dual audio, 1080p, HEVC`. */
export function edition(one: Edition, height: number | null): string {
  const text = [
    one.medium && mediums[one.medium],
    one.audio && sounds[one.audio].toLowerCase(),
    height && `${height}p`,
    one.codec && codecs[one.codec],
  ].filter(Boolean).join(', ')
  return text.charAt(0).toUpperCase() + text.slice(1)
}

const either = (all: string[]) => (all.length > 1 ? `${all.slice(0, -1).join(', ')} or ${all.at(-1)}` : (all[0] ?? ''))

/** `Oak, Elm or Birch, in HEVC or AV1, 1080p or more`. */
export function wanted(one: Preset): string {
  return [either(one.groups), one.codecs.length && `in ${either(one.codecs.map((codec) => codecs[codec]))}`, one.min_height && `${one.min_height}p or more`].filter(Boolean).join(', ')
}
