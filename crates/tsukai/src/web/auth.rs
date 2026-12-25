//! One owner, one password, and a cookie that proves it was given.

use std::sync::Arc;

use anyhow::{Result, anyhow};
use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use axum::Json;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use parking_lot::Mutex;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use tsukai_core::store::Store;
use zeroize::Zeroizing;

use super::{Failure, Web};
use crate::app::now;

const COOKIE: &str = "tsukai";
const DAYS: i64 = 30;
pub const PASSWORD: &str = "password";
/// Tries before a wrong password starts to cost time.
const FREE_TRIES: u32 = 3;
/// How long after the last wrong one they are forgotten, in seconds.
const FORGOTTEN: i64 = 15 * 60;

pub struct Auth {
    /// Set until the first password is chosen. Shown in the log, so choosing it
    /// takes access to the machine.
    setup: Mutex<Option<String>>,
    throttle: tokio::sync::Mutex<Throttle>,
    secure: bool,
}

#[derive(Default)]
struct Throttle {
    failures: u32,
    failed_at: i64,
    next_at: i64,
}

impl Throttle {
    /// Note a wrong password, and make the next try wait after a few.
    fn failed(&mut self, now: i64) {
        if now - self.failed_at > FORGOTTEN {
            self.failures = 0;
        }
        self.failures += 1;
        self.failed_at = now;
        if self.failures >= FREE_TRIES {
            let wait = 1i64 << (self.failures - FREE_TRIES).min(6);
            self.next_at = now + wait.min(60);
        }
    }
}

fn random() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow!("no randomness: {e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn digest(token: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(token.as_bytes()))
}

impl Auth {
    pub fn new(store: &Store, secure: bool) -> Result<Self> {
        let setup = match store.setting::<String>(PASSWORD)? {
            Some(_) => None,
            None => {
                let token = random()?;
                tracing::warn!("no password is set yet. Setup code: {token}");
                Some(token)
            }
        };
        Ok(Self {
            setup: Mutex::new(setup),
            throttle: tokio::sync::Mutex::default(),
            secure,
        })
    }

    fn cookie(&self, value: &str, seconds: i64) -> String {
        let secure = if self.secure { "; Secure" } else { "" };
        format!("{COOKIE}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={seconds}{secure}")
    }

    #[cfg(test)]
    pub fn setup_code(&self) -> Option<String> {
        self.setup.lock().clone()
    }
}

/// Hashing takes a noticeable moment, which other requests should not wait for.
async fn hash(password: Zeroizing<String>) -> Result<String> {
    if password.chars().count() < 10 {
        return Err(anyhow!("a password has at least 10 characters"));
    }
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|hash| hash.to_string())
            .map_err(|e| anyhow!("could not hash the password: {e}"))
    })
    .await?
}

async fn verify(password: Zeroizing<String>, hash: String) -> Result<bool> {
    tokio::task::spawn_blocking(move || {
        let hash = argon2::password_hash::phc::PasswordHash::new(&hash)
            .map_err(|e| anyhow!("the stored password does not read back: {e}"))?;
        Ok(Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok())
    })
    .await?
}

/// Replace the password from the command line. Every login ends.
pub async fn set_password(store: &Store, password: Zeroizing<String>) -> Result<()> {
    store.set_setting(PASSWORD, &hash(password).await?)?;
    store.remove_logins()?;
    Ok(())
}

fn token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE)
        .map(|(_, value)| value)
}

fn is_signed_in(web: &Web, headers: &HeaderMap) -> Result<bool> {
    match token(headers) {
        Some(token) => Ok(web.app.store.has_login(&digest(token), now())?),
        None => Ok(false),
    }
}

pub async fn signed_in(
    State(web): State<Arc<Web>>,
    request: Request,
    next: Next,
) -> Result<Response, Failure> {
    if is_signed_in(&web, request.headers())? {
        Ok(next.run(request).await)
    } else {
        Err(Failure::new(StatusCode::UNAUTHORIZED, "sign in first"))
    }
}

