use std::path::Path;

use tsukai_core::store::{FileState, JobFile, Meta};
use tsukai_core::story::{Link, Relation};
use tsukai_drive::Drive;
use tsukai_drive::fake::FakeDrive;

use super::*;
use crate::tests::Case;

fn entry(id: u64, title: &str, count: u32, sequel: Option<u64>) -> Entry {
    Entry {
        id,
        format: Some("TV".into()),
        start: Some((2000 + id as u32, 1, 1)),
        meta: Meta {
            anilist_id: Some(id),
            titles: vec![title.into()],
            count: Some(count),
            status: Some("FINISHED".into()),
            ..Meta::default()
        },
        links: sequel
            .map(|id| Link {
                relation: Relation::Sequel,
                id,
            })
            .into_iter()
            .collect(),
        ..Entry::default()
    }
}

/// `Harbor` with two seasons in folders and a follow for the second.
async fn harbor() -> Case {
    let case = Case::new(Kind::Anime);
    let empty = tempfile::NamedTempFile::new().unwrap();
    let drive = &case.drive;
    let show = drive
        .create_folder(FakeDrive::ROOT, "Harbor")
        .await
        .unwrap();
    for season in 1..=2 {
        let name = format!("Season {season:02}");
        let folder = drive.create_folder(&show, &name).await.unwrap();
        for number in 1..=2 {
            let name = format!("[Oak] Harbor - S{season:02}E{number:02}.mkv");
            put(drive, &folder, &name, empty.path()).await;
        }
    }
    let store = &case.app.store;
    let first = entry(1, "Harbor", 2, Some(2));
    store.set_meta(case.series, Some(&first.meta)).unwrap();
    store.put_entry(&first, now()).unwrap();
    store
        .put_entry(&entry(2, "Harbor Season 2", 3, None), now())
        .unwrap();
    case.follow(Rule {
        season: Some(2),
        ..Rule::default()
    });
    upkeep::scan_all(&case.app).await.unwrap();
    case
}

async fn put(drive: &FakeDrive, folder: &str, name: &str, from: &Path) {
    drive.upload(folder, name, from).await.unwrap();
}

fn lay_out(case: &Case, to: Layout) {
    choose(&case.app, &Choice::Layout { to }).unwrap();
}

async fn arrange_all(case: &Case) -> Result<Vec<String>> {
    let steps = preview(&case.app, 1)?;
    let seen: Vec<String> = steps.into_iter().map(|step| step.uid).collect();
    arrange(&case.app, 1, &seen).await
}

const APART: [&str; 7] = [
    "Harbor Season 2/",
    "Harbor Season 2/[Oak] Harbor - S02E01.mkv",
    "Harbor Season 2/[Oak] Harbor - S02E02.mkv",
    "Harbor/",
    "Harbor/Season 01/",
    "Harbor/Season 01/[Oak] Harbor - S01E01.mkv",
    "Harbor/Season 01/[Oak] Harbor - S01E02.mkv",
];

#[tokio::test]
async fn what_is_missing_is_told_and_where_it_goes() {
    let case = harbor().await;
    let found = collection(&case.app).unwrap();
    let story = &found.stories[0];
    assert_eq!(story.story.title, "Harbor");
    assert_eq!(story.story.parts[1].wanted[0].to_string(), "s02e03");
    assert_eq!(story.into[&2], case.series);
    assert_eq!((story.moves, story.by_seasons, story.by_entries), (0, 0, 2));
}

#[tokio::test]
async fn a_season_moves_out_and_its_follow_goes_along() {
    let case = harbor().await;
    lay_out(&case, Layout::Entries);
    let steps = preview(&case.app, 1).unwrap();
    assert_eq!(steps[0].from, "Harbor/Season 02/[Oak] Harbor - S02E01.mkv");
    assert_eq!(steps[0].to, "Harbor Season 2/[Oak] Harbor - S02E01.mkv");
    assert_eq!(arrange_all(&case).await.unwrap(), Vec::<String>::new());
    assert_eq!(case.drive.paths(), APART);

    // The next episode of that season joins it.
    case.engine.release(
        1,
        "[Oak] Harbor - S02E03 [1080p]",
        &[("[Oak] Harbor - S02E03.mkv", b"three")],
    );
    case.run().await;
    let paths = case.drive.paths();
    assert!(
        paths.contains(&"Harbor Season 2/[Oak] Harbor - S02E03.mkv".into()),
        "{paths:?}"
    );
    // And back again, which leaves no empty folder.
    lay_out(&case, Layout::Seasons);
    arrange_all(&case).await.unwrap();
    let paths = case.drive.paths();
    assert_eq!(
        paths.iter().filter(|path| path.ends_with('/')).count(),
        3,
        "{paths:?}"
    );
    assert!(paths.contains(&"Harbor/Season 02/[Oak] Harbor - S02E03.mkv".into()));
}

