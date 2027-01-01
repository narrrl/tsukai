use super::*;
use crate::arrange::{Into, Layout, Plan, boxed, plan, unbox};
use crate::release::Release;

fn entry(id: u64, format: &str, titles: &[&str], count: u32, year: u32) -> Entry {
    Entry {
        id,
        format: Some(format.into()),
        start: Some((year, 1, 1)),
        meta: Meta {
            anilist_id: Some(id),
            titles: titles.iter().map(|title| (*title).to_owned()).collect(),
            count: Some(count),
            status: Some("FINISHED".into()),
            ..Meta::default()
        },
        ..Entry::default()
    }
}

/// Entries that follow one another, and what hangs off the first.
fn linked(mut run: Vec<Entry>, beside: Vec<Entry>) -> HashMap<u64, Entry> {
    for at in 1..run.len() {
        let id = run[at].id;
        run[at - 1].links.push(Link {
            relation: Relation::Sequel,
            id,
        });
    }
    let first = run[0].id;
    let beside = beside.into_iter().map(|mut entry| {
        entry.links.push(Link {
            relation: Relation::Parent,
            id: first,
        });
        entry
    });
    run.into_iter()
        .chain(beside)
        .map(|entry| (entry.id, entry))
        .collect()
}

fn shelf(id: i64, title: &str, entry: Option<u64>, files: &[(&str, &str)]) -> Shelf {
    let files = files
        .iter()
        .map(|(folder, name)| {
            let release = Release::parse(name, Kind::Anime);
            LibraryFile {
                uid: format!("{id}/{folder}/{name}"),
                parent_uid: "p".into(),
                folder: (*folder).into(),
                name: (*name).into(),
                size: 1,
                item: layout::reads_as(Kind::Anime, layout::season_of(folder), name),
                group: release.group,
                height: release.height,
                version: 1,
                leftover: false,
            }
        })
        .collect();
    Shelf {
        series: Series {
            id,
            root_id: 1,
            kind: Kind::Anime,
            folder_uid: Some(format!("f{id}")),
            title: title.into(),
            meta: Some(Meta {
                anilist_id: entry,
                ..Meta::default()
            }),
        },
        files,
    }
}

fn run(folder: &str, name: &str, numbers: std::ops::RangeInclusive<u32>) -> Vec<(String, String)> {
    numbers
        .map(|n| (folder.to_owned(), name.replace("{}", &format!("{n:02}"))))
        .collect()
}

fn borrowed(files: &[(String, String)]) -> Vec<(&str, &str)> {
    files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect()
}

fn one(entries: &HashMap<u64, Entry>, shelves: &[Shelf]) -> Story {
    let mut found = stories(entries, shelves);
    assert_eq!(found.len(), 1, "{found:#?}");
    found.remove(0)
}

/// What is held and wanted of each part, in short.
fn sum(story: &Story) -> Vec<(u64, usize, Vec<String>)> {
    let parts = story.parts.iter();
    parts
        .map(|part| {
            let wanted = part.wanted.iter().map(ToString::to_string).collect();
            (part.id, part.held.len(), wanted)
        })
        .collect()
}

fn none(count: usize, id: u64) -> (u64, usize, Vec<String>) {
    (id, count, Vec::new())
}

#[test]
fn a_show_counted_straight_through_that_ends_in_specials() {
    let entries = linked(
        vec![
            entry(1, "TV", &["Harbor"], 25, 2013),
            entry(2, "TV", &["Harbor Season 2"], 12, 2017),
            entry(3, "TV", &["Harbor Season 3"], 12, 2018),
            entry(4, "TV", &["Harbor Season 3 Part 2"], 10, 2019),
            entry(5, "TV", &["Harbor Final Season"], 16, 2020),
            entry(6, "TV", &["Harbor Final Season Part 2"], 12, 2022),
            entry(
                7,
                "SPECIAL",
                &["Harbor Final Season: The Last Tide 1"],
                1,
                2023,
            ),
            entry(
                8,
                "SPECIAL",
                &["Harbor Final Season: The Last Tide 2"],
                1,
                2023,
            ),
        ],
        vec![entry(9, "OVA", &["Harbor: Lost Boats"], 3, 2014)],
    );
    let mut files = run("Season 01", "[Oak] Harbor - {}.mkv", 1..=25);
    files.extend(run("Season 02", "[Oak] Harbor - {}.mkv", 26..=37));
    files.extend(run("Season 03", "[Oak] Harbor - {}.mkv", 38..=59));
    files.extend(run("Season 04", "[Oak] Harbor - {}.mkv", 60..=87));
    files.push(("Season 04".into(), "[Oak] Harbor - 88-91.mkv".into()));
    files.push(("Season 04".into(), "[Oak] Harbor - 92-96.mkv".into()));
    let shelves = [shelf(1, "Harbor", Some(1), &borrowed(&files))];
    let story = one(&entries, &shelves);
    let held = [
        (1, 25),
        (2, 12),
        (3, 12),
        (4, 10),
        (5, 16),
        (6, 12),
        (7, 1),
        (8, 1),
        (9, 0),
    ];
    let mut found: Vec<_> = sum(&story);
    found.sort_by_key(|part| part.0);
    assert_eq!(found, held.map(|(id, count)| none(count, id)));
    assert_eq!(story.lost, Vec::<String>::new());

    // It reads well as it is, so one folder for the show changes nothing.
    assert!(plan(&story, &shelves, &[], Layout::Seasons).is_empty());
    let apart = plan(&story, &shelves, &[], Layout::Entries);
    assert_eq!(apart.moves.len(), 64);
    let first = &apart.moves[0];
    assert_eq!(first.name, "[Oak] Harbor - 26.mkv");
    assert_eq!(first.rename.as_deref(), Some("Harbor - S02E01 [Oak].mkv"));
    assert_eq!(
        first.into,
        Into::New {
            entry: 2,
            title: "Harbor Season 2".into()
        }
    );
}

