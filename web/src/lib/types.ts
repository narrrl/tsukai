export type Kind = 'anime' | 'manga' | 'other'

export interface Seeding {
  mode: 'ratio_or_time' | 'none' | 'disk_budget'
  ratio?: number
  days?: number
  bytes?: number
}

/** Which of a group's versions a release is. Null is any, or not known. */
export interface Edition {
  medium: 'web' | 'dvd' | 'bluray' | null
  audio: 'original' | 'dual' | 'dub' | null
  codec: 'avc' | 'hevc' | 'av1' | null
}

export interface Batch {
  title: string
  source: string
  size: number | null
  seeders: number | null
  /** The seasons it says it holds. */
  seasons: number[]
}

/** A series that is added once something is taken for it. */
export interface NewSeries {
  root_id: number
  title: string
  meta: Meta | null
}

/** Where an entry stands in its show, as far as the collection knows. */
export interface Place {
  season?: number | null
  before?: number
  /** What of it is out and not here, as releases number it. */
  wanted?: string[]
  /** What its folder is to be called, beside those there are. */
  folder?: string | null
}

/** One way a group puts a series out. */
export interface Version {
  edition: Edition
  height: number | null
  items: string[]
  batches: Batch[]
  seeders: number
  latest: number | null
}

/** Who may start a show nobody has released yet, the best first. */
export interface Preset {
  groups: string[]
  codecs: ('hevc' | 'av1' | 'avc')[]
  min_height: number | null
  wait_hours: number
}

/** What a follow knows until its show has a first release. */
export interface Waiting {
  preset: Preset
  entry: number
  title: string
  season: number | null
  airs: number | null
  out: boolean
}

export interface Rule {
  kind: Kind
  titles: string[]
  feeds: string[]
  group: string | null
  height: number | null
  edition: Edition
  required: string[]
  excluded: string[]
  season: number | null
  flat: boolean
  offset: number | null
  from: number | null
  /** Taken although it is before that. */
  also?: number[]
  unit: string
  volumes: string
  packs: string[]
  corrections: boolean
  seeding: Seeding | null
  rename: string | null
  since: number | null
  waits: Waiting | null
}

/** `done`: the series has ended and all of it is here. */
export type Standing = 'waiting' | 'active' | 'done' | 'paused'

export interface Follow {
  id: number
  series_id: number
  enabled: boolean
  rule: Rule
  standing: Standing
  found_at: number | null
}

export interface Meta {
  anilist_id: number | null
  titles: string[]
  description: string
  count: number | null
  status: string | null
  year: number | null
  cover: string | null
  next: [number, number] | null
}

export interface Series {
  id: number
  root_id: number
  kind: Kind
  folder_uid: string | null
  title: string
  meta: Meta | null
}

export interface Tile {
  status: string | null
  next: [number, number] | null
  followed: boolean
  id: number
  root_id: number
  kind: Kind
  title: string
  /** What else it goes by. */
  names: string[]
  count: number
  last: string | null
  missing: number
  bytes: number
  strays: number
  group: string | null
  following: boolean
  standing: Standing | null
  cover: boolean
}

export interface LibraryFile {
  uid: string
  folder: string
  name: string
  size: number
  item: string | null
  group: string | null
  height: number | null
  leftover: boolean
}

export interface JobFile {
  index: number
  series_id: number
  follow_id: number | null
  path: string
  size: number
  item: string
  state: string
  error: string | null
}

export interface Job {
  id: number
  info_hash: string
  title: string
  state: string
  error: string | null
  retry_at: number
  updated_at: number
  files: JobFile[]
}

/** The file on its way to Drive. */
export interface Upload {
  job: number
  index: number
  sent: number
}

export interface Torrent {
  info_hash: string
  total: number
  done: number
  uploaded: number
  down_speed: number
  up_speed: number
  peers: number
}

export interface Verdict {
  title: string
  source: string
  published: number | null
  size: number | null
  seeders: number | null
  refused: string | null
  item: string | null
  owned: boolean
  look: boolean
}

export interface Group {
  name: string
  items: string[]
  batches: Batch[]
  versions: Version[]
  seeders: number
  latest: number | null
  example: string
  names: string[]
}

/** Files of a release that belong together, such as one season. */
export interface Part {
  name: string
  sort: 'season' | 'film' | 'extras' | 'books' | 'files'
  season: number | null
}

export interface Looked {
  title: string
  files: { index: number; path: string; size: number; part: number; number: number | null; item: string | null; folder: string | null; here: boolean; of: number | null }[]
  parts: Part[]
  owned: string[]
}

export interface Offer {
  title: string
  source: string
  published: number | null
  size: number | null
  seeders: number | null
  group: string | null
  height: number | null
  edition: Edition
  item: string | null
  batch: boolean
  seasons: number[]
  owned: boolean
}

export interface Latest {
  title: string
  groups: string[]
  items: string[]
  published: number | null
  series: number | null
}

export interface Suggestion {
  series: number
  title: string
  cover: boolean
  group: string
  last: string | null
  airing: boolean
  new: string[]
  gaps: string[]
  /** Bytes of each, as far as its source says. */
  sizes: Record<string, number>
}

export interface Review {
  running: boolean
  done: number
  total: number
  at: number | null
  error: string | null
  found: Suggestion[]
}

export type Change =
  | { do: 'trash'; uid: string; name: string }
  | { do: 'move'; uid: string; name: string; season: number }
  | { do: 'rename'; uid: string; name: string; to: string }

export interface Source {
  name: string
  kind: Kind
  url: string
}