#[tokio::test]
async fn a_move_cut_short_is_finished_after_a_restart() {
    for operation in [
        "create_folder",
        "entry",
        "children",
        "move_to",
        "trash",
        "scan",
    ] {
        let mut case = harbor().await;
        lay_out(&case, Layout::Entries);
        case.drive.fail_next(operation);
        assert!(arrange_all(&case).await.is_err(), "{operation}");
        case.restart();
        resume(&case.app).await.unwrap();
        assert_eq!(case.drive.paths(), APART, "{operation}");
        // Nothing but the emptied folder went to the trash.
        assert_eq!(case.drive.trashed().len(), 1, "{operation}");
        upkeep::scan_all(&case.app).await.unwrap();
        let story = &collection(&case.app).unwrap().stories[0];
        assert_eq!(story.moves, 0, "{operation}");
        let follow = &case.app.store.follows().unwrap()[0];
        assert!(
            follow.rule.flat && follow.series_id != case.series,
            "{operation}"
        );
    }
}

#[tokio::test]
async fn only_what_was_looked_at_is_done() {
    let case = harbor().await;
    lay_out(&case, Layout::Entries);
    let before = case.drive.paths();
    assert!(arrange(&case.app, 1, &["v~other".into()]).await.is_err());
    choose(
        &case.app,
        &Choice::Own {
            key: 1,
            to: Some(Layout::AsIs),
        },
    )
    .unwrap();
    assert!(arrange_all(&case).await.is_err());
    assert_eq!(case.drive.paths(), before);

    // A file of that name is there already: neither is touched.
    choose(&case.app, &Choice::Own { key: 1, to: None }).unwrap();
    let folder = case.drive.create_folder(FakeDrive::ROOT, "Harbor Season 2");
    let folder = folder.await.unwrap();
    let other = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(other.path(), "other").unwrap();
    put(
        &case.drive,
        &folder,
        "[Oak] Harbor - S02E01.mkv",
        other.path(),
    )
    .await;
    let stayed = arrange_all(&case).await.unwrap();
    assert_eq!(stayed, ["[Oak] Harbor - S02E01.mkv"]);
    let paths = case.drive.paths();
    assert!(paths.contains(&"Harbor/Season 02/[Oak] Harbor - S02E01.mkv".into()));
    assert!(paths.contains(&"Harbor Season 2/[Oak] Harbor - S02E02.mkv".into()));
    assert!(case.drive.trashed().is_empty());
}

/// A download given up again leaves the season to be found like any other.
#[tokio::test]
async fn a_season_that_was_given_up_has_no_place_yet() {
    let case = harbor().await;
    lay_out(&case, Layout::Entries);
    let store = &case.app.store;
    let third = entry(3, "Harbor Dawn", 2, None);
    store
        .put_entry(&entry(2, "Harbor Season 2", 3, Some(3)), now())
        .unwrap();
    store.put_entry(&third, now()).unwrap();
    let root = store.roots().unwrap()[0].id;
    let id = store
        .add_series(root, "Harbor Dawn", Some(&third.meta), 1)
        .unwrap();
    let place = place_of(&case.app, 3).unwrap().unwrap();
    assert_eq!((place.season, place.before), (Some(3), 0));
    assert_eq!(place.wanted.len(), 2);

    let told = |case: &Case| {
        let story = collection(&case.app).unwrap().stories.remove(0);
        (story.into.get(&3).copied(), story.coming.contains(&3))
    };
    assert_eq!(told(&case), (None, false));

    // The release counts the season as its own first.
    let file = JobFile {
        index: 0,
        series_id: id,
        follow_id: None,
        path: "Harbor Dawn - 01.mkv".into(),
        size: 1,
        item: "s01e01".parse().unwrap(),
        version: 1,
        companion: false,
        replace_chapters: false,
        rule: Rule::default(),
        state: FileState::Wanted,
        node_uid: None,
        error: None,
    };
    let (job, _) = store.queue("ab", "x", "Harbor Dawn", &[file], 1).unwrap();
    assert_eq!(told(&case), (Some(id), true));
    crate::pipeline::cancel(&case.app, job).await.unwrap();
    assert_eq!(told(&case), (None, false));
    assert!(case.app.store.series(id).unwrap().is_none());
}