#[test]
fn films_in_one_folder_and_films_that_carry_a_number() {
    let beside = vec![entry(
        31,
        "MOVIE",
        &["Harbor: Ebb & Flood", "Harbor: Ebb (Whole)²"],
        1,
        1997,
    )];
    let entries = linked(
        vec![
            entry(30, "TV", &["Harbor"], 26, 1995),
            entry(32, "MOVIE", &["Harbor: The End of the Quay"], 1, 1997),
            entry(41, "MOVIE", &["Harbor: 1.0 You Are (Not) Afloat"], 1, 2007),
            entry(42, "MOVIE", &["Harbor: 2.0 You Can (Not) Sail"], 1, 2009),
            entry(43, "MOVIE", &["Harbor: 3.0 You Can (Not) Land"], 1, 2012),
            entry(44, "MOVIE", &["Harbor: 3.0+1.0 Once Upon a Tide"], 1, 2021),
        ],
        beside,
    );
    let shelves = [
        shelf(
            1,
            "Harbor",
            Some(30),
            &borrowed(&run("Season 01", "Harbor - {}.mkv", 1..=26)),
        ),
        shelf(
            2,
            "Harbor - The End",
            Some(32),
            &[("", "[Elm] Harbor - The End of the Quay-003.mkv")],
        ),
        shelf(
            3,
            "Harbor - Ebb & Flood",
            Some(31),
            &[("", "[Elm] Harbor - Ebb & Flood-004.mkv")],
        ),
        shelf(
            4,
            "Harbor - Ebb²",
            None,
            &[("", "[Elm] Harbor - Ebb (Whole)²-007.mkv")],
        ),
        shelf(
            5,
            "Rebuild of Harbor",
            None,
            &[
                ("", "Harbor - 1.11 You Are (Not) Afloat.mkv"),
                ("", "Harbor - 2.22 You Can (Not) Sail..mkv"),
                ("", "Harbor - 3.0+1.01 Once Upon a Tide.mkv"),
                ("", "Harbor - 3.33 You Can (Not) Land..mkv"),
            ],
        ),
        shelf(6, "Another Show", None, &[("", "Another Film.mkv")]),
    ];
    let story = one(&entries, &shelves);
    let mut found = sum(&story);
    found.sort_by_key(|part| part.0);
    let held = [
        (30, 26),
        (31, 1),
        (32, 1),
        (41, 1),
        (42, 1),
        (43, 1),
        (44, 1),
    ];
    assert_eq!(found, held.map(|(id, count)| none(count, id)));
    assert_eq!(story.title, "Harbor");
    assert_eq!(story.series, [1, 5, 2, 3, 4]);
    // Two cuts of what is one entry are not the same file twice.
    assert_eq!(story.parts[1].held[&1].len(), 2);
    assert_eq!(story.twice, Vec::<Vec<String>>::new());
    // A box can be taken apart whatever the rest is to look like.
    let apart = unbox(&shelves[4], &entries, Some(&story)).moves;
    let into = |name: &str| {
        let step = apart.iter().find(|step| step.name.contains(name));
        step.unwrap().into.clone()
    };
    assert_eq!(apart.len(), 4);
    assert_eq!(
        into("3.0+1.01"),
        Into::New {
            entry: 44,
            title: "Harbor: 3.0+1.0 Once Upon a Tide".into()
        }
    );
    assert!(boxed(&shelves[3]).is_empty());
    // Films stay as they are, unless each entry is to have its folder.
    assert!(plan(&story, &shelves, &[], Layout::Seasons).is_empty());
    let apart = plan(&story, &shelves, &[], Layout::Entries).moves;
    // The other cut has a folder of its own already.
    assert_eq!(
        apart.iter().map(|step| step.from).collect::<Vec<_>>(),
        [5; 4]
    );
}

