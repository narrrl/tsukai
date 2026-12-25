# How releases are read

Nothing in Tsukai is written for one group. These are the habits found in about
2,400 titles and 70 file lists of a dozen groups, and where each is handled. A
new habit gets a line here and a case in the tests of the file named.

## Titles (`release.rs`)

| Habit | Example | Read as |
|---|---|---|
| Several names | `Harbor (Minato no Akari) - S01E05`, `Harbor \| Minato - 05` | Both names, the same episode |
| A bar within brackets | `Harbor S03E11 (Minato \| The Pier)` | Three names, not two titles |
| Several seasons | `(Seasons 01-02)`, `S1+S2`, `(Season 1 + 2 + Special)` | A batch of no single season |
| A range in brackets | `(01-51 + SP)`, `(Episodes 1-12)`, `001 - 175` | A batch |
| A later take, anywhere | `05v2`, `[1080p] V2`, `(V2)`, `[v2]` | Version 2 |
| A comic put right | `(Oak) (f)`, `(Oak) (f2)` | Version 2 and 3, by Oak |
| Two groups at once | `(Oak, Elm)` | By either |
| No dash before the number | `[Oak]_Harbor_01_(1080p)`, `Harbor 01 [1080p]` | Episode 1. Without a zero in front only in a file with a checksum, as a show may be called `Pier 88` |
| A counter in Japanese | `Harbor 第02話` | Episode 2 |
| A volume written out | `Harbor - Volume 01.cbz` | Volume 1, filed as `v01` because Proton Read takes a bare number for a chapter |
| Untidy brackets | `[AAC] BD][x265]`, `[WEB}` | As if they were closed |

## Versions (`edition.rs`)

A group may put the same episodes out from the stream and from the disc, with
the original sound and with a dub, in more than one codec. A title that does not
name a disc or a dub means stream and original sound. Versions are never mixed:
a `v2` corrects only the version it belongs to.

## Numbers (`numbers.rs`, `positions.rs`)

- A later season may be counted on from the ones before: `S03E49`, or a batch of
  season seven that runs from 139 to 159. Put right once the length of the
  seasons is known, and left alone otherwise.
- Files may carry a number with nothing to mark it: `Harbor_01_Low_Tide`,
  `[Harbor][001]`. It is found by comparing the files of one release: behind the
  same words, the number is what changes.
- Short names in files (`Minako - S01E01` for a long title) do not matter; the
  title of the release has already said what it is.

## What files are of (`pack.rs`)

Openings, endings, specials and films beside a run go to `Extras`. A season that
goes by a name of its own is looked up, and asked about when nobody knows it.