/// AniList calls it `Season 2 Part 2`, and nobody else does.
#[tokio::test]
async fn a_season_that_looks_like_another_show_gets_a_better_name() {
    let mut case = harbor().await;
    lay_out(&case, Layout::Entries);
    arrange_all(&case).await.unwrap();
    let store = &case.app.store;
    for own in [
        entry(2, "Harbor: Low Tide Season 2", 3, Some(3)),
        entry(3, "Harbor: Low Tide Season 3", 3, None),
    ] {
        store.put_entry(&own, now()).unwrap();
    }
    let told = |case: &Case| collection(&case.app).unwrap().stories.remove(0).renames;
    assert_eq!(told(&case), []);
    // One that is still to come is named well from the start.
    let place = place_of(&case.app, 3).unwrap().unwrap();
    assert_eq!(place.folder.as_deref(), Some("Harbor Season 3"));

    let all = store.all_series().unwrap();
    let second = all.iter().find(|own| own.title == "Harbor Season 2");
    let id = second.unwrap().id;
    store
        .set_series_title(id, "Harbor: Low Tide Season 2")
        .unwrap();
    let better = Rename {
        series: id,
        from: "Harbor: Low Tide Season 2".into(),
        to: "Harbor Season 2".into(),
    };
    assert_eq!(told(&case), [better]);
    case.restart();
    lay_out(&case, Layout::Seasons);
    assert_eq!(told(&case), []);
}

#[test]
fn half_a_season_is_found_by_the_name_of_its_show() {
    let place = Place {
        into: None,
        group: None,
        season: Some(2),
        before: 12,
        folder: None,
        count: Some(12),
        wanted: Vec::new(),
        show: ["Harbor", "Harbor: Low Tide", "Minato"]
            .map(String::from)
            .into(),
    };
    let words = |place: &Place| -> Vec<String> {
        let searches = place.searches().into_iter();
        searches
            .map(|(name, rest)| format!("{name} {rest}"))
            .collect()
    };
    assert_eq!(
        words(&place),
        [
            "Harbor Season 2",
            "Harbor S02",
            "Minato Season 2",
            "Minato S02"
        ]
    );
    for title in [
        "[Oak] Harbor (Season 2) [1080p] (Batch)",
        "[Oak] Harbor (Seasons 1-3) [1080p]",
        "[Oak] Harbor Low Tide - S02E13 [1080p]",
        "[Oak] Minato - S02E24 [1080p]",
    ] {
        assert!(place.is_in(title), "{title}");
    }
    for title in [
        "[Oak] Harbor (Season 3) [1080p] (Batch)",
        "[Oak] Harbor - S02E12 [1080p]",
        "[Oak] Harbor - S02E25 [1080p]",
        "[Oak] Paper Lanterns (Season 2) [1080p] (Batch)",
    ] {
        assert!(!place.is_in(title), "{title}");
    }
}

/// While the second season comes out, a site's newest releases are all of it.
#[tokio::test]
async fn the_first_season_is_found_behind_a_later_one() {
    let case = Case::new(Kind::Anime);
    let store = &case.app.store;
    store
        .put_entry(&entry(11, "Lanterns", 12, Some(12)), now())
        .unwrap();
    store
        .put_entry(&entry(12, "Lanterns: Dusk", 12, None), now())
        .unwrap();
    // Nothing of the show is in the library.
    let place = place_of(&case.app, 11).unwrap().unwrap();
    assert!(place.is_first());
    let words = ["Season 1", "S01"].map(|rest| ("Lanterns".to_owned(), rest.to_owned()));
    assert_eq!(place.searches(), words);
    assert_eq!((place.wanted.len(), place.into), (0, None));
    let later = place_of(&case.app, 12).unwrap().unwrap();
    assert_eq!((later.season, later.is_first()), (Some(2), false));
    assert!(place_of(&case.app, 13).unwrap().is_none());

    let titles = [
        "[Oak] Lanterns - S02E03 [1080p]",
        "[Oak] Lanterns (Season 2) [1080p] (Batch)",
        "[Oak] Lanterns Dusk - 03 [1080p]",
        "[Elm] Lanterns - S01E03 [1080p]",
        "[Elm] Lanterns (Seasons 1-2) [1080p] (Batch)",
        "[Elm] Lanterns - 04 [1080p]",
    ];
    for (id, title) in titles.iter().enumerate() {
        let file = format!("{title}.mkv");
        case.engine.release(id as u8, title, &[(&file, b"video")]);
    }
    case.with_source();
    let found = async |id: u64, name: &str| {
        let names = [name.to_owned()];
        let found = crate::discover::search_entry(&case.app, id, &names).await;
        let mut found: Vec<String> = found.unwrap().into_iter().map(|e| e.title).collect();
        found.sort_by_key(|title| titles.iter().position(|own| own == title));
        found
    };
    assert_eq!(found(11, "Lanterns").await, titles[3..]);
    // A later one may go by any number, so a person chooses.
    assert_eq!(found(12, "Lanterns").await, titles);
}