#[test]
fn seasons_as_television_counts_them() {
    let mut parts = vec![
        entry(1, "TV", &["Harbor"], 366, 2004),
        entry(2, "TV", &["Harbor: The Long War"], 13, 2022),
        entry(3, "TV", &["Harbor: The Long War - Parting"], 13, 2023),
    ];
    let files = run("Season 17", "[Oak] Harbor - S17E{}.mkv", 1..=20);
    let shelves = [shelf(1, "Harbor", Some(1), &borrowed(&files))];
    // Without knowing better, nothing is guessed.
    let story = one(&linked(parts.clone(), Vec::new()), &shelves);
    assert_eq!(story.lost.len(), 20);

    for (at, part) in parts.iter_mut().skip(1).enumerate() {
        let first = at as u32 * 13;
        part.numbering = (1..=13)
            .map(|n| Aired {
                season: 17,
                number: first + n,
                through: Some(366 + first + n),
            })
            .collect();
    }
    let story = one(&linked(parts.clone(), Vec::new()), &shelves);
    assert_eq!(story.lost.len(), 0);
    let parting = &story.parts[2];
    assert_eq!(
        (parting.season, parting.before, parting.held.len()),
        (Some(17), 13, 7)
    );
    assert_eq!(parting.wanted[0].to_string(), "s17e21");

    // The first run, listed only in part: over several seasons that is of no
    // use, within one it is carried on.
    let numbers = |story: &Story| {
        let wanted = &story.parts[0].wanted;
        (wanted[0].to_string(), wanted[365].to_string())
    };
    for (seasons, last) in [(1, "s01e366"), (2, "s01e366")] {
        parts[0].numbering = (0..40)
            .map(|n| Aired {
                season: 1 + n * seasons / 40,
                number: 1 + n % (40 / seasons),
                through: None,
            })
            .collect();
        let story = one(&linked(parts.clone(), Vec::new()), &shelves);
        assert_eq!(numbers(&story), ("s01e01".into(), last.into()));
    }
}

#[test]
fn a_season_that_starts_at_zero() {
    let entries = linked(
        vec![
            entry(1, "TV", &["Harbor"], 11, 2021),
            entry(2, "TV", &["Harbor Cour 2"], 12, 2021),
            entry(3, "TV", &["Harbor II"], 13, 2023),
            entry(4, "TV", &["Harbor II Part 2"], 12, 2024),
        ],
        Vec::new(),
    );
    let mut files = run("Season 01", "[Oak] Harbor - S01E{}.mkv", 1..=23);
    files.extend(run("Season 02", "[Oak] Harbor - S02E{}.mkv", 0..=12));
    let story = one(&entries, &[shelf(1, "Harbor", Some(1), &borrowed(&files))]);
    let parts = sum(&story);
    assert_eq!(parts[..3], [none(11, 1), none(12, 2), none(13, 3)]);
    let wanted = &parts[3].2;
    assert_eq!(
        (wanted[0].as_str(), wanted[11].as_str()),
        ("s02e13", "s02e24")
    );

    // An episode 0 before a season that is whole without it is no part of it.
    let entries = linked(vec![entry(1, "TV", &["Harbor"], 12, 2021)], Vec::new());
    let files = run("Season 01", "[Oak] Harbor - S01E{}.mkv", 0..=12);
    let story = one(&entries, &[shelf(1, "Harbor", Some(1), &borrowed(&files))]);
    assert_eq!(sum(&story), [none(12, 1)]);
    assert!(story.twice.is_empty() && story.lost.is_empty());
}

#[test]
fn a_slipped_number_is_the_episode_it_means() {
    let entries = linked(
        vec![
            entry(1, "TV", &["Harbor"], 24, 2023),
            entry(2, "TV", &["Harbor Season 2"], 24, 2025),
            entry(3, "TV", &["Harbor Season 3"], 12, 2026),
        ],
        Vec::new(),
    );
    let mut files = run("Season 01", "[Oak] Harbor - S01E{}.mkv", 1..=24);
    files.extend(run("Season 02", "[Oak] Harbor - S02E{}.mkv", 1..=24));
    files.extend(run("Season 03", "[Oak] Harbor - S03E{}.mkv", 1..=11));
    files.push(("Season 03".into(), "[Oak] Harbor - S03E49.mkv".into()));
    let story = one(&entries, &[shelf(1, "Harbor", Some(1), &borrowed(&files))]);
    assert_eq!(story.twice.len(), 1);
    assert!(story.twice[0][1].ends_with("S03E49.mkv"));
    assert_eq!(sum(&story)[2].2, ["s03e12"]);
}

#[test]
fn seasons_in_folders_of_their_own_come_together() {
    let entries = linked(
        vec![
            entry(1, "TV", &["Harbor"], 13, 2019),
            entry(2, "TV", &["Harbor: Last Light"], 12, 2021),
        ],
        Vec::new(),
    );
    let shelves = [
        shelf(
            1,
            "Harbor",
            Some(1),
            &borrowed(&run("", "[Oak] Harbor - {}.mkv", 1..=13)),
        ),
        shelf(
            2,
            "Harbor: Last Light",
            Some(2),
            &[
                ("", "[Oak] Harbor Last Light - 02.mkv"),
                ("", "[Oak] Harbor Last Light - S01E01.mkv"),
                ("", "[Oak] Harbor Last Light - S01E01.ass"),
            ],
        ),
    ];
    let story = one(&entries, &shelves);
    assert_eq!(sum(&story)[1].1, 2);
    assert_eq!(story.parts[1].wanted[0].to_string(), "s02e03");
    let Plan { moves, .. } = plan(&story, &shelves, &[], Layout::Seasons);
    assert_eq!(moves.len(), 16);
    assert!(moves.iter().all(|step| step.into == Into::Series(1)));
    let late: Vec<_> = moves.iter().filter(|step| step.from == 2).collect();
    assert!(late.iter().all(|step| step.season == Some(2)));
    // One that says it is of season one has to change its name.
    assert_eq!(late[0].rename.as_deref(), Some("Harbor - S02E01 [Oak].mkv"));
    assert_eq!(late[1].rename, None);
    assert_eq!(late[2].rename.as_deref(), Some("Harbor - S02E01 [Oak].ass"));
    assert!(plan(&story, &shelves, &[], Layout::Entries).is_empty());
}

