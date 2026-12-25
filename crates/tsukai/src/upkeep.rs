//! Keeping the picture of the library fresh, and noticing trouble.

use std::collections::HashMap;

use anyhow::Result;
use tsukai_core::follow::Match;
use tsukai_core::release::{Kind, Release};
use tsukai_core::store::{EventKind, Follow, Root};
use tsukai_drive::is_signed_out;

use crate::anilist::BATCH;
use crate::app::{App, now};
use crate::propose::search_address;

/// A VPN that is away for less than this is reconnecting, not down.
const VPN_PATIENCE: i64 = 10 * 60;
const DAY: i64 = 86_400;

/// Scan the libraries that changed.
pub async fn scan_all(app: &App) -> Result<()> {
    app.store.forget_empty_jobs()?;
    for root in app.store.roots()? {
        match scan(app, &root, false).await {
            Err(e) if is_signed_out(&e) => {
                app.tell_signed_out();
                return Ok(());
            }
            Err(e) => tracing::warn!("could not scan {}: {e:#}", root.name),
            Ok(()) => {}
        }
    }
    Ok(())
}

/// Try the libraries again that could not be read, so that nobody is told of a
/// trouble that is over.
pub async fn scan_failed(app: &App) -> Result<()> {
    let failed: Vec<i64> = app.health.lock().scan_errors.keys().copied().collect();
    for id in failed {
        let Some(root) = app.store.root(id)? else {
            continue;
        };
        if let Err(e) = scan(app, &root, false).await {
            tracing::debug!("{} still cannot be read: {e:#}", root.name);
        }
    }
    Ok(())
}

/// Read a library again if anything in it changed, or in any case with `force`,
/// and keep in mind whether that worked.
pub async fn scan(app: &App, root: &Root, force: bool) -> Result<()> {
    let result = look(app, root, force).await;
    // One that was removed in the meantime is nobody's trouble any more.
    let here = app.store.root(root.id)?.is_some();
    let mut health = app.health.lock();
    match &result {
        Err(e) if here && is_signed_out(e) => {}
        Err(e) if here => {
            let error = format!("{}: {e:#}", root.name);
            health.scan_errors.insert(root.id, error);
        }
        _ => {
            health.scan_errors.remove(&root.id);
        }
    }
    result
}

async fn look(app: &App, root: &Root, force: bool) -> Result<()> {
    if !force && root.scanned_at.is_some() && !app.drive.changed(&root.uid).await? {
        return Ok(());
    }
    let _shelf = app.shelf.lock().await;
    let found = app.drive.scan(&root.uid, root.kind).await?;
    app.store.record_scan(root.id, &found, now())?;
    tracing::info!(root = root.name, series = found.len(), "library scanned");
    Ok(())
}

/// Tell once when the engine or its VPN stays away, and once when it is back.
pub async fn watch_engine(app: &App) {
    let fine = match app.engine.status().await {
        Ok(status) => status.ready && (status.protected || status.device.is_none()),
        Err(_) => false,
    };
    let mut health = app.health.lock();
    if fine {
        health.engine_down_since = None;
        if std::mem::take(&mut health.engine_told) {
            drop(health);
            app.tell(EventKind::Vpn, None, "The VPN is back; downloads go on.");
        }
        return;
    }
    let since = *health.engine_down_since.get_or_insert_with(now);
    if now() - since >= VPN_PATIENCE && !health.engine_told {
        health.engine_told = true;
        drop(health);
        app.tell(
            EventKind::Vpn,
            None,
            "The VPN or the download engine is down. Nothing is downloaded until it is back.",
        );
    }
}

/// Remind of the VPN key two weeks before it runs out, once for each date.
pub fn watch_key(app: &App) -> Result<()> {
    let Some(date) = app.settings()?.vpn_key_expires else {
        return Ok(());
    };
    let Ok(day) = chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d") else {
        return Ok(());
    };
    let left = (day - chrono::Utc::now().date_naive()).num_days();
    let told: Option<String> = app.store.setting("vpn_key_told")?;
    if left <= 14 && told.as_deref() != Some(&date) {
        app.tell(
            EventKind::Vpn,
            None,
            &format!("The VPN key runs out on {date}. Make a new one before then."),
        );
        app.store.set_setting("vpn_key_told", &date)?;
    }
    Ok(())
}

