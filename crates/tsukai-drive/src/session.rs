//! The stored Proton session: what it takes to come back up unattended.
//!
//! It keeps the key passphrases derived at login rather than the password.
//! They read the account's files all the same, so they are as secret, but they
//! cannot sign in, change the password or turn off the second factor.
//!
//! Refresh tokens are single-use. A rotation that is not written back leaves a
//! dead token on disk, so [`crate::Account`] saves on every one.

use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use proton_sdk::account::KeyPassphrases;
use proton_sdk::session::{PasswordMode, ResumeParameters};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct StoredSession {
    pub session_id: String,
    pub username: String,
    pub user_id: String,
    pub access_token: String,
    pub refresh_token: String,
    pub scopes: Vec<String>,
    pub two_passwords: bool,
    #[serde(with = "passphrases")]
    pub key_passphrases: KeyPassphrases,
}

impl StoredSession {
    pub fn new(session: ResumeParameters, key_passphrases: KeyPassphrases) -> Self {
        Self {
            session_id: session.session_id.as_str().to_owned(),
            username: session.username,
            user_id: session.user_id.as_str().to_owned(),
            access_token: session.access_token,
            refresh_token: session.refresh_token,
            scopes: session.scopes,
            two_passwords: matches!(session.password_mode, PasswordMode::Dual),
            key_passphrases,
        }
    }

    pub fn resume_parameters(&self) -> ResumeParameters {
        ResumeParameters {
            session_id: self.session_id.clone().into(),
            username: self.username.clone(),
            user_id: self.user_id.clone().into(),
            access_token: self.access_token.clone(),
            refresh_token: self.refresh_token.clone(),
            scopes: self.scopes.clone(),
            is_waiting_for_second_factor_code: false,
            password_mode: if self.two_passwords {
                PasswordMode::Dual
            } else {
                PasswordMode::Single
            },
        }
    }
}

/// Passphrases are bytes and the session is JSON: base64 under each key's id.
mod passphrases {
    use std::collections::BTreeMap;

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use proton_sdk::account::KeyPassphrases;
    use serde::de::Error as _;
    use serde::{Deserialize as _, Deserializer, Serializer};
    use zeroize::Zeroizing;

    pub fn serialize<S: Serializer>(value: &KeyPassphrases, out: S) -> Result<S::Ok, S::Error> {
        out.collect_map(
            value
                .iter()
                .map(|(id, passphrase)| (id, STANDARD.encode(passphrase))),
        )
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<KeyPassphrases, D::Error> {
        let encoded = BTreeMap::<String, Zeroizing<String>>::deserialize(input)?;
        let mut passphrases = KeyPassphrases::new();
        for (id, passphrase) in encoded {
            let bytes = STANDARD
                .decode(passphrase.as_bytes())
                .map_err(D::Error::custom)?;
            passphrases.insert(id, bytes);
        }
        Ok(passphrases)
    }
}

/// The session file, sealed with AES-256-GCM under a key kept elsewhere, so a
/// copy of the data volume does not carry the account with it.
#[derive(Clone)]
pub struct SessionStore {
    path: PathBuf,
    key: Arc<Zeroizing<[u8; 32]>>,
}

const MAGIC: &[u8; 8] = b"TSUKSES1";
const NONCE: usize = 12;

impl SessionStore {
    /// `key_file` holds 32 random bytes in base64. With `create_key`, one that
    /// is missing is made; otherwise that is an error.
    pub fn open(path: impl Into<PathBuf>, key_file: &Path, create_key: bool) -> Result<Self> {
        if create_key && !key_file.exists() {
            let mut key = Zeroizing::new([0u8; 32]);
            getrandom::fill(&mut *key).map_err(|e| anyhow!("no randomness: {e}"))?;
            write_private(key_file, STANDARD.encode(*key).as_bytes())?;
        }
        Ok(Self {
            path: path.into(),
            key: Arc::new(read_key(key_file)?),
        })
    }

    pub(crate) fn load(&self) -> Result<Option<StoredSession>> {
        let Some(json) = self.read()? else {
            return Ok(None);
        };
        let stored = serde_json::from_slice(&json)
            .with_context(|| format!("{} is not a session", self.path.display()))?;
        Ok(Some(stored))
    }

    fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let sealed = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(e).with_context(|| format!("could not read {}", self.path.display()));
            }
        };
        open(&self.key, &sealed)
            .map(Some)
            .with_context(|| format!("could not open {}", self.path.display()))
    }

    pub(crate) fn save(&self, stored: &StoredSession) -> Result<()> {
        self.write(&Zeroizing::new(serde_json::to_vec(stored)?))
    }

    fn write(&self, json: &[u8]) -> Result<()> {
        write_private(&self.path, &seal(&self.key, json)?)
    }

    pub(crate) fn clear(&self) -> Result<()> {
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(e).with_context(|| format!("could not remove {}", self.path.display()))
            }
            _ => Ok(()),
        }
    }
}

/// One file holds one session, so the key names nothing.
impl proton_auth_rs::SecretStore for SessionStore {
    fn set(&self, _: &str, value: &str) -> proton_auth_rs::Result<()> {
        self.write(value.as_bytes()).map_err(refused)
    }

    fn get(&self, _: &str) -> proton_auth_rs::Result<Option<String>> {
        let Some(json) = self.read().map_err(refused)? else {
            return Ok(None);
        };
        std::str::from_utf8(&json)
            .map(|json| Some(json.to_owned()))
            .map_err(|e| refused(e.into()))
    }