#[test]
fn new_folders_are_named_in_the_language_of_the_show() {
    let entries = linked(
        vec![
            entry(1, "TV", &["Harbor", "Minato no Akari"], 12, 2019),
            entry(
                2,
                "TV",
                &["Harbor Season 2", "Minato no Akari 2nd Season"],
                12,
                2021,
            ),
        ],
        Vec::new(),
    );
    for (show, new) in [
        ("Minato no Akari", "Minato no Akari 2nd Season"),
        ("Harbor", "Harbor Season 2"),
        ("My Show", "My Show Season 2"),
    ] {
        let files = run("Season 02", "S02E{}.mkv", 1..=2);
        let shelves = [shelf(1, show, Some(1), &borrowed(&files))];
        let moves = plan(&one(&entries, &shelves), &shelves, &[], Layout::Entries).moves;
        let title = new.to_owned();
        assert_eq!(moves[0].into, Into::New { entry: 2, title });
    }
}

#[test]
fn a_show_that_goes_on_as_another_counts_anew() {
    let mut shows = vec![
        entry(1, "TV", &["Lanterns"], 12, 2001),
        entry(2, "TV", &["Lanterns: The Last Night"], 12, 2005),
        entry(3, "TV", &["Lighthouse"], 12, 2020),
        entry(4, "TV", &["Lighthouse - The Second Act"], 12, 2021),
        entry(5, "TV", &["More of the Keeper"], 12, 2022),
        // Named like the one before it, which is named like none.
        entry(6, "TV", &["More of the Keeper Part 2"], 12, 2023),
    ];
    // Television counts on in the last, whatever it is called.
    shows[4].numbering = vec![Aired {
        season: 3,
        number: 1,
        through: None,
    }];
    let entries = linked(shows, Vec::new());
    let shelves = [shelf(
        7,
        "Lanterns",
        Some(1),
        &[("", "[Oak] Lanterns - 01.mkv")],
    )];
    let story = one(&entries, &shelves);
    let place = |id: u64| {
        let part = story.parts.iter().find(|part| part.id == id).unwrap();
        (part.line, part.season, part.before)
    };
    assert_eq!([1, 2].map(place), [(0, Some(1), 0), (0, Some(2), 0)]);
    assert_eq!(
        [3, 4, 5].map(place),
        [(1, Some(1), 0), (1, Some(2), 0), (1, Some(3), 0)]
    );
    // Its folder is not named after the other show.
    let title = |_| Some("Lanterns".to_owned());
    let fourth = story.parts.iter().find(|part| part.id == 4).unwrap();
    assert_eq!(
        story.folder_name(fourth, title),
        "Lighthouse - The Second Act"
    );

    // `S02E01` in the folder of the last is not the second season of the first.
    let files = run("Season 02", "S02E{}-The Keeper.mkv", 1..=12);
    let shelves = [
        shelf(7, "Lanterns", Some(1), &[("", "[Oak] Lanterns - 01.mkv")]),
        shelf(8, "Lighthouse - The Second Act", Some(4), &borrowed(&files)),
    ];
    let story = one(&entries, &shelves);
    let fourth = story.parts.iter().find(|part| part.id == 4).unwrap();
    assert_eq!(fourth.held.len(), 12);
    assert!(story.lost.is_empty() && story.twice.is_empty());
    let last = story.parts.iter().find(|part| part.id == 6).unwrap();
    assert_eq!((last.line, last.season, last.before), (1, Some(3), 12));
    let moves = plan(&story, &shelves, &[], Layout::Entries).moves;
    assert!(moves.iter().all(|step| step.into == Into::Series(8)));
}

#[test]
fn a_folder_of_one_later_season_needs_none_inside() {
    let entries = linked(
        vec![
            entry(1, "TV", &["Harbor"], 12, 2019),
            entry(2, "TV", &["Harbor Season 2"], 12, 2021),
        ],
        Vec::new(),
    );
    let first = run("Season 01", "[Oak] Harbor - S01E{}.mkv", 1..=2);
    let shelves = [
        shelf(1, "Harbor", Some(1), &borrowed(&first)),
        shelf(
            2,
            "Harbor Season 2",
            Some(2),
            &[
                ("Season 02", "[Oak] Harbor - S02E01.mkv"),
                ("Season 02", "[Oak] Harbor - S02E01.ass"),
                ("Season 02", "[Oak] Harbor - 02.mkv"),
            ],
        ),
    ];
    let story = one(&entries, &shelves);
    let moves = plan(&story, &shelves, &[], Layout::Entries).moves;
    assert_eq!(moves.len(), 3, "{moves:?}");
    for step in &moves {
        assert_eq!((&step.into, step.season), (&Into::Series(2), None));
    }
    // Without its folder, nothing else says that it is of season two.
    let bare = moves.iter().find(|step| step.name.contains("- 02"));
    assert_eq!(
        bare.unwrap().rename.as_deref(),
        Some("Harbor Season 2 - S02E02 [Oak].mkv")
    );
}