/// A site's newest releases are all of the second season. What the page of the
/// series shows is looked for by season too, and counted as the library does.
#[tokio::test]
async fn a_series_page_finds_what_newer_releases_hide() {
    let case = harbor().await;
    let titles = [
        "[Elm] Harbor - S01E01 [720p]",
        "[Elm] Harbor (Season 1) [720p] (Batch)",
        "[Oak] Harbor Season 2 - 03 [720p]",
        "[Oak] Harbor Season 2 - 02 [720p]",
    ];
    for (id, title) in titles.iter().enumerate() {
        let file = format!("{title}.mkv");
        case.engine.release(id as u8, title, &[(&file, b"video")]);
    }
    case.engine.cut_off(2);
    case.with_source();
    let series = case.app.store.series(case.series).unwrap().unwrap();
    let offers = crate::discover::offers(&case.app, &series, None)
        .await
        .unwrap();
    let mut found: Vec<_> = offers
        .iter()
        .map(|offer| {
            let item = offer.item.as_ref().map(ToString::to_string);
            (offer.title.as_str(), item, offer.owned)
        })
        .collect();
    found.sort_by_key(|(title, ..)| titles.iter().position(|own| own == title));
    let episode = |item: &str| Some(item.to_owned());
    assert_eq!(
        found,
        [
            (titles[0], episode("s01e01"), true),
            (titles[1], None, false),
            (titles[2], episode("s02e03"), false),
            (titles[3], episode("s02e02"), true),
        ]
    );
}

/// Matched is not the same as looked up, and nobody has to do it by hand.
#[tokio::test]
async fn a_series_nobody_looked_up_yet_is_not_called_unmatched() {
    let case = Case::new(Kind::Anime);
    let store = &case.app.store;
    let known = entry(11, "Harbor", 12, None);
    let lists = |case: &Case| {
        let all = collection(&case.app).unwrap();
        (all.pending.len(), all.unmatched.len())
    };
    assert_eq!(lists(&case), (0, 1));
    store.set_meta(case.series, Some(&known.meta)).unwrap();
    assert_eq!(lists(&case), (1, 0));
    store.put_entry(&known, now()).unwrap();
    assert_eq!(lists(&case), (0, 0));
}

/// Two folders with one entry: a person has to say which match is wrong.
#[tokio::test]
async fn two_series_with_one_entry_are_pointed_out() {
    let case = Case::new(Kind::Anime);
    let empty = tempfile::NamedTempFile::new().unwrap();
    for (folder, file) in [
        ("Harbor", "Harbor - S01E01.mkv"),
        ("Low Tide", "Low Tide - S01E01.mkv"),
        ("Lanterns", "Lanterns - S01E01.mkv"),
    ] {
        let own = case.drive.create_folder(FakeDrive::ROOT, folder).await;
        put(&case.drive, &own.unwrap(), file, empty.path()).await;
    }
    upkeep::scan_all(&case.app).await.unwrap();
    let store = &case.app.store;
    let known = entry(11, "Harbor", 12, None);
    let other = entry(12, "Lanterns", 12, None);
    for series in store.all_series().unwrap() {
        let meta = match series.title.as_str() {
            "Lanterns" => &other.meta,
            _ => &known.meta,
        };
        store.set_meta(series.id, Some(meta)).unwrap();
    }
    let shared = collection(&case.app).unwrap().shared;
    let titles: Vec<Vec<&str>> = shared
        .iter()
        .map(|own| own.iter().map(|(_, title)| title.as_str()).collect())
        .collect();
    assert_eq!(titles, [["Harbor", "Low Tide"]]);
}

