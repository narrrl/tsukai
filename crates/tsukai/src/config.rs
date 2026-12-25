//! What the deployment decides: where things are and how to reach them.
//!
//! Everything about behaviour is a [`Settings`] value instead, kept in the
//! database and changed in the web interface.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tsukai_core::release::Kind;
use tsukai_core::seeding::SeedPolicy;
use tsukai_core::waiting::Preset;
use tsukai_engine::EngineConfig;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub paths: Paths,
    pub web: Web,
    pub engine: Engine,
    pub mail: Option<Mail>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Paths {
    /// The database and the sealed Proton session.
    pub data: PathBuf,
    /// Shared between the application and the engine.
    pub downloads: PathBuf,
    /// The key that opens the Proton session. Keep it off the data volume.
    pub session_key: Option<PathBuf>,
}

impl Default for Paths {
    fn default() -> Self {
        Self {
            data: "/data".into(),
            downloads: "/downloads".into(),
            session_key: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Web {
    pub listen: String,
    /// Send the login cookie over HTTPS only.
    pub secure_cookie: bool,
}

impl Default for Web {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:8486".into(),
            secure_cookie: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Engine {
    pub socket: PathBuf,
    pub state: PathBuf,
    pub device: Option<String>,
    pub allow_no_vpn: bool,
    pub port_file: Option<PathBuf>,
    pub port: u16,
    /// KiB per second.
    pub upload_limit: Option<u32>,
    pub download_limit: Option<u32>,
    pub allow_private_sources: bool,
}

impl Default for Engine {
    fn default() -> Self {
        Self {
            socket: "/run/tsukai/engine.sock".into(),
            state: "/engine".into(),
            device: None,
            allow_no_vpn: false,
            port_file: None,
            port: 6881,
            upload_limit: None,
            download_limit: None,
            allow_private_sources: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    #[default]
    Starttls,
    Tls,
    /// Plain text, for a relay on the same machine.
    None,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mail {
    pub host: String,
    pub port: Option<u16>,
    #[serde(default)]
    pub security: Security,
    pub username: Option<String>,
    pub password_file: Option<PathBuf>,
    pub from: String,
    pub to: Vec<String>,
}

impl Config {
    /// Read `path`. Without a file the defaults hold, unless one was asked for.
    pub fn read(path: Option<&Path>) -> Result<Self> {
        let (path, asked) = match path {
            Some(path) => (path, true),
            None => (Path::new("/etc/tsukai/tsukai.toml"), false),
        };
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !asked => String::new(),
            Err(e) => {
                return Err(e).with_context(|| format!("could not read {}", path.display()));
            }
        };
        toml::from_str(&text).with_context(|| format!("{} has a mistake", path.display()))
    }

    pub fn engine_config(&self) -> EngineConfig {
        let kib = |limit: Option<u32>| limit.map(|kib| kib.saturating_mul(1024));
        EngineConfig {
            socket: self.engine.socket.clone(),
            downloads: self.paths.downloads.clone(),
            state: self.engine.state.clone(),
            device: self.engine.device.clone(),
            allow_no_vpn: self.engine.allow_no_vpn,
            port_file: self.engine.port_file.clone(),
            port: self.engine.port,
            upload_limit: kib(self.engine.upload_limit),
            download_limit: kib(self.engine.download_limit),
            allow_private_sources: self.engine.allow_private_sources,
        }
    }
}

/// A place to search, with `{query}` where the words go.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub name: String,
    pub kind: Kind,
    pub url: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Digest {
    /// Soon after something is filed.
    #[default]
    Each,
    /// Once a day. What needs an answer is still sent at once.
    Daily,
    /// Only what needs an answer.
    Never,
}

/// How the service behaves. Changed in the web interface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub poll_minutes: u32,
    pub scan_minutes: u32,
    pub seeding: SeedPolicy,
    pub digest: Digest,
    /// The hour, in the server's time zone, a daily mail goes out.
    pub digest_hour: u32,
    /// Look titles up on AniList, which tells AniList what is in the library.
    pub anilist: bool,
    /// Who may start a show that is followed before its first episode.
    pub first: Preset,
    /// Ask ani.zip how television numbers the episodes of what AniList knows.
    pub numbering: bool,
    pub sources: Vec<Source>,
    /// Do not start a download that would leave less than this free.
    pub min_free_bytes: u64,
    /// Say so when a group has been quiet this long. 0 never does.
    pub late_days: u32,
    /// `YYYY-MM-DD`, to be reminded before the VPN's key runs out.
    pub vpn_key_expires: Option<String>,
    /// Put a copy of the database into Drive once a week.
    pub drive_backup: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            poll_minutes: 15,
            scan_minutes: 30,
            seeding: SeedPolicy::default(),
            digest: Digest::Each,
            digest_hour: 19,
            anilist: false,
            first: Preset::default(),
            numbering: false,
            sources: Vec::new(),
            min_free_bytes: 5 << 30,
            late_days: 10,
            vpn_key_expires: None,
            drive_backup: false,
        }
    }
}

impl Settings {
    pub const KEY: &str = "settings";

    pub fn check(&self) -> Result<()> {
        if !(5..=1440).contains(&self.poll_minutes) {
            bail!("feeds are read every 5 to 1440 minutes");
        }
        if !(5..=10_080).contains(&self.scan_minutes) {
            bail!("the library is checked every 5 to 10080 minutes");
        }
        if self.digest_hour > 23 {
            bail!("the hour of the daily mail is 0 to 23");
        }
        if let SeedPolicy::RatioOrTime { ratio, .. } = self.seeding
            && !(ratio.is_finite() && ratio >= 0.0)
        {
            bail!("the seeding ratio is not a number to reach");
        }
        for source in &self.sources {
            if !source.url.contains("{query}") {
                bail!("the address of {:?} needs {{query}} in it", source.name);
            }
        }
        if let Some(date) = &self.vpn_key_expires {
            chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                .context("the VPN key's date is written YYYY-MM-DD")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_is_read_and_a_typo_in_it_is_an_error() {
        let config: Config = toml::from_str(
            r#"
            [paths]
            data = "/var/lib/tsukai"
            [engine]
            device = "tun0"
            upload_limit = 1024
            [mail]
            host = "smtp.example.org"
            from = "tsukai@example.org"
            to = ["me@example.org"]
            "#,
        )
        .unwrap();
        assert_eq!(config.engine_config().upload_limit, Some(1 << 20));
        assert_eq!(config.mail.unwrap().security, Security::Starttls);
        assert!(toml::from_str::<Config>("[engine]\nalow_no_vpn = true").is_err());
        assert!(Config::read(Some(Path::new("/nowhere/tsukai.toml"))).is_err());
    }

    /// The file shipped for people to copy has to work.
    #[test]
    fn the_example_is_valid() {
        toml::from_str::<Config>(include_str!("../../../deploy/tsukai.toml")).unwrap();
    }

    #[test]
    fn settings_from_an_older_version_get_the_new_defaults() {
        let settings: Settings = serde_json::from_str(r#"{"poll_minutes": 30}"#).unwrap();
        assert_eq!((settings.poll_minutes, settings.late_days), (30, 10));
        settings.check().unwrap();
        let bad = Settings {
            vpn_key_expires: Some("next year".into()),
            ..settings
        };
        assert!(bad.check().is_err());
    }
}
