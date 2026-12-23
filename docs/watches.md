# Folders for anything else, and watches

Anime and manga say in their names what they are, and Tsukai files them by it.
Nothing else does. So a library for anything else keeps to a simple rule: a
torrent is taken as it is.

Choose a folder of your Drive for it under *Settings*, with *Use for anything
else*. It is then found under *Library*, *Other*.

## Where files go

```
Library/<your folder>/<name of the torrent>/<its folders and files>
```

- You name the folder. Several watches and torrents you add yourself can share
  one.
- A torrent of a single file lies directly in the folder.
- When another torrent has the name already, the new one gets the start of its
  hash after its name.
- Empty files, and those that only fill up space in a torrent, are left out.
- Characters no file name should have are taken out.

Nothing is looked up on AniList, and nothing is renamed, replaced or counted as
missing.

## By hand

*Add torrents* takes magnet links, addresses of torrents or of their pages, and
`.torrent` files. A single one shows its files first. Several are taken whole.

## A watch

*Watch a site* needs an address: the front page of a site, a search on it, the
page of an uploader, or a feed. Tsukai tries what it could be, and keeps the
words, the uploader and the category the address already names. It says whether
the site also shows earlier releases. A watch can look at several sites.

| Setting | Meaning |
|---|---|
| Words | All of them have to be in the title, in any order |
| Uploader | Picked out by the site, or by what its feed says. A site that says neither has no release that fits |
| Pattern | A regular expression that fits somewhere in the title. Capitals make no difference |
| Words that must not be in it | One of them is enough to leave a release out |
| Size | Of the whole torrent. When the site does not say it, it is checked once the torrent is read |

The form shows which of the latest releases fit while you type. Everything that
fits is taken. Only the same torrent is never taken twice.

### New releases

These are downloaded without asking, from the moment the watch is made. When
Tsukai was off for so long that the feed has moved on, it reads the pages in
between. The same goes for a watch that was paused: once it resumes, it takes
what came out in the meantime.

### Earlier releases

A watch can look back over the last days, between two days, or over everything
there is. It reads a page a second at most, and goes on where it was after a
restart. Then you get a mail with how many releases fit and how large they are,
and a list to choose from. Nothing of it is downloaded before you do.

Three downloads of watches run at a time, new releases before earlier ones.
Those from the past are filed without a mail for each.

Sites end their lists at some point, often after a thousand results or a
hundred pages. When that is before the day you asked for, the watch says how
far it came. More words or an uploader make a shorter list, which goes further
back.

A watch that is changed to look for something else begins anew: it looks back
again, and new is what comes out from then on. What you left out stays left out,
and can be fetched from its list at any time.
