# How the collection is read

AniList files every season, film and special as an entry of its own and links
them. Libraries do not look like that, and no two look alike. So nothing is
concluded from a folder: each file finds its entry and its number in it by
itself (`story.rs`). Only then does Tsukai say what is missing or double.

## A show and what is around it

Entries joined by prequel, sequel, parent and side story make one story. Within
it, entries that follow one another are a run, whose seasons are numbered in the
order they came out. `Part 2` and the like go on with the season before. Only
runs the library has begun count as missing; the rest is offered below.

## How the files of a season may be numbered

The files of one season in one folder are read together. Each way below is
tried, and the one most of them fit wins. A file left over is then tried by the
other ways, so one that slipped finds its place too.

| Way | Example |
|---|---|
| As its entry counts | `Harbor Last Light - 05` in the folder of that season |
| By season, as on television | `S17E14`, where AniList has a second entry that starts at 1 |
| By season, going by AniList's entries | `S02E13` is the first of the second half |
| The same, from an episode 0 | `S02E00` to `S02E12`, which AniList counts as 13 |
| Straight through | `Season 02/Harbor - 26` |

AniList does not know how television numbers a show. ani.zip does, and is asked
only when that is turned on.

## What needs more than a number

- **Several films in one folder.** Each is matched by its name with the films
  around the show, even when the folder itself is matched with nothing.
- **Films with a number**, as `Extras/Harbor Movie 2 - High Tide`. The number is
  the place among the films and says nothing about a season. The name after it
  says which film it is; without one, the file stays among the extras.
- **Another show in a folder below**, or a season with a name of its own. Where
  its episodes have the same numbers as those of the first, its files go to the
  entry they are named after, and to none when the show has no such entry. They
  are not shown as double.
- **Films that only share a folder**, such as those of one director. Each is
  looked up by its own name, and can be given a folder of its own.
- **A film that carries a number**, as `The End of the Quay-003`. The folder of a
  film holds that film.
- **Two cuts of one film** are one entry on AniList. They are shown as double,
  and can both be kept.
- **An ending in long specials**, numbered on as `88-91` and `92-96`. When as many
  files are left over as specials follow the last season, they are those.
- **A special between two seasons**, numbered on from the first of them as
  `S02E11` after ten episodes.
- **A special that came with its season**, as `S01E14 [OVA]` after thirteen
  episodes. When as many files are left over as the specials beside the season
  have episodes, they are those.
- **Films among the extras** of a show, as `Extras/Harbor Gaiden (2019)`. The name
  has to be that of one film, or the beginning of only one. Other extras stay,
  and so does what calls itself a menu or a trailer. A film that lies in `Extras`
  of its own folder is moved out of it.
- **Two episodes in one file**, as `133-134`. It counts as both.
- **Files that fit nowhere.** With more than two of them, nothing is said about
  what is missing.

## New downloads

Files taken by hand are filed where laying the show out would move them, so
nothing has to be moved afterwards. With a folder for each entry, a release of
several seasons and a film goes to as many folders, and those that are not there
yet are made. The form says which. A folder for each entry is what new downloads
get until another layout is chosen; what is there is left alone until then.

A release may hold shows that AniList does not link as seasons, such as
`Harbor` beside `Harbor Zero`, or a side story with episodes of its own. Each is
looked up by the name its files go by. Only what no name explains is asked for.

The entries have to be known for that. When AniList is off or cannot be reached,
the seasons go into season folders of the show, and can be moved later.

## Openings and endings

Some releases keep an opening or an ending once, in a file of its own, and every
episode links to it (ordered chapters in Matroska files). The player needs those
files in the folder of the episodes. So once an episode is downloaded, Tsukai
reads its chapters. When they link to other files, the openings and endings of
the release are downloaded as well and filed beside the episodes that play them.
Otherwise they are left out. They never count as an episode or a film.

Tsukai also reads the chapters of the videos you have, once for each file. The
first round over a large library takes a while. The start page then
names every series with episodes that lack an opening or ending. The page of the
series offers to move the file, when it lies in another folder, or to download
it. When other episodes need the file where it lies, it offers to move the
episodes there instead, with their subtitles. The folder they came from stays.
Only the release the episodes came from has the ones that fit; what does not
fit is left out.

## Moving files

A plan is made for the layout that was chosen, shown file by file, and carried
out only as it was shown (`arrange.rs`, `collection.rs`).

- A file is moved, never copied or uploaded again, so it stays the same file.
- It gets a new name only where the apps would read the old one as another
  episode in its new place.
- With numbers from ani.zip, that includes a season television does not have:
  `S03E01` becomes `S02E11` when that is what it aired as.
- What lies in a season's folder without being one of its episodes, such as an
  episode 0, goes along. A second cut of a film keeps a folder of its own.
- Where a file of the same name is there already, it stays where it is.
- A follow goes along with its season.
- Folders left empty go to Drive's trash.
- The plan is stored before the first move. After a restart it is finished.