#[test]
fn a_season_is_named_after_the_first_one_here() {
    for (name, first, new) in [
        ("Harbor: Low Tide Season 2", "Harbor", "Harbor Season 2"),
        (
            "Harbor: Low Tide Season 2 Part 2",
            "Harbor",
            "Harbor Season 2 Part 2",
        ),
        ("Minato 3rd Season", "Harbor", "Harbor 3rd Season"),
        // The same show, and names that are of one season by themselves.
        ("HARBOR Season 2", "Harbor", "HARBOR Season 2"),
        ("Harbor: Last Light", "Harbor", "Harbor: Last Light"),
        ("Harbor III Part One", "Harbor", "Harbor III Part One"),
    ] {
        assert_eq!(beside(name, first), new, "{name}");
    }
}

#[test]
fn a_special_between_seasons_and_what_lies_beside_them() {
    let mut parts = vec![
        entry(1, "TV", &["Harbor"], 26, 2005),
        entry(2, "TV", &["Harbor: Next Tide"], 10, 2014),
        entry(3, "SPECIAL", &["Harbor: Path of Reeds"], 1, 2014),
        entry(4, "TV", &["Harbor: Next Tide 2"], 10, 2014),
    ];
    for (at, season, first) in [(0, 1, 1), (1, 2, 1), (3, 2, 11)] {
        let count = parts[at].meta.count.unwrap();
        parts[at].numbering = (0..count)
            .map(|n| Aired {
                season,
                number: first + n,
                through: None,
            })
            .collect();
    }
    let entries = linked(parts, Vec::new());
    let mut files = run("Season 01", "[Oak] Harbor - S01E{}.mkv", 1..=26);
    files.extend(run("Season 02", "[Oak] Harbor - S2E{}.mkv", 1..=11));
    files.extend(run("Season 03", "[Oak] Harbor - S03E{}.mkv", 0..=10));
    let shelves = [shelf(1, "Harbor", Some(1), &borrowed(&files))];
    let story = one(&entries, &shelves);
    let mut found = sum(&story);
    found.sort_by_key(|part| part.0);
    assert_eq!(found, [none(26, 1), none(10, 2), none(1, 3), none(10, 4)]);
    assert_eq!(story.lost, Vec::<String>::new());

    let moves = plan(&story, &shelves, &[], Layout::Entries).moves;
    let of = |name: &str| {
        let name = format!("[Oak] Harbor - {name}.mkv");
        let step = moves.iter().find(|step| step.name == name).unwrap();
        let Into::New { entry, .. } = step.into else {
            panic!("{step:?}")
        };
        (entry, step.rename.as_deref())
    };
    assert_eq!(moves.len(), 22);
    assert_eq!(of("S2E10"), (2, None));
    assert_eq!(of("S2E11"), (3, None));
    // Television has no third season, so its number says nothing by itself.
    assert_eq!(of("S03E01"), (4, Some("Harbor - S02E11 [Oak].mkv")));
    assert_eq!(of("S03E00"), (4, None));
}

