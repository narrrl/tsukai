//! Signing in to Proton, and staying signed in.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use parking_lot::{Mutex, RwLock};
use proton_auth_rs::SessionKeeper;
use proton_drive_rs::ProtonDriveClient;
use proton_sdk::api::HumanVerificationCredential;
use proton_sdk::config::ProtonClientConfiguration;
use proton_sdk::login::{self, LoginError, Pending, Step, Unlocked};
use proton_sdk::session::ProtonApiSession;
use serde::Serialize;
use zeroize::Zeroizing;

use crate::SignedOut;
use crate::drive::Seen;
use crate::session::{SessionStore, StoredSession};

/// Proton asks every third-party client to say this before it takes a password.
pub const DISCLOSURE: &str =
    "This is a third-party application not officially supported by Proton.";

/// How many codes may be wrong before the password is asked for again. Each
/// one is a sign-in of its own to Proton, which locks out who tries too often.
const CODES: u8 = 3;
/// How long a half-made sign-in, and the password in it, is kept.
const PENDING_FOR: Duration = Duration::from_secs(5 * 60);

/// Proton's rules want `external-drive-{name}@{version}-{channel}`, and want it
/// to be true.
fn configuration() -> ProtonClientConfiguration {
    let version = env!("CARGO_PKG_VERSION");
    let channel = if version.starts_with("0.") {
        "alpha"
    } else {
        "stable"
    };
    ProtonClientConfiguration::new(format!("external-drive-tsukai@{version}-{channel}"))
        .with_user_agent(format!("tsukai/{version}"))
}

/// What a sign-in needs next.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "ask")]
pub enum Ask {
    /// Proton's human check, on the page at `url`.
    Captcha { url: String },
    /// A code from the account's authenticator app. `again` after a wrong one.
    Code { again: bool },
    /// The second password, on accounts that have two.
    MailboxPassword,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginStep {
    Asks(Ask),
    Done,
}

enum Waiting {
    Captcha {
        username: String,
        password: Zeroizing<String>,
        /// See [`Again`].
        wrong: u8,
    },
    Code {
        pending: Pending,
        again: Again,
    },
    MailboxPassword(Pending),
}

/// What it takes to sign in once more after a wrong code. Proton ends the
/// attempt with the code, so the password is needed for the next one. It is
/// only ever kept in memory, for as long as the sign-in waits.
struct Again {
    username: String,
    password: Zeroizing<String>,
    /// Codes that were wrong so far.
    wrong: u8,
}

/// The Proton account this service works for.
pub struct Account {
    store: SessionStore,
    signed_in: Arc<RwLock<Option<SignedIn>>>,
    waiting: Mutex<Option<(Waiting, Instant)>>,
    /// For each scanned root, what was in it and where its changes start.
    pub(crate) seen: Mutex<HashMap<String, Seen>>,
    /// How far the file being uploaded has been read. One goes at a time.
    pub(crate) sent: Arc<AtomicU64>,
}

struct SignedIn {
    username: String,
    session: ProtonApiSession,
    client: ProtonDriveClient,
    /// Saves renewed tokens until the sign-out.
    keeper: SessionKeeper,
    /// Whether the client has been told of the account's computers.
    knows_devices: Arc<AtomicBool>,
}

impl Account {
    /// Take up the stored session, if there is one. No request is made yet.
    pub fn open(store: SessionStore) -> Result<Self> {
        let account = Self {
            signed_in: Arc::default(),
            waiting: Mutex::default(),
            seen: Mutex::default(),
            sent: Arc::default(),
            store,
        };
        if let Some(stored) = account.store.load()? {
            let session = ProtonApiSession::resume(configuration(), stored.resume_parameters())
                .context("the stored Proton session could not be taken up")?;
            account.connect(session, stored);
        }
        Ok(account)
    }

    pub fn username(&self) -> Option<String> {
        self.signed_in.read().as_ref().map(|a| a.username.clone())
    }

    fn client(&self) -> Result<(ProtonDriveClient, Arc<AtomicBool>)> {
        let signed_in = self.signed_in.read();
        let signed_in = signed_in.as_ref().ok_or(SignedOut)?;
        Ok((signed_in.client.clone(), signed_in.knows_devices.clone()))
    }

    /// The client, able to open every folder of the account.
    ///
    /// A computer's folder is locked with a key of its own, which the SDK only
    /// gets to know, and keeps, by listing the computers. Without that a
    /// library on a computer could not be opened after a restart.
    pub(crate) async fn drive(&self, afresh: bool) -> Result<ProtonDriveClient> {
        let (client, knows_devices) = self.client()?;
        if afresh || !knows_devices.load(Ordering::Acquire) {
            self.judge(client.enumerate_devices().await)?;
            knows_devices.store(true, Ordering::Release);
        }
        Ok(client)
    }

    /// Proton ended the session. Requests would fail until someone signs in.
    pub(crate) fn dropped(&self) {
        if self.signed_in.write().take().is_some() {
            tracing::error!("Proton ended the session; sign in again");
        }
    }

    fn connect(&self, session: ProtonApiSession, stored: StoredSession) {
        let keeper = SessionKeeper::attach(
            &session,
            self.store.clone(),
            "session",
            stored.refresh_token.as_str(),
        );
        let client = ProtonDriveClient::with_key_passphrases(&session, stored.key_passphrases);
        *self.signed_in.write() = Some(SignedIn {
            username: stored.username,
            session,
            client,
            keeper,
            knows_devices: Arc::default(),
        });
    }