    fn delete(&self, _: &str) -> proton_auth_rs::Result<()> {
        self.clear().map_err(refused)
    }
}

fn refused(error: anyhow::Error) -> proton_auth_rs::Error {
    proton_auth_rs::Error::Store(format!("{error:#}"))
}

fn read_key(file: &Path) -> Result<Zeroizing<[u8; 32]>> {
    let text = Zeroizing::new(
        std::fs::read_to_string(file)
            .with_context(|| format!("could not read the session key {}", file.display()))?,
    );
    let bytes = Zeroizing::new(STANDARD.decode(text.trim()).unwrap_or_default());
    let key: [u8; 32] = bytes.as_slice().try_into().map_err(|_| {
        anyhow!(
            "{} must hold 32 random bytes in base64. `openssl rand -base64 32` makes them",
            file.display()
        )
    })?;
    Ok(Zeroizing::new(key))
}

/// The magic, the nonce, then the ciphertext, with the magic bound in.
fn seal(key: &[u8; 32], json: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0u8; NONCE];
    getrandom::fill(&mut nonce).map_err(|e| anyhow!("no randomness: {e}"))?;
    let ciphertext = Aes256Gcm::new(key.into())
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: json,
                aad: MAGIC,
            },
        )
        .map_err(|_| anyhow!("could not seal the session"))?;
    Ok([MAGIC.as_slice(), &nonce, &ciphertext].concat())
}

fn open(key: &[u8; 32], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let Some((nonce, ciphertext)) = sealed
        .strip_prefix(MAGIC)
        .and_then(|rest| rest.split_first_chunk::<NONCE>())
    else {
        bail!("this is not a sealed session");
    };
    Aes256Gcm::new(key.into())
        .decrypt(
            &Nonce::from(*nonce),
            Payload {
                msg: ciphertext,
                aad: MAGIC,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| anyhow!("the key does not fit, or the file was changed"))
}

/// Write as `0600` and in one step. Half a refresh token looks just like a
/// revoked one, and costs a sign-in by hand.
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)
            .with_context(|| format!("could not create {}", folder.display()))?;
    }
    let temporary = path.with_extension("tmp");
    let write = || -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    };
    write().with_context(|| format!("could not write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn stored() -> StoredSession {
        StoredSession {
            session_id: "session".into(),
            username: "someone".into(),
            user_id: "user".into(),
            access_token: "access".into(),
            refresh_token: "refresh-secret".into(),
            scopes: vec!["full".into()],
            two_passwords: true,
            key_passphrases: KeyPassphrases::from_iter([
                ("key-1", b"one\0\xff".to_vec()),
                ("key-2", b"two".to_vec()),
            ]),
        }
    }

    #[test]
    fn a_session_survives_the_file_and_is_not_readable_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let (path, key) = (dir.path().join("session"), dir.path().join("keys/session"));
        let store = SessionStore::open(&path, &key, true).unwrap();
        assert!(store.load().unwrap().is_none());
        store.save(&stored()).unwrap();

        // Opened again with the key that was made the first time.
        let again = SessionStore::open(&path, &key, true).unwrap();
        let loaded = again.load().unwrap().unwrap();
        assert_eq!(loaded.refresh_token, "refresh-secret");
        assert!(loaded.two_passwords);
        assert_eq!(loaded.key_passphrases.iter().count(), 2);

        let bytes = std::fs::read(&path).unwrap();
        assert!(!bytes.windows(7).any(|part| part == b"refresh"));
        for file in [&path, &key] {
            let mode = std::fs::metadata(file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        again.clear().unwrap();
        again.clear().unwrap();
        assert!(again.load().unwrap().is_none());
    }

    #[test]
    fn a_renewed_token_goes_into_the_file_until_the_sign_out() {
        let dir = tempfile::tempdir().unwrap();
        let store =
            SessionStore::open(dir.path().join("session"), &dir.path().join("key"), true).unwrap();
        store.save(&stored()).unwrap();
        let session = proton_sdk::session::ProtonApiSession::resume(
            proton_sdk::config::ProtonClientConfiguration::new("external-drive-tsukai@0.0.0-alpha"),
            stored().resume_parameters(),
        )
        .unwrap();
        let keeper = proton_auth_rs::SessionKeeper::attach(
            &session,
            store.clone(),
            "session",
            "refresh-secret",
        );
        let renewal = |n: u8| proton_sdk::http::Tokens {
            access_token: format!("access {n}"),
            refresh_token: format!("refresh {n}"),
        };
        keeper.renewed(renewal(1));
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.refresh_token, "refresh 1");
        assert!(loaded.two_passwords);
        assert_eq!(loaded.key_passphrases.iter().count(), 2);

        // A request that ends after the sign-out does not bring it back.
        keeper.retire();
        store.clear().unwrap();
        keeper.renewed(renewal(2));
        assert!(store.load().unwrap().is_none());
    }

    #[test]
    fn another_key_or_a_changed_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session");
        let store = SessionStore::open(&path, &dir.path().join("a"), true).unwrap();
        store.save(&stored()).unwrap();
        let other = SessionStore::open(&path, &dir.path().join("b"), true).unwrap();
        assert!(other.load().is_err());

        let mut bytes = std::fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        assert!(store.load().is_err());
        std::fs::write(&path, b"TSUK").unwrap();
        assert!(store.load().is_err());

        assert!(SessionStore::open(&path, &dir.path().join("none"), false).is_err());
        std::fs::write(dir.path().join("short"), "c2hvcnQ=").unwrap();
        assert!(SessionStore::open(&path, &dir.path().join("short"), false).is_err());
    }
}
