//! The web interface: its pages, its login and its API.

mod api;
pub mod auth;
mod errands;
mod explore;
mod pages;
mod upcoming;

pub use auth::set_password;

use std::sync::Arc;

use anyhow::{Context, Result};
use axum::Router;
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use tower_http::compression::CompressionLayer;
use tsukai_drive::{Account, is_signed_out};

use crate::app::App;
use crate::config;
use crate::mail::Mailer;

pub struct Web {
    pub app: Arc<App>,
    pub account: Arc<Account>,
    pub mailer: Option<Arc<Mailer>>,
    pub auth: auth::Auth,
}

impl Web {
    pub fn new(
        app: Arc<App>,
        account: Arc<Account>,
        mailer: Option<Arc<Mailer>>,
        config: &config::Web,
    ) -> Result<Self> {
        let auth = auth::Auth::new(&app.store, config.secure_cookie)?;
        Ok(Self {
            app,
            account,
            mailer,
            auth,
        })
    }
}

/// What went wrong, in words for the person at the page.
pub struct Failure(StatusCode, String);

impl Failure {
    pub fn new(status: StatusCode, text: impl Into<String>) -> Self {
        Self(status, text.into())
    }

    pub fn missing() -> Self {
        Self::new(StatusCode::NOT_FOUND, "that is no longer here")
    }
}

impl<E: Into<anyhow::Error>> From<E> for Failure {
    fn from(error: E) -> Self {
        let error = error.into();
        if is_signed_out(&error) {
            return Self::new(
                StatusCode::CONFLICT,
                "Sign in to Proton first, under Settings.",
            );
        }
        Self::new(StatusCode::BAD_REQUEST, format!("{error:#}"))
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let body = serde_json::json!({ "error": self.1 });
        (self.0, axum::Json(body)).into_response()
    }
}

/// Scripts and styles come from here alone. The one frame allowed is the human
/// check Proton shows during a sign-in.
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
    img-src 'self' data: https://s4.anilist.co; font-src 'self'; connect-src 'self'; \
    manifest-src 'self'; frame-src https://verify.proton.me; base-uri 'none'; \
    form-action 'self'; frame-ancestors 'none'";

pub fn router(web: Arc<Web>) -> Router {
    let api = api::routes()
        .merge(explore::routes())
        .merge(upcoming::routes())
        .merge(errands::routes())
        .layer(middleware::map_response(say_version))
        .route_layer(middleware::from_fn_with_state(web.clone(), auth::signed_in))
        .merge(auth::routes())
        .layer(middleware::from_fn(auth::same_origin));
    Router::new()
        .nest("/api", api)
        .route("/healthz", axum::routing::get(|| async { "ok" }))
        .fallback(pages::page)
        .layer(middleware::map_response(harden))
        // Lists are asked for every few seconds and shrink to a third or less.
        .layer(CompressionLayer::new())
        .with_state(web)
}

/// Lets a page that was opened before an update notice it.
async fn say_version(mut response: Response) -> Response {
    let version = HeaderValue::from_static(env!("CARGO_PKG_VERSION"));
    response.headers_mut().insert("x-tsukai-version", version);
    response
}

async fn harden(mut response: Response) -> Response {
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_SECURITY_POLICY, POLICY),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    response
}

pub async fn serve(
    web: Web,
    listen: String,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .with_context(|| format!("could not listen on {listen}"))?;
    tracing::info!("the web interface is on http://{listen}");
    axum::serve(listener, router(Arc::new(web)))
        .with_graceful_shutdown(stop)
        .await?;
    Ok(())
}
