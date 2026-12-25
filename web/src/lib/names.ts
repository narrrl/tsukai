const plain = (text: string) => text.toLowerCase().normalize('NFD').replace(/\p{M}/gu, '')

/** The name of a series that has all these words, its own title first. Without
    words that is its title. */
export function called(one: { title: string; names?: string[] }, words: string): string | undefined {
  const all = plain(words.trim()).split(/\s+/)
  return [one.title, ...(one.names ?? [])].find((name) => all.every((word) => plain(name).includes(word)))
}

/** Whether a name begins with these words. */
export const begins = (name: string, words: string) => plain(name).startsWith(plain(words.trim()))
