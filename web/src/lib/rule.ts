import type { Kind, Rule } from './types'

export function emptyRule(kind: Kind): Rule {
  return {
    kind, titles: [], feeds: [], group: null, height: null, edition: { medium: null, audio: null, codec: null }, required: [], excluded: [], season: null, flat: false, offset: null,
    from: null, unit: 'chapters', volumes: 'ask', packs: [], corrections: true, seeding: null, rename: null, since: null, waits: null,
  }
}

export const lines = (text: string) => text.split('\n').map((line) => line.trim()).filter(Boolean)
export const words = (text: string) => text.split(',').map((word) => word.trim()).filter(Boolean)