    /// Start signing in.
    pub async fn sign_in(&self, username: &str, password: Zeroizing<String>) -> Result<LoginStep> {
        self.begin(username.to_owned(), password, None, 0).await
    }

    async fn begin(
        &self,
        username: String,
        password: Zeroizing<String>,
        token: Option<&str>,
        wrong: u8,
    ) -> Result<LoginStep> {
        let proof = token.map(HumanVerificationCredential::captcha);
        match login::begin(configuration(), &username, &password, proof.as_ref()).await {
            Ok(Step::SecondFactor(pending)) => {
                self.wait(Waiting::Code {
                    pending,
                    again: Again {
                        username,
                        password,
                        wrong,
                    },
                });
                Ok(LoginStep::Asks(Ask::Code { again: wrong > 0 }))
            }
            Ok(step) => self.advance(step).await,
            Err(LoginError::HumanVerification(check)) => {
                let url = check
                    .verification_url_for(&configuration())
                    .context("Proton asks for a human check this page cannot show")?;
                self.wait(Waiting::Captcha {
                    username,
                    password,
                    wrong,
                });
                Ok(LoginStep::Asks(Ask::Captcha { url }))
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Answer what the sign-in asked for: the token of a solved human check, a
    /// code, or the mailbox password.
    pub async fn answer(&self, answer: Zeroizing<String>) -> Result<LoginStep> {
        let waiting = self.waiting.lock().take();
        let Some((waiting, since)) = waiting else {
            bail!("no sign-in is waiting for an answer");
        };
        if since.elapsed() > PENDING_FOR {
            bail!("that took too long; start again");
        }
        match waiting {
            Waiting::Captcha {
                username,
                password,
                wrong,
            } => self.begin(username, password, Some(&answer), wrong).await,
            // Proton does not take a second code on the same attempt.
            Waiting::Code { pending, again } => match pending.second_factor(&answer).await {
                Ok(step) => self.advance(step).await,
                Err(LoginError::WrongCode(_)) if again.wrong + 1 < CODES => {
                    let wrong = again.wrong + 1;
                    self.begin(again.username, again.password, None, wrong)
                        .await
                }
                Err(e) => Err(e.into()),
            },
            Waiting::MailboxPassword(pending) => match pending.mailbox_password(&answer).await {
                Ok(unlocked) => self.finish(unlocked).await,
                Err(e) => {
                    self.wait(Waiting::MailboxPassword(pending));
                    Err(e.into())
                }
            },
        }
    }

    fn wait(&self, waiting: Waiting) {
        *self.waiting.lock() = Some((waiting, Instant::now()));
    }

    async fn advance(&self, step: Step) -> Result<LoginStep> {
        match step {
            // Only the first step asks for a code, which `begin` sees to.
            Step::SecondFactor(_) => bail!("Proton asks for another code; start again"),
            Step::MailboxPassword(pending) => {
                self.wait(Waiting::MailboxPassword(pending));
                Ok(LoginStep::Asks(Ask::MailboxPassword))
            }
            Step::Unlock(pending) => {
                let mut tries = 0;
                loop {
                    match pending.unlock().await {
                        Ok(unlocked) => return self.finish(unlocked).await,
                        Err(LoginError::Proton(e)) if e.is_retriable() && tries < 2 => {
                            tries += 1;
                            tokio::time::sleep(Duration::from_secs(tries)).await;
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
            }
        }
    }

    async fn finish(&self, unlocked: Unlocked) -> Result<LoginStep> {
        let stored = StoredSession::new(
            unlocked.resume_parameters().await,
            unlocked.key_passphrases.clone(),
        );
        if let Some(before) = &*self.signed_in.read() {
            before.keeper.retire();
        }
        self.store.save(&stored)?;
        // It may be another account.
        self.seen.lock().clear();
        let before = self.signed_in.write().take();
        self.connect(unlocked.session, stored);
        if let Some(before) = before {
            // Best effort: the new session works either way.
            before.session.end().await.ok();
        }
        Ok(LoginStep::Done)
    }

    /// Forget the session here and end it at Proton.
    pub async fn sign_out(&self) -> Result<()> {
        self.waiting.lock().take();
        let signed_in = self.signed_in.write().take();
        // A request still running may renew the session after this.
        if let Some(signed_in) = &signed_in {
            signed_in.keeper.retire();
        }
        self.store.clear()?;
        if let Some(signed_in) = signed_in {
            signed_in.session.end().await.map_err(|e| {
                anyhow!(
                    "signed out here, but Proton did not confirm ({e}). You can end the \
                     session in your Proton account settings"
                )
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn without_a_session_every_request_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().join("s"), &dir.path().join("k"), true).unwrap();
        let account = Account::open(store).unwrap();
        assert_eq!(account.username(), None);
        let Err(error) = account.drive(false).await else {
            panic!("there is no session");
        };
        assert!(crate::is_signed_out(&error));
        assert!(account.answer("123456".to_owned().into()).await.is_err());
        account.sign_out().await.unwrap();
    }

    #[test]
    fn the_app_says_who_it_is() {
        let version = configuration().app_version;
        assert!(version.starts_with("external-drive-tsukai@"), "{version}");
        assert!(version.ends_with("-alpha"), "{version}");
    }
}