/// A disc with thirteen episodes, the special numbered as the fourteenth, and
/// the films thrown in as extras.
#[test]
fn a_special_and_films_that_came_with_their_season() {
    let entries = linked(
        vec![
            entry(1, "TV", &["Harbor"], 13, 2018),
            entry(
                2,
                "MOVIE",
                &[
                    "Harbor: Forever and the Lamp",
                    "Harbor Gaiden: Eien no Akari",
                ],
                1,
                2019,
            ),
            entry(3, "MOVIE", &["Harbor: the Movie"], 1, 2020),
        ],
        vec![entry(4, "OVA", &["Harbor: Special"], 1, 2018)],
    );
    let season = run("", "S01E{}-A Letter [0A1B2C3D].mkv", 1..=13);
    let with = |more: &[(&str, &str)]| {
        let mut files = season.clone();
        files.extend(more.iter().map(|(a, b)| ((*a).into(), (*b).into())));
        [shelf(1, "Harbor", Some(1), &borrowed(&files))]
    };
    const SPECIAL: (&str, &str) = ("", "S01E14 [OVA]-Someday [0A1B2C3D].mkv");
    const GAIDEN: (&str, &str) = (
        "Extras",
        "Harbor.Gaiden.2019.1080..Dual.Audio.BDRip.10.bits.DD.x265-OAK.mkv",
    );
    const FILM: (&str, &str) = (
        "Extras",
        "Harbor.The.Movie.1080p.Dual.Audio.BDRip.10.bits.DD.x265-OAK.mkv",
    );
    const OPENING: (&str, &str) = ("Extras", "Harbor - NCOP.mkv");
    let held = |shelves: &[Shelf]| {
        let story = one(&entries, shelves);
        let mut found: Vec<_> = sum(&story).into_iter().map(|p| (p.0, p.1)).collect();
        found.sort_unstable();
        (found, story.lost.len())
    };
    let shelves = with(&[SPECIAL, GAIDEN, FILM, OPENING]);
    assert_eq!(
        held(&shelves),
        (vec![(1, 13), (2, 1), (3, 1), (4, 1)], 0),
        "all of it is here"
    );
    // The number alone will do, but a gap before it says nothing.
    for (name, lost) in [("S01E14-Someday.mkv", 0), ("S01E16-Someday.mkv", 1)] {
        let found = held(&with(&[("", name)]));
        let special = usize::from(lost == 0);
        let parts = vec![(1, 13), (2, 0), (3, 0), (4, special)];
        assert_eq!(found, (parts, lost), "{name}");
    }
    // Two files for one special, or an extra that is no film.
    let twice = with(&[SPECIAL, ("", "S01E15 [OVA]-Again.mkv")]);
    assert_eq!(held(&twice).1, 2);
    for name in ["Harbor.mkv", "Harbor The Movie Trailer.mkv", "Menu.mkv"] {
        let found = held(&with(&[("Extras", name)]));
        assert_eq!(found.0, [(1, 13), (2, 0), (3, 0), (4, 0)], "{name}");
    }

    let story = one(&entries, &shelves);
    let moves = plan(&story, &shelves, &[], Layout::Entries).moves;
    let mut into: Vec<_> = moves
        .iter()
        .map(|step| (step.name.as_str(), step.into.clone(), step.rename.clone()))
        .collect();
    into.sort_by_key(|(_, into, _)| format!("{into:?}"));
    let new = |entry, title: &str| Into::New {
        entry,
        title: title.into(),
    };
    assert_eq!(
        into,
        [
            (GAIDEN.1, new(2, "Harbor: Forever and the Lamp"), None),
            (FILM.1, new(3, "Harbor: the Movie"), None),
            (SPECIAL.1, new(4, "Harbor: Special"), None),
        ]
    );
    // The opening is of the show, even when a single film lay beside it.
    let shelves = with(&[FILM, OPENING]);
    let story = one(&entries, &shelves);
    let moves = plan(&story, &shelves, &[], Layout::Entries).moves;
    assert_eq!(moves.len(), 1);
    assert!(plan(&story, &shelves, &[], Layout::Seasons).is_empty());
}

/// A film that was made into a season as well, under the same name.
#[test]
fn a_film_that_calls_itself_a_movie_is_found_without_the_word() {
    const FILM: &str = "[Oak]Harbor Movie Yakou Ressha_-_(Dual Audio_10bit_BD1080p_x265).mkv";
    let entries = linked(
        vec![
            entry(1, "TV", &["Harbor"], 13, 2018),
            entry(2, "MOVIE", &["Harbor: Yakou Ressha"], 1, 2020),
            entry(
                3,
                "TV",
                &["Harbor Arc", "Harbor: Yakou Ressha (TV)"],
                7,
                2021,
            ),
        ],
        vec![],
    );
    let mut files = run("Season 01", "[Oak]Harbor_-_{}.mkv", 1..=13);
    files.push(("Extras".into(), FILM.into()));
    let shelves = [shelf(1, "Harbor", Some(1), &borrowed(&files))];
    let story = one(&entries, &shelves);
    let moves = plan(&story, &shelves, &[], Layout::Entries).moves;
    let title = "Harbor: Yakou Ressha".to_owned();
    assert_eq!(moves.len(), 1);
    assert_eq!(moves[0].into, Into::New { entry: 2, title });
}

/// The disc of a film brings its menu, and both were filed as extras.
#[test]
fn the_menu_beside_a_film_is_not_the_film() {
    const FILM: &str = "[Oak-Raws] Harbor the Movie [BDRip 3840x1612 HEVC HDR TrueHD].mkv";
    const MENU: &str =
        "[Oak-Raws] Harbor the Movie (BD Menu) [BDRip 3840x2160 HEVC HDR TrueHD].mkv";
    let entries = linked(
        vec![
            entry(1, "TV", &["Harbor"], 13, 2018),
            entry(3, "MOVIE", &["Harbor: the Movie"], 1, 2020),
        ],
        vec![],
    );
    let season = run("", "S01E{}-A Letter.mkv", 1..=13);
    let shelves = [
        shelf(1, "Harbor", Some(1), &borrowed(&season)),
        shelf(
            2,
            "Harbor: the Movie",
            Some(3),
            &[("Extras", FILM), ("Extras", MENU)],
        ),
    ];
    let story = one(&entries, &shelves);
    let found: Vec<_> = sum(&story).into_iter().map(|p| (p.0, p.1)).collect();
    assert_eq!(found, [(1, 13), (3, 1)]);
    assert!(story.twice.is_empty(), "{:?}", story.twice);
    let moves = plan(&story, &shelves, &[], Layout::Entries).moves;
    let moved: Vec<_> = moves.iter().map(|step| step.name.as_str()).collect();
    assert_eq!(moved, [FILM]);
}

