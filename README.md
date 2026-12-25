<p align="center"><img src="web/public/icon.svg" width="72" height="72" alt=""></p>
<h1 align="center">Tsukai</h1>
<p align="center">Follows your series and files new episodes and chapters into Proton Drive.</p>

*Tsukai* (使い) is an errand runner. You choose a series and the group whose releases you like. From then on, Tsukai reads that group's feed, downloads what is new through your VPN, puts it in the right folder of your Proton Drive, and sends you a mail.

It runs headless on a small server with Docker, and fills the libraries that Proton Stream and Proton Read play from.

> This is a third-party application not officially supported by Proton.

## What it does

- **Follows the library you have.** It looks up which of your series go on, with the group your files come from, and follows them in one go.
- **Finds new ones.** Browse what is talked about, this season and the next, or filter by genre, year and score. Each title has a page with its trailer, its seasons and what is like it. Take the best match with one button, or choose who it should come from.
- **Keeps track of what is coming.** A calendar shows what airs each day with your own shows marked, and a title can be saved for later.
- **Follows a show before it is out.** Name the groups you like, best first, with the codecs and the resolution you want. When the first episode is due, Tsukai looks closely, and the first good release decides which group and version it follows from then on. If a day passes without one, a mail says who else has it.
- **Shows what is missing.** The library is set beside AniList: every season, film and special of each show, which episodes you have, and which files are double. Of doubles you keep those of one group with a click. What is missing is a click away, from the group you have the rest from.
- **Lays folders out as you like.** A folder for each season and film, one folder for a show with its seasons inside, or as it is, with exceptions for single shows. New downloads go straight to where they belong, and you see every move of what is there before it is made.
- **Follows one group per series.** Another group is never taken by itself. When yours goes quiet, you get a mail that says who has the next one. When a series is over and complete, its feeds are left alone.
- **Reads releases file by file.** Weekly packs, growing batches and corrected `v2` releases work: it downloads only the files you lack. Found a better one? Take it for episodes you have as well, and choose afterwards which copy to keep.
- **Takes whole shows apart.** In a release of every season, each season is recognised by its own name. Every season and film gets a folder of its own, or a season folder in the one of its show, whichever layout you chose. OVAs and specials that cannot be told apart go into `Extras`. When it cannot tell which season something is, it asks.
- **Keeps versions apart.** When a group has a show from the stream and from the disc, or with a dub and without, you pick one, and nothing of the other is mixed in.
- **Notices wrong numbers.** A season opener released as `S03E49`, counted on from the seasons before, is filed as `S03E01`. A number the season cannot have is not taken.
- **Keeps your library in order.** It shows what you have and what is missing, starts new series, takes single releases by hand, and tidies up, renames and merges. A show you are done with is given up in one step: no longer followed, its downloads ended, its folder in Drive’s trash.
- **Takes anything else as well.** A third library holds folders you name. Add magnets and torrents by hand, or paste the address of a site and watch it by words, a pattern or an uploader, from now on or back in time. See [docs/watches.md](docs/watches.md).
- **Never deletes from Drive.** The most that happens to a file is Drive's trash. A corrected release becomes a new revision of the same file.
- **Asks when it matters.** When a volume covers chapters you have, you decide whether it replaces them. It can look up which ones they are before anything is downloaded.
- **Keeps a copy of itself.** If you want, its database goes into a folder of your Drive once a week, without the password of its page.
- **Seeds as you like:** to a ratio or for a time, while there is disk space, or not at all.

## How it stays apart

Two processes share a folder and a socket, and nothing else.

| | `app` | `engine` |
|---|---|---|
| Talks to | Proton, your mail server, AniList and ani.zip if you allow it | Feeds and peers |
| Network | The normal one | The VPN's only |
| Holds | The encrypted Proton session, the database | Downloads |

If the VPN goes down, the engine has no other way out, and it does not start without the VPN's device. Uploads and mail go on.

## Install

See [docs/INSTALL.md](docs/INSTALL.md). Tsukai comes without any source. You enter the feeds you want to use, and you are responsible for having the right to download what they offer.

## How it reads names

Release groups name and number their files in many ways. [docs/release-names.md](docs/release-names.md) lists the habits Tsukai knows, and [docs/collection.md](docs/collection.md) how a file finds its season whatever folder it lies in.

## Building

```sh
cd web && bun install && bun run build && cd ..
cargo test --workspace
cargo run -- --config deploy/tsukai.toml serve
```

| Crate | Holds |
|---|---|
| `tsukai-core` | Release names, rules, planning, the database. No network |
| `tsukai-engine` | Torrents, feeds and the socket |
| `tsukai-drive` | Proton login, library scan and filing |
| `tsukai` | Scheduler, pipeline, mail, web interface, command line |

MIT licensed.