/// Refuse writes that another site's page sent. `SameSite` already keeps the
/// cookie from them; this holds in browsers and setups where it does not.
pub async fn same_origin(request: Request, next: Next) -> Result<Response, Failure> {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        let text = |name| {
            request
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
        };
        let origin = text(header::ORIGIN).and_then(|origin| origin.split_once("://"));
        let same = match (origin, text(header::HOST)) {
            (Some((_, origin)), Some(host)) => origin.eq_ignore_ascii_case(host),
            _ => false,
        };
        if !same {
            return Err(Failure::new(
                StatusCode::FORBIDDEN,
                "this request came from another site",
            ));
        }
    }
    Ok(next.run(request).await)
}

pub fn routes() -> axum::Router<Arc<Web>> {
    axum::Router::new()
        .route("/session", get(session))
        .route("/setup", post(setup))
        .route("/login", post(login))
        .route("/logout", post(logout))
}

async fn session(
    State(web): State<Arc<Web>>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, Failure> {
    Ok(Json(serde_json::json!({
        "setup": web.app.store.setting::<String>(PASSWORD)?.is_none(),
        "signed_in": is_signed_in(&web, &headers)?,
    })))
}

#[derive(Deserialize)]
struct Setup {
    code: String,
    password: Zeroizing<String>,
}

#[derive(Deserialize)]
struct Login {
    password: Zeroizing<String>,
}

fn start(web: &Web) -> Result<Response> {
    let token = random()?;
    let seconds = DAYS * 86_400;
    web.app
        .store
        .add_login(&digest(&token), now() + seconds, now())?;
    let cookie = web.auth.cookie(&token, seconds);
    Ok(([(header::SET_COOKIE, cookie)], Json(())).into_response())
}

async fn setup(State(web): State<Arc<Web>>, Json(body): Json<Setup>) -> Result<Response, Failure> {
    // It may have been set from the command line since the code was made.
    if web.app.store.setting::<String>(PASSWORD)?.is_some() {
        web.auth.setup.lock().take();
    }
    // Digests, so the comparison says nothing about how much was right.
    let right = web
        .auth
        .setup
        .lock()
        .as_ref()
        .is_some_and(|code| digest(code) == digest(body.code.trim()));
    if !right {
        return Err(Failure::new(
            StatusCode::FORBIDDEN,
            "that is not the setup code from the log",
        ));
    }
    let hash = hash(body.password).await?;
    // Taken only now, so a refused password can be tried again.
    if web.auth.setup.lock().take().is_none() {
        return Err(Failure::new(
            StatusCode::CONFLICT,
            "a password is set already",
        ));
    }
    web.app.store.set_setting(PASSWORD, &hash)?;
    Ok(start(&web)?)
}

async fn login(State(web): State<Arc<Web>>, Json(body): Json<Login>) -> Result<Response, Failure> {
    // Held over the check: one try at a time, however many are sent.
    let mut throttle = web.auth.throttle.lock().await;
    let wait = throttle.next_at - now();
    if wait > 0 {
        return Err(Failure::new(
            StatusCode::TOO_MANY_REQUESTS,
            format!("too many tries; wait {wait} seconds"),
        ));
    }
    let Some(hash) = web.app.store.setting::<String>(PASSWORD)? else {
        return Err(Failure::new(StatusCode::CONFLICT, "no password is set yet"));
    };
    if !verify(body.password, hash).await? {
        throttle.failed(now());
        return Err(Failure::new(StatusCode::FORBIDDEN, "wrong password"));
    }
    *throttle = Throttle::default();
    Ok(start(&web)?)
}

async fn logout(State(web): State<Arc<Web>>, headers: HeaderMap) -> Result<Response, Failure> {
    if let Some(token) = token(&headers) {
        web.app.store.remove_login(&digest(token))?;
    }
    let cookie = web.auth.cookie("", 0);
    Ok(([(header::SET_COOKIE, cookie)], Json(())).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_passwords_cost_time_until_they_are_forgotten() {
        let mut throttle = Throttle::default();
        let mut wait = |at: i64| {
            throttle.failed(at);
            throttle.next_at - at
        };
        assert!(wait(10_000) <= 0 && wait(10_001) <= 0);
        assert_eq!([wait(10_002), wait(10_010), wait(10_020)], [1, 2, 4]);
        for at in 0..9 {
            assert!(wait(10_100 + at * 60) <= 60);
        }
        // Long after the last one, a slip of the finger is free again.
        assert!(wait(20_000) <= 0);
    }
}
