//! The service's loops.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::task::JoinSet;
use tsukai_core::store::{EventKind, Store};
use tsukai_drive::{Account, SessionStore};
use tsukai_engine::EngineClient;

use crate::anilist::AniList;
use crate::app::App;
use crate::config::Config;
use crate::mail::{self, Mailer};
use crate::numbering::AniZip;
use crate::{backup, collection, errands, openings, pipeline, upkeep, watch, web};

pub fn account(config: &Config) -> Result<Account> {
    let data = &config.paths.data;
    let store = match &config.paths.session_key {
        Some(key) => SessionStore::open(data.join("proton-session"), key, false)?,
        None => {
            tracing::warn!(
                "paths.session_key is not set, so the key that opens the Proton session is kept \
                 beside it. Whoever copies the data folder has both"
            );
            SessionStore::open(data.join("proton-session"), &data.join("session.key"), true)?
        }
    };
    Account::open(store)
}

pub async fn run(config: Config, embedded_engine: bool) -> Result<()> {
    std::fs::create_dir_all(&config.paths.data)
        .with_context(|| format!("could not create {}", config.paths.data.display()))?;
    let account = Arc::new(account(&config)?);
    let store = Store::open(&config.paths.data.join("tsukai.db"))?;
    let engine = Arc::new(EngineClient::new(&config.engine.socket)?);
    let app = Arc::new(App::new(
        store,
        account.clone(),
        engine,
        AniList::new()?,
        AniZip::new()?,
        config.paths.downloads.clone(),
        config.paths.data.join("backups"),
    ));
    let mailer = config
        .mail
        .as_ref()
        .map(Mailer::new)
        .transpose()?
        .map(Arc::new);

    let mut tasks = JoinSet::new();
    if embedded_engine {
        tasks.spawn(tsukai_engine::run(config.engine_config(), stopped()));
    }
    tasks.spawn(web::serve(
        web::Web::new(app.clone(), account, mailer.clone(), &config.web)?,
        config.web.listen.clone(),
        stopped(),
    ));
    tasks.spawn(jobs(app.clone()));
    tasks.spawn(uploads(app.clone()));
    tasks.spawn(feeds(app.clone()));
    tasks.spawn(run_errands(app.clone()));
    tasks.spawn(every(60, app.clone(), |app| async move {
        upkeep::watch_engine(&app).await;
        Ok(())
    }));
    tasks.spawn(every(6 * 3600, app.clone(), |app| async move {
        upkeep::watch_key(&app)?;
        upkeep::watch_late(&app).await
    }));
    tasks.spawn(scans(app.clone()));
    // Apart from the scans, which would wait an hour for the first round.
    tasks.spawn(every(300, app.clone(), |app| async move {
        openings::read(&app).await
    }));
    tasks.spawn(every(3600, app.clone(), |app| async move {
        let today = chrono::Utc::now().date_naive();
        let own = app.clone();
        let made = tokio::task::spawn_blocking(move || backup::daily(&own, today)).await?;
        let failed = made.is_err();
        let told = std::mem::replace(&mut app.health.lock().backup_told, failed);
        if failed && !told {
            let text = "The daily copy of the database could not be made. The log says why.";
            app.tell(EventKind::Disk, None, text);
        }
        made
    }));
    // Apart from the copies here, which do not wait for an upload.
    tasks.spawn(every(3600, app.clone(), |app| async move {
        backup::weekly(&app, chrono::Utc::now().date_naive()).await
    }));
    tasks.spawn(every(60, app.clone(), move |app| {
        let mailer = mailer.clone();
        async move {
            let result = mail::deliver(&app, mailer.as_deref()).await;
            // Shown in the interface: a mail about it would not arrive.
            app.health.lock().mail_error = result.as_ref().err().map(|e| format!("{e:#}"));
            result
        }
    }));

    // The first to end ends the service: on a signal all of them do, and a part
    // that failed needs the process started again.
    let result = match tasks.join_next().await {
        Some(result) => result?,
        None => Ok(()),
    };
    // Give the other one of engine and web server a moment to finish. Nothing
    // else ends by itself.
    if embedded_engine && result.is_ok() {
        let _ = tokio::time::timeout(Duration::from_secs(8), tasks.join_next()).await;
    }
    result
}

/// SIGTERM, as Docker sends it, or Ctrl+C.
pub async fn stopped() {
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    tokio::select! {
        () = terminate => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}

/// Run `work` again and again. A failure is logged and the next round comes.
async fn every<F>(seconds: u64, app: Arc<App>, work: impl Fn(Arc<App>) -> F) -> Result<()>
where
    F: Future<Output = Result<()>>,
{
    loop {
        if let Err(e) = work(app.clone()).await {
            tracing::warn!("{e:#}");
        }
        tokio::time::sleep(Duration::from_secs(seconds)).await;
    }
}

async fn jobs(app: Arc<App>) -> Result<()> {
    loop {
        if let Err(e) = pipeline::advance(&app).await {
            tracing::warn!("{e:#}");
        }
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(20)) => {}
            () = app.nudge.notified() => {}
        }
    }
}

/// Apart from the other steps, which would wait for hours behind a large file.
async fn uploads(app: Arc<App>) -> Result<()> {
    loop {
        if let Err(e) = pipeline::upload_finished(&app).await {
            tracing::warn!("{e:#}");
        }
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(20)) => {}
            () = app.finished.notified() => {}
        }
    }
}

async fn feeds(app: Arc<App>) -> Result<()> {
    loop {
        if let Err(e) = watch::poll(&app).await {
            tracing::warn!("{e:#}");
        }
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(60)) => {}
            () = app.feeds.due.notified() => {}
        }
    }
}

/// Apart from the feeds of the follows, so that a long look back never keeps
/// an episode waiting.
async fn run_errands(app: Arc<App>) -> Result<()> {
    loop {
        if let Err(e) = errands::round(&app).await {
            tracing::warn!("{e:#}");
        }
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(30)) => {}
            () = app.errands.due.notified() => {}
        }
    }
}

async fn scans(app: Arc<App>) -> Result<()> {
    app.store.forget_bare()?;
    loop {
        // First, or the scan would see a library half put in order.
        if let Err(e) = collection::resume(&app).await {
            tracing::warn!("{e:#}");
        }
        if let Err(e) = upkeep::scan_all(&app).await {
            tracing::warn!("{e:#}");
        }
        if let Err(e) = collection::describe(&app).await {
            tracing::warn!("{e:#}");
        }
        let minutes = app.settings().map_or(30, |settings| settings.scan_minutes);
        for _ in 0..minutes.max(1) {
            tokio::time::sleep(Duration::from_secs(60)).await;
            if let Err(e) = upkeep::scan_failed(&app).await {
                tracing::warn!("{e:#}");
            }
        }
    }
}