export interface Settings {
  poll_minutes: number
  scan_minutes: number
  seeding: Seeding
  digest: string
  digest_hour: number
  anilist: boolean
  numbering: boolean
  first: Preset
  sources: Source[]
  min_free_bytes: number
  late_days: number
  vpn_key_expires: string | null
  /** Put a copy of the database into Drive once a week. */
  drive_backup: boolean
}

export interface Root {
  id: number
  uid: string
  name: string
  kind: Kind
  scanned_at: number | null
}

export interface Decision {
  id: number
  series_id: number
  question: {
    title: string
    volume?: string
    volumes?: { volume: string }[]
    /** Which chapter comes after the volumes, with the ones a release has. */
    first?: boolean
    low?: string
    high?: string
    /** Chapters that may be others than the ones in the volume. */
    chapters?: { uid: string; item: string }[]
  }
}

/** A folder whose episodes are played with files that are not in it. */
export interface Gap {
  series: number
  title: string
  folder: string
  episodes: number
  /** Those that would be whole in another folder of the series. */
  strays: { uid: string; name: string; to: string }[]
  /** How many files the others lack that are nowhere in the library. */
  gone: number
  /** How many of those files other episodes need where they lie. */
  shared: number
  /** Those that lie in another folder. */
  near: { uid: string; name: string; series: string; folder: string }[]
  origins: { source: string; title: string }[]
}

export interface Home {
  events: { id: number; at: number; kind: string; series_id: number | null; text: string }[]
  /** Series whose downloads are all in the trash again. */
  dropped: number[]
  decisions: Decision[]
  open_jobs: number
  reading: boolean
  roots: number
  sources: number
  followed: number
  series: number
  upcoming: { series: number; title: string; number: number; at: number }[]
  feeds: { url: string; state: { read_at: number | null; entries: number; failures: number; error: string | null } }[]
  engine: { device: string | null; protected: boolean; ready: boolean; port: number | null; forwarded: boolean } | null
  engine_error: string | null
  proton: string | null
  free_bytes: number | null
  mail_error: string | null
  scan_errors: string[]
  /** Look backs whose finds wait for a choice. */
  looked_back: { series: number; title: string; count: number; bytes: number }[]
  openings: Gap[]
  /** Videos whose chapters have not been read yet. */
  unread: number
}

/** A site to look at, with `{query}`, `{user}` and `{page}` left open. */
export interface Site {
  feed: string
  /** Null for one that shows nothing but its feed. */
  pages: string | null
}

/** What a watch looks for. Times are epoch seconds. */
export interface Errand {
  places: Site[]
  words: string
  pattern: string | null
  excluded: string[]
  uploader: string | null
  min_size: number | null
  max_size: number | null
  new: boolean
  past: { from: number | null; until: number | null } | null
  seeding: Seeding | null
}

export interface Watch {
  id: number
  series_id: number
  title: string
  enabled: boolean
  rule: Errand
  progress: { trails: { feed: string; reached: number | null; entries: number; catching_up: boolean; done: boolean; span: { from: number | null; until: number | null } }[] }
  looking_back: boolean
  /** How many, and their size. */
  found: [number, number]
  wanted: [number, number]
  queued: [number, number]
  passed: [number, number]
  failed: [number, number]
  found_at: number | null
  read_at: number | null
  trouble: string | null
}

export interface Find {
  release: string
  title: string
  size: number | null
  published: number | null
  error: string | null
}

/** What a rule makes of one entry of a site. */
export interface Judged {
  title: string
  published: number | null
  size: number | null
  refused: string | null
}

export interface Found {
  /** Its page here, when the library has it. */
  series: number | null
  title: string
  format: string | null
  score: number | null
  genres: string[]
  saved: boolean
  meta: Meta
}

/** Everything about one title. */
export interface Told extends Found {
  kind: Kind
  banner: string | null
  trailer: string | null
  studios: string[]
  duration: number | null
  aired: string | null
  source: string | null
  related: (Found & { relation: string; kind: Kind })[]
  similar: Found[]
}

export type Layout = 'as_is' | 'seasons' | 'entries'

/** A season, film or special of a story, and what the library has of it. */
export interface StoryPart {
  id: number
  title: string
  role: 'season' | 'film' | 'side'
  format: string | null
  year: number | null
  status: string | null
  count: number | null
  next: [number, number] | null
  season: number | null
  before: number
  held: Record<string, string[]>
  missing: number[]
  wanted: string[]
  numbers: Record<string, string>
  series: number | null
  /** The same for the seasons of one show. A show may go on as another. */
  line: number
}

export interface Listed {
  series: number
  folder: string
  name: string
  size: number
  group: string | null
  height: number | null
}

/** Everything around one show. */
export interface Story {
  key: number
  title: string
  parts: StoryPart[]
  series: number[]
  lost: string[]
  twice: string[][]
  layout: Layout
  moves: number
  by_seasons: number
  by_entries: number
  unclear: boolean
  leftovers: string[]
  group: string | null
  files: Record<string, Listed>
  into: Record<string, number>
  /** Seasons with something on its way. */
  coming: number[]
  /** Folders that are named unlike the other seasons. */
  renames: { series: number; from: string; to: string }[]
}

export interface Collection {
  anilist: boolean
  numbering: boolean
  progress: { running: boolean; error: string | null }
  choices: { layout: Layout | null; own: Record<string, Layout>; enough: number[]; several: number[] }
  stories: Story[]
  boxes: { series: number; title: string; known: number; all: number; listed: boolean }[]
  unmatched: [number, string][]
  /** Matched, but not looked up yet. */
  pending: [number, string][]
  /** Several series of one library matched with the same entry. */
  shared: [number, string][][]
}

export interface Step {
  uid: string
  from: string
  to: string
}