#[test]
fn a_file_of_two_episodes_is_both() {
    let entries = linked(vec![entry(1, "TV", &["Harbor"], 6, 2000)], Vec::new());
    let mut files = run("", "[Oak]_Harbor_-_{}_(DVD).mkv", 1..=2);
    files.extend(run("", "[Oak]_Harbor_-_03-{}_(DVD).mkv", 4..=4));
    files.extend(run("", "[Oak]_Harbor_-_{}_(DVD).mkv", 6..=6));
    let shelves = [shelf(1, "Harbor", Some(1), &borrowed(&files))];
    let story = one(&entries, &shelves);
    assert_eq!(sum(&story), [(1, 5, vec!["s01e05".to_owned()])]);
    assert_eq!(story.twice, Vec::<Vec<String>>::new());
    for (name, first) in [
        ("Harbor - S01E03-E04.mkv", Some(3)),
        ("Harbor - S01E03-04.mkv", Some(3)),
        ("Harbor S03-04.mkv", None),
        ("Harbor 2 - 04.mkv", None),
        ("Harbor 1990-04.mkv", None),
    ] {
        assert_eq!(first_of(name, 4), first, "{name}");
    }
}

#[test]
fn a_follow_goes_with_its_season() {
    let entries = linked(
        vec![
            entry(1, "TV", &["Harbor"], 12, 2019),
            entry(2, "TV", &["Harbor Season 2"], 12, 2021),
        ],
        Vec::new(),
    );
    let mut files = run("Season 01", "[Oak] Harbor - S01E{}.mkv", 1..=12);
    files.extend(run("Season 02", "[Oak] Harbor - S02E{}.mkv", 1..=3));
    let shelves = [shelf(1, "Harbor", Some(1), &borrowed(&files))];
    let follow = crate::store::Follow {
        id: 7,
        series_id: 1,
        enabled: true,
        rule: crate::follow::Rule {
            season: Some(2),
            ..Default::default()
        },
        created_at: 0,
        found_at: None,
        late_told_at: None,
    };
    let story = one(&entries, &shelves);
    let found = plan(&story, &shelves, &[follow], Layout::Entries);
    assert_eq!(found.moves.len(), 3);
    let own = &found.follows[0];
    assert_eq!((own.follow, own.season, own.flat), (7, Some(2), true));
    assert_eq!(own.into, found.moves[0].into);
}

/// Groups name a season by its title and count from there, on into the next.
#[test]
fn an_episode_counted_from_a_later_season_is_found() {
    let mut shows = vec![
        entry(1, "TV", &["Harbor"], 25, 2013),
        entry(2, "TV", &["Harbor: Low Tide"], 13, 2022),
        entry(3, "TV", &["Harbor: Low Tide - The Parting"], 13, 2023),
    ];
    // Television has the two as one season.
    for (at, before) in [(1, 0), (2, 13)] {
        shows[at].numbering = (1..=13)
            .map(|n| Aired {
                season: 2,
                number: before + n,
                through: Some(25 + before + n),
            })
            .collect();
    }
    let entries = linked(shows, Vec::new());
    let files = run("", "[Oak] Harbor - S02E{}.mkv", 14..=26);
    let shelf = shelf(1, "Harbor The Parting", Some(3), &borrowed(&files));
    let story = one(&entries, &[shelf]);
    let called = |name: &str, season: Option<u32>, number: u32| {
        let (part, number) = story.episode_called(name, season, number)?;
        let item = part.item(number)?.to_string();
        Some((item, part.held.contains_key(&number)))
    };
    let low = "Harbor Low Tide";
    assert_eq!(called(low, Some(1), 26), Some(("s02e26".into(), true)));
    assert_eq!(called(low, None, 3), Some(("s02e03".into(), false)));
    let parting = "Harbor Low Tide - The Parting";
    for number in [5, 18] {
        let item = Some(("s02e18".into(), true));
        assert_eq!(called(parting, None, number), item, "{number}");
    }
    // Counted from the first season on, which has 25.
    assert_eq!(called(low, None, 27), Some(("s02e02".into(), false)));
    assert_eq!(called(parting, None, 39), Some(("s02e14".into(), true)));
    // Beyond the last, by the number of the season, or by the show's name.
    assert_eq!(called(low, None, 52), None);
    assert_eq!(called(low, Some(2), 14), None);
    assert_eq!(called("Harbor", None, 26), None);
    assert_eq!(called("Lanterns", None, 1), None);
}

#[test]
fn another_show_in_a_folder_below_is_no_second_copy() {
    let entries = linked(
        vec![entry(1, "TV", &["Harbor", "Minato"], 12, 2020)],
        vec![],
    );
    let own = run("Harbor", "[Oak] Harbor - {} [1080p].mkv", 1..=12);
    let mut files = own.clone();
    files.extend(run(
        "Lanterns",
        "[Elm] Paper Lanterns - {} [1080p].mkv",
        1..=3,
    ));
    let story = one(&entries, &[shelf(1, "Harbor", Some(1), &borrowed(&files))]);
    assert!(story.twice.is_empty(), "{:?}", story.twice);
    assert_eq!((story.parts[0].held.len(), story.lost.len()), (12, 3));

    // Its other name is no stranger, and neither is a file beside the first.
    for (folder, name) in [
        ("Elm", "[Elm] Minato - {} [720p].mkv"),
        ("Harbor", "[Elm] Hrbr - {} [720p].mkv"),
    ] {
        let mut files = own.clone();
        files.extend(run(folder, name, 1..=3));
        let story = one(&entries, &[shelf(1, "Harbor", Some(1), &borrowed(&files))]);
        assert_eq!((story.twice.len(), story.lost.len()), (3, 0), "{name}");
    }
}

