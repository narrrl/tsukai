//! Tsukai follows series and files new episodes and chapters into Proton Drive.

mod anilist;
mod app;
mod backup;
mod collection;
mod config;
mod discover;
mod errands;
mod explore;
mod mail;
mod numbering;
mod openings;
mod pipeline;
mod propose;
mod serve;
mod sites;
#[cfg(test)]
mod tests;
mod upcoming;
mod upkeep;
mod watch;
mod web;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use tsukai_core::store::Store;
use tsukai_drive::{Ask, DISCLOSURE, LoginStep};
use tsukai_engine::{Engine as _, EngineClient};
use zeroize::Zeroizing;

use crate::config::Config;

#[derive(Parser)]
#[command(
    version,
    about = "Follows series and files new episodes and chapters into Proton Drive"
)]
struct Arguments {
    /// The deployment settings. Default: /etc/tsukai/tsukai.toml
    #[arg(long, global = true, env = "TSUKAI_CONFIG")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the application: web interface, scheduler, uploads and mail.
    Serve {
        /// Run the download engine in this process as well.
        #[arg(long)]
        embedded_engine: bool,
    },
    /// Run the download engine: feeds and peers.
    Engine,
    /// Sign in to Proton from the terminal.
    Login,
    /// Choose a new password for the web interface.
    Password,
    /// Show what the service is doing.
    Status,
    /// Bring the database up to this version and check it. Stop the application
    /// first.
    Database,
    /// Exit with 0 when this container's part of the service is well.
    Healthcheck {
        /// Ask the engine rather than the application.
        #[arg(long)]
        engine: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("TSUKAI_LOG").unwrap_or_else(|_| {
                "info,librqbit=warn,librqbit_dht=error,librqbit_tracker_comms=error".into()
            }),
        )
        .with_writer(std::io::stderr)
        .init();
    let arguments = Arguments::parse();
    let config = Config::read(arguments.config.as_deref())?;
    match arguments.command {
        Command::Serve { embedded_engine } => serve::run(config, embedded_engine).await,
        Command::Engine => tsukai_engine::run(config.engine_config(), serve::stopped()).await,
        Command::Login => login(&config).await,
        Command::Password => {
            let password = prompt("New password for the web interface")?;
            if *password != *prompt("Once more")? {
                bail!("those were not the same");
            }
            let store = Store::open(&config.paths.data.join("tsukai.db"))?;
            web::set_password(&store, password).await?;
            println!("Changed. Every browser has to sign in again.");
            Ok(())
        }
        Command::Status => status(&config).await,
        Command::Database => database(&config),
        Command::Healthcheck { engine } => healthcheck(&config, engine).await,
    }
}

fn prompt(question: &str) -> Result<Zeroizing<String>> {
    Ok(rpassword::prompt_password(format!("{question}: "))?.into())
}

async fn login(config: &Config) -> Result<()> {
    println!("{DISCLOSURE}\n");
    println!("Stop the application first; it would go on with the session it has.\n");
    let account = serve::account(config)?;
    print!("Proton address: ");
    std::io::Write::flush(&mut std::io::stdout())?;
    let mut username = String::new();
    std::io::stdin().read_line(&mut username)?;
    let mut step = account
        .sign_in(username.trim(), prompt("Password")?)
        .await?;
    loop {
        step = match step {
            LoginStep::Done => break,
            LoginStep::Asks(Ask::Code { again }) => {
                if again {
                    println!("That code was wrong. Wait for the next one.");
                }
                account.answer(prompt("Two-factor code")?).await?
            }
            LoginStep::Asks(Ask::MailboxPassword) => {
                account.answer(prompt("Mailbox password")?).await?
            }
            LoginStep::Asks(Ask::Captcha { .. }) => {
                bail!("Proton asks for a human check. Sign in from the web interface instead")
            }
        };
    }
    println!("Signed in.");
    Ok(())
}

async fn status(config: &Config) -> Result<()> {
    let store = Store::open(&config.paths.data.join("tsukai.db"))?;
    match EngineClient::new(&config.engine.socket)?.status().await {
        Ok(engine) => println!(
            "engine: {}, device {}, port {}",
            if engine.ready { "ready" } else { "not ready" },
            engine.device.as_deref().unwrap_or("none"),
            engine.port.map_or("none".into(), |port| port.to_string()),
        ),
        Err(e) => println!("engine: {e:#}"),
    }
    for job in store.open_jobs()? {
        println!(
            "{:<12} {}{}",
            job.state.as_str(),
            job.title,
            job.error.map(|e| format!(" ({e})")).unwrap_or_default()
        );
    }
    for event in store.events(10)?.iter().rev() {
        let at = chrono::DateTime::from_timestamp(event.at, 0)
            .context("a date is out of range")?
            .with_timezone(&chrono::Local);
        println!("{}  {}", at.format("%Y-%m-%d %H:%M"), event.text);
    }
    Ok(())
}

/// `deploy/update.sh` reads the first line.
fn database(config: &Config) -> Result<()> {
    let raised = Store::raise(&config.paths.data.join("tsukai.db"))?;
    if raised.from == raised.to {
        println!("schema {}, as before", raised.to);
    } else {
        println!("schema raised from {} to {}", raised.from, raised.to);
    }
    for (table, rows) in raised.tables {
        println!("{rows:>8} {table}");
    }
    Ok(())
}

async fn healthcheck(config: &Config, engine: bool) -> Result<()> {
    if engine {
        let status = EngineClient::new(&config.engine.socket)?.status().await?;
        if !status.ready {
            bail!("the engine is not ready");
        }
        return Ok(());
    }
    let port = config
        .web
        .listen
        .rsplit_once(':')
        .context("web.listen has no port")?
        .1;
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .no_proxy()
        .build()?
        .get(format!("http://127.0.0.1:{port}/healthz"))
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}