/// Notice groups that have gone quiet, and say who else has the next one.
pub async fn watch_late(app: &App) -> Result<()> {
    let settings = app.settings()?;
    if settings.late_days == 0 {
        return Ok(());
    }
    for follow in app.store.follows()? {
        // A show nobody has released yet is watched in its own way.
        if !follow.enabled || follow.rule.waits.is_some() {
            continue;
        }
        // One that never found anything may look for the wrong name, but may
        // also just have been set up.
        let (since, patience) = match follow.found_at {
            Some(found_at) => (found_at, i64::from(settings.late_days)),
            None => (follow.created_at, i64::from(settings.late_days).max(14)),
        };
        let quiet = (now() - since) / DAY;
        if follow.late_told_at.is_some() || quiet < patience {
            continue;
        }
        let Some(series) = app.store.series(follow.series_id)? else {
            continue;
        };
        let ended = series
            .meta
            .as_ref()
            .and_then(|meta| meta.status.as_deref())
            .is_some_and(|status| matches!(status, "FINISHED" | "CANCELLED" | "HIATUS"));
        if ended {
            continue;
        }
        let group = follow.rule.group.as_deref().unwrap_or("anyone");
        let mut text = format!("{}: nothing from {group} for {quiet} days.", series.title);
        if follow.found_at.is_none() {
            text = format!(
                "{}: its follow has never found anything in {quiet} days. \
                 Look at the names and the group it goes by.",
                series.title
            );
        }
        let others = others(app, &follow, &settings).await;
        if !others.is_empty() {
            text.push_str(&format!(" Others have a newer one: {}.", others.join(", ")));
        }
        app.tell(EventKind::Late, Some(series.id), &text);
        app.store.follow_late_told(follow.id, now())?;
    }
    Ok(())
}

/// Groups with something this library lacks. Only ever told, never taken.
async fn others(app: &App, follow: &Follow, settings: &crate::config::Settings) -> Vec<String> {
    let mut rule = follow.rule.clone();
    rule.group = None;
    rule.edition = Default::default();
    let (Ok(library), Some(title)) = (
        app.store.library(follow.series_id),
        rule.titles.first().cloned(),
    ) else {
        return Vec::new();
    };
    let last = library.keys().max().cloned();
    let mut groups = Vec::new();
    let kind = rule.kind;
    for source in settings.sources.iter().filter(|s| s.kind == kind) {
        let Ok(entries) = app.engine.feed(&search_address(&source.url, &title)).await else {
            continue;
        };
        if crate::watch::learn(app, Some(follow.series_id), &mut rule, &entries)
            .await
            .is_err()
        {
            continue;
        }
        for entry in entries {
            let Match::One(item) = rule.judge(&entry.title) else {
                continue;
            };
            if library.contains_key(&item) || last.as_ref().is_some_and(|last| item < *last) {
                continue;
            }
            if let Some(group) = Release::parse(&entry.title, rule.kind).group
                && !groups.contains(&group)
            {
                groups.push(group);
            }
        }
    }
    groups.truncate(5);
    groups
}

/// Look up series that have no details yet, and refresh those still running.
pub async fn describe(app: &App) -> Result<()> {
    let anilist = &app.anilist;
    if !app.settings()?.anilist {
        return Ok(());
    }
    let mut open = Vec::new();
    for series in app.store.all_series()? {
        // What else there is, is nobody's business.
        if series.kind == Kind::Other {
            continue;
        }
        let known = series.meta.as_ref();
        let id = known.and_then(|meta| meta.anilist_id);
        // Looked up before without a certain match: a person chooses.
        if known.is_some() && id.is_none() {
            continue;
        }
        let settled = known.is_some_and(|meta| meta.status.as_deref() == Some("FINISHED"));
        let has_cover = app.store.cover(series.id)?.is_some();
        if settled && has_cover {
            continue;
        }
        open.push((series, id, has_cover));
    }
    let mut known = HashMap::new();
    for kind in [Kind::Anime, Kind::Manga] {
        let ids: Vec<u64> = open
            .iter()
            .filter(|(series, ..)| series.kind == kind)
            .filter_map(|(_, id, _)| *id)
            .collect();
        for ids in ids.chunks(BATCH) {
            match anilist.by_ids(ids, kind).await {
                Ok(found) => known.extend(found),
                Err(e) => {
                    tracing::warn!("AniList could not be asked: {e:#}");
                    return Ok(());
                }
            }
        }
    }
    for (series, id, has_cover) in open {
        let found = match id {
            Some(id) => match known.get(&id) {
                Some(found) => Ok(Some(found.clone())),
                // Taken off AniList: what is known stays.
                None => continue,
            },
            None => anilist.identify(&series.title, series.kind).await,
        };
        match found {
            Ok(Some(found)) => {
                app.store.set_meta(series.id, Some(&found.meta))?;
                if !has_cover && let Some(address) = &found.meta.cover {
                    match anilist.cover(address).await {
                        Ok((kind, bytes)) => app.store.set_cover(series.id, &kind, &bytes)?,
                        Err(e) => tracing::debug!("no cover for {}: {e:#}", series.title),
                    }
                }
            }
            Ok(None) => app.store.set_meta(series.id, Some(&Default::default()))?,
            Err(e) => {
                tracing::warn!("AniList could not be asked: {e:#}");
                return Ok(());
            }
        }
    }
    Ok(())
}