#[test]
fn a_season_with_a_name_of_its_own_is_found_in_the_folder_of_the_first() {
    let entries = linked(
        vec![
            entry(1, "TV", &["Harbor"], 15, 2009),
            entry(2, "TV", &["Lanterns"], 11, 2012),
        ],
        vec![],
    );
    let mut files = run("Harbor", "[Oak] Harbor - {} [1080p].mkv", 1..=15);
    files.extend(run("Lanterns", "[Oak] Lanterns - {} [1080p].mkv", 1..=11));
    let story = one(
        &entries,
        &[shelf(1, "Harbor Collection", Some(1), &borrowed(&files))],
    );
    assert!(story.twice.is_empty(), "{:?}", story.twice);
    assert!(story.lost.is_empty(), "{:?}", story.lost);
    assert_eq!(sum(&story), [none(15, 1), none(11, 2)]);
}

/// Neither name is that of the film, so none of them says the other is a stranger.
#[test]
fn a_second_copy_of_a_film_among_the_extras_stays_a_copy() {
    let film = entry(2, "MOVIE", &["Harbor Gaiden: The Long Night"], 1, 2010);
    let entries = linked(vec![entry(1, "TV", &["Harbor"], 2, 2009)], vec![film]);
    let name = "[Oak] Harbor Gaiden.mkv";
    let mut files = run("", "[Oak] Harbor - {}.mkv", 1..=2);
    files.push(("Extras".into(), name.into()));
    let shelves = [
        shelf(1, "Harbor", Some(1), &borrowed(&files)),
        shelf(2, "Harbor Gaiden: The Long Night", Some(2), &[("", name)]),
    ];
    let story = one(&entries, &shelves);
    assert!(story.lost.is_empty(), "{:?}", story.lost);
    assert_eq!(story.twice.len(), 1);
}

/// The number is the place among the films. Without a name after it, nobody can
/// say which one it is.
#[test]
fn counted_films_among_the_extras_are_known_by_name() {
    let film = |id, name: &str, native: &str| entry(id, "MOVIE", &[name, native], 1, 2019);
    let entries = linked(
        vec![entry(1, "TV", &["Harbor"], 2, 2017)],
        vec![
            film(2, "Harbor: Low Tide", "Harbor: Hikishio no Yoru"),
            film(3, "Harbor: The Keeper's Lamp", "Harbor: Akari"),
        ],
    );
    let held = |names: [&str; 2]| {
        let mut files = run("", "[Oak] Harbor - {}.mkv", 1..=2);
        files.extend(names.map(|name| ("Extras".to_owned(), name.to_owned())));
        let story = one(&entries, &[shelf(1, "Harbor", Some(1), &borrowed(&files))]);
        let parts = sum(&story).into_iter();
        parts.map(|part| (part.0, part.1)).collect::<Vec<_>>()
    };
    let all = [(1, 2), (2, 1), (3, 1)];
    let names = [
        "[Oak] Harbor Movie 01 - Low Tide.mkv",
        "[Oak] Harbor Movie 02 - The Keeper's Lamp.mkv",
    ];
    assert_eq!(held(names), all);
    let names = [
        "[Elm]Harbor Movie - 01 - Hikishio no Yoru_-_(Dual Audio_10bit_BD1080p_x265).mkv",
        "Harbor.Movie.02-The.Keeper's.Lamp.1080p.Dual.Audio.BDRip.x265-ELM.mkv",
    ];
    assert_eq!(held(names), all);
    let names = [
        "[Oak]Harbor Movie 1 Low Tide_-_01_(10bit_BD1080p_x265).mkv",
        "[Oak]Harbor Movie 2 The Keeper's Lamp_-_02_(10bit_BD1080p_x265).mkv",
    ];
    assert_eq!(held(names), all);
    let names = [
        "[Oak] Harbor Movie 1.mkv",
        "[Oak] Harbor Movie 2 [1080p].mkv",
    ];
    assert_eq!(held(names), [(1, 2), (2, 0), (3, 0)]);
}

/// A film in the folder of its show, which numbers it among its films. A player
/// takes it for an episode there.
#[test]
fn a_counted_film_beside_the_episodes_gets_its_own_folder() {
    let entries = linked(
        vec![
            entry(1, "TV", &["Harbor"], 12, 2018),
            entry(
                2,
                "MOVIE",
                &["Harbor Movie: High Tide", "Harbor: High Tide"],
                1,
                2019,
            ),
        ],
        vec![],
    );
    let mut files = run("", "[Oak] Harbor - S01E{}.mkv", 1..=12);
    files.push((
        String::new(),
        "[Oak] Harbor - Movie 01 - High Tide.mkv".into(),
    ));
    let shelves = [shelf(1, "Harbor", Some(1), &borrowed(&files))];
    let story = one(&entries, &shelves);
    let moves = plan(&story, &shelves, &[], Layout::Entries).moves;
    let names: Vec<_> = moves.iter().map(|step| step.name.as_str()).collect();
    assert_eq!(names, ["[Oak] Harbor - Movie 01 - High Tide.mkv"]);
    assert!(matches!(&moves[0].into, Into::New { entry: 2, .. }));
}