#[tokio::test]
async fn films_that_only_share_a_folder_get_their_own() {
    let mut case = Case::new(Kind::Anime);
    let empty = tempfile::NamedTempFile::new().unwrap();
    let drive = &case.drive;
    let folder = drive.create_folder(FakeDrive::ROOT, "Harbor").await;
    let folder = folder.unwrap();
    for (name, file) in [
        ("Low Tide", "[Oak]Low Tide_-_(Dual Audio_x265).mkv"),
        ("Paper Boats", "[Oak]Paper Boats_-_(Dual Audio_x265).mkv"),
        ("Nobody Knows", "[Oak]Nobody Knows_-_(Dual Audio_x265).mkv"),
    ] {
        let own = drive.create_folder(&folder, name).await.unwrap();
        put(drive, &own, file, empty.path()).await;
    }
    let store = &case.app.store;
    for (id, title) in [(7, "LOW TIDE"), (8, "Paper Boats")] {
        let film = Entry {
            format: Some("MOVIE".into()),
            ..entry(id, title, 1, None)
        };
        store.put_entry(&film, now()).unwrap();
    }
    upkeep::scan_all(&case.app).await.unwrap();
    let found = collection(&case.app).unwrap();
    assert_eq!((found.boxes[0].known, found.boxes[0].all), (2, 3));
    assert!(found.unmatched.is_empty());

    let steps = preview_films(&case.app, case.series).unwrap();
    let mut seen: Vec<String> = steps.into_iter().map(|step| step.uid).collect();
    assert!(
        arrange_films(&case.app, case.series, &seen[..1])
            .await
            .is_err()
    );
    seen.reverse();
    case.drive.fail_next("move_to");
    assert!(arrange_films(&case.app, case.series, &seen).await.is_err());
    case.restart();
    resume(&case.app).await.unwrap();
    assert_eq!(
        case.drive.paths(),
        [
            "Harbor/",
            "Harbor/Nobody Knows/",
            "Harbor/Nobody Knows/[Oak]Nobody Knows_-_(Dual Audio_x265).mkv",
            "Low Tide/",
            "Low Tide/[Oak]Low Tide_-_(Dual Audio_x265).mkv",
            "Paper Boats/",
            "Paper Boats/[Oak]Paper Boats_-_(Dual Audio_x265).mkv",
        ]
    );
    let found = collection(&case.app).unwrap();
    assert_eq!((found.stories.len(), found.boxes.len()), (2, 0));
}

#[tokio::test]
async fn a_folder_is_matched_by_what_is_in_it() {
    let case = Case::new(Kind::Anime);
    let empty = tempfile::NamedTempFile::new().unwrap();
    let store = &case.app.store;
    let film = |id: u64, title: &str| Entry {
        format: Some("MOVIE".into()),
        ..entry(id, title, 1, None)
    };
    let mut ebb = film(3, "Harbor: Ebb & Flood");
    ebb.meta.titles.push("Harbor: Ebb (Whole)²".into());
    ebb.links.push(Link {
        relation: Relation::Prequel,
        id: 1,
    });
    let show = entry(1, "Harbor", 1, Some(3));
    for entry in [&show, &ebb] {
        store.put_entry(entry, now()).unwrap();
    }
    store.set_meta(case.series, Some(&show.meta)).unwrap();
    for (folder, file) in [
        ("Harbor", "[Oak] Harbor - 01.mkv"),
        ("Harbor - Ebb²", "[Elm] Harbor - Ebb (Whole)²-007.mkv"),
        ("Another", "Another Film.mkv"),
    ] {
        let own = case.drive.create_folder(FakeDrive::ROOT, folder).await;
        put(&case.drive, &own.unwrap(), file, empty.path()).await;
    }
    upkeep::scan_all(&case.app).await.unwrap();
    match_by_files(&case.app).unwrap();
    let matched: Vec<_> = store
        .all_series()
        .unwrap()
        .iter()
        .map(|series| (series.title.clone(), anilist_id(series)))
        .collect();
    assert_eq!(
        matched,
        [
            ("Another".into(), None),
            ("Harbor".into(), Some(1)),
            ("Harbor - Ebb²".into(), Some(3)),
        ]
    );
}
