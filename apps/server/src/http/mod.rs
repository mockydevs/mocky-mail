//! The HTTP side: routes, sessions, CSRF, security headers, static files.
//!
//! Sessions are random 256-bit ids in an `HttpOnly`, Secure, SameSite=Strict
//! cookie; the server keeps only their SHA-256, with an absolute expiry and
//! an idle timeout. Every request that changes something (anything but GET
//! and HEAD) must also carry the session's CSRF token in `X-CSRF-Token`
//! (it is given to the page by `/api/session` and at sign-in), and an
//! `Origin` header, when the browser sends one, must be the server's own.

mod api;
mod auth;

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequestParts, Request, State};
use axum::http::header::{self, HeaderMap, HeaderName, HeaderValue};
use axum::http::request::Parts;
use axum::http::{Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tower::Layer as _;
use tower_http::compression::CompressionLayer;
use tower_http::services::{ServeDir, ServeFile};

use crate::db::{SessionRow, Stage, User};
use crate::{Server, crypto, now};

/// The header the CSRF token comes in.
pub const CSRF_HEADER: &str = "x-csrf-token";
/// Largest JSON body for a command (drafts with pictures in them).
const MAX_JSON_BYTES: usize = 32 * 1024 * 1024;
/// A session's last use is written at most this often, seconds.
const TOUCH_EVERY: u64 = 60;
/// Password right, TOTP code still to come: this long, seconds.
pub const TOTP_STAGE_SECS: u64 = 5 * 60;
/// Half sign-ins (waiting for the TOTP code) one user may have at once.
pub const MAX_HALF_SESSIONS: u64 = 5;

/// An error answer: `{ "error": { "kind", "message" } }` with a status.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    kind: &'static str,
    message: String,
    retry_after: Option<u64>,
}

impl ApiError {
    /// An error with this status and `AppError` kind.
    pub fn new(status: StatusCode, kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            kind,
            message: message.into(),
            retry_after: None,
        }
    }

    /// Not signed in (or the sign-in ended).
    #[must_use]
    pub fn signed_out() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "auth",
            "Your sign-in has ended. Sign in again.",
        )
    }

    /// Bad input.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid", message)
    }

    /// Refused.
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "invalid", message)
    }

    /// Too many tries; wait `secs`.
    #[must_use]
    pub fn too_many(secs: u64) -> Self {
        let minutes = secs.div_ceil(60).max(1);
        Self {
            retry_after: Some(secs),
            ..Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                "auth",
                format!(
                    "Too many tries. Wait {minutes} minute{} and try again.",
                    if minutes == 1 { "" } else { "s" }
                ),
            )
        }
    }

    /// Something went wrong on the server (logged, not shown).
    pub fn internal(log: impl std::fmt::Display) -> Self {
        eprintln!("{log}");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Something went wrong on the server. Please try again.",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (
            self.status,
            Json(json!({ "error": { "kind": self.kind, "message": self.message } })),
        )
            .into_response();
        if let Some(secs) = self.retry_after
            && let Ok(value) = HeaderValue::from_str(&secs.to_string())
        {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        response
    }
}

impl From<crate::db::DbError> for ApiError {
    fn from(error: crate::db::DbError) -> Self {
        Self::internal(error)
    }
}

impl From<crate::users::StartError> for ApiError {
    fn from(error: crate::users::StartError) -> Self {
        match error {
            crate::users::StartError::Busy => Self {
                retry_after: Some(60),
                ..Self::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "busy",
                    "This server is busy. Try again in a minute.",
                )
            },
            crate::users::StartError::Failed(why) => Self::internal(why),
        }
    }
}

impl From<crypto::CryptoError> for ApiError {
    fn from(error: crypto::CryptoError) -> Self {
        Self::internal(error)
    }
}

/// An email address as typed, trimmed and lowercased; `None` if it isn't one.
#[must_use]
pub fn clean_email(text: &str) -> Option<String> {
    let email = text.trim().to_lowercase();
    let (name, domain) = email.split_once('@')?;
    let fine = !name.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && email.len() <= 254
        && !email.chars().any(|c| c.is_whitespace() || c.is_control())
        && !domain.contains('@');
    fine.then_some(email)
}

/// A JSON body, refused unless it is sent as JSON.
fn json_body<T: DeserializeOwned>(headers: &HeaderMap, body: &[u8]) -> Result<T, ApiError> {
    if !is_json(headers) {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "invalid",
            "Send JSON.",
        ));
    }
    serde_json::from_slice(body).map_err(|_| ApiError::invalid("That request isn't valid."))
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
}

// ------------------------------------------------------------- cookies

/// The session cookie's name: `__Host-` (Secure, whole site, this host
/// only) behind https.
fn cookie_name(server: &Server) -> &'static str {
    if server.config.https() {
        "__Host-mocky_session"
    } else {
        "mocky_session"
    }
}

/// The value of the request's cookie called `name`.
fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty() && v.len() <= 64)
}

/// The session id the request's cookie holds.
fn session_cookie(server: &Server, headers: &HeaderMap) -> Option<String> {
    cookie(headers, cookie_name(server))
}

/// The cookie that ties a Google or Microsoft sign-in to the browser
/// window that started it (`__Host-` on https).
fn oauth_cookie_name(server: &Server) -> &'static str {
    if server.config.https() {
        "__Host-mocky_oauth"
    } else {
        "mocky_oauth"
    }
}

/// The sign-in cookie the request carries.
fn oauth_cookie(server: &Server, headers: &HeaderMap) -> Option<String> {
    cookie(headers, oauth_cookie_name(server))
}

/// `Set-Cookie` for the sign-in cookie (or to clear it, with `None`). Lax,
/// so the provider's redirect back (a top-level GET from its site) carries
/// it; five minutes, as long as a sign-in lasts.
fn set_oauth_cookie(server: &Server, value: Option<&str>) -> HeaderValue {
    let name = oauth_cookie_name(server);
    let text = match value {
        Some(value) => format!(
            "{name}={value}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={}",
            crate::oauth::SIGN_IN_SECS
        ),
        None => format!("{name}=; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0"),
    };
    HeaderValue::from_str(&text).unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// `Set-Cookie` for a session id (or to clear it, with `None`).
fn set_cookie(server: &Server, id: Option<&str>, max_age: u64) -> HeaderValue {
    let name = cookie_name(server);
    let text = match id {
        Some(id) => {
            format!("{name}={id}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={max_age}")
        }
        None => format!("{name}=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0"),
    };
    HeaderValue::from_str(&text).unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// Make a session for `user_id`: its id (for the cookie) and its row.
fn new_session(
    server: &Server,
    user_id: &str,
    stage: Stage,
) -> Result<(String, SessionRow), ApiError> {
    let id = crypto::token()?;
    let now = now();
    let lifetime = match stage {
        Stage::Full => server.config.session_secs,
        Stage::Totp => TOTP_STAGE_SECS,
    };
    // At most so many sign-ins per user: the least recently used end. Half
    // sign-ins (password right, TOTP code to come) are counted on their
    // own, so someone with the password but not the code can't push out
    // the owner's sessions.
    let most = match stage {
        Stage::Full => server.config.max_sessions_per_user,
        Stage::Totp => MAX_HALF_SESSIONS,
    };
    let ended = server
        .db
        .trim_user_sessions(user_id, stage, most.saturating_sub(1))?;
    if let Some(user) = server.users.running(user_id) {
        for id_hash in &ended {
            user.host.forget_session(id_hash);
        }
    }
    let row = SessionRow {
        id_hash: crypto::sha256_hex(&id),
        user_id: user_id.to_owned(),
        csrf: crypto::token()?,
        stage,
        created_at: now,
        last_seen: now,
        expires_at: now.saturating_add(lifetime),
    };
    server.db.insert_session(&row)?;
    Ok((id, row))
}

/// The session the request carries, if it is valid and at `stage`.
/// Expired ones are removed.
fn current_session(
    server: &Server,
    headers: &HeaderMap,
    stage: Stage,
) -> Result<SessionRow, ApiError> {
    let id = session_cookie(server, headers).ok_or_else(ApiError::signed_out)?;
    let hash = crypto::sha256_hex(&id);
    let session = server.db.session(&hash)?.ok_or_else(ApiError::signed_out)?;
    let now = now();
    let idle_ok = session.stage == Stage::Totp
        || now.saturating_sub(session.last_seen) < server.config.idle_secs;
    if session.expires_at <= now || !idle_ok {
        server.db.delete_session(&hash)?;
        return Err(ApiError::signed_out());
    }
    if session.stage != stage {
        return Err(ApiError::signed_out());
    }
    if now.saturating_sub(session.last_seen) >= TOUCH_EVERY {
        server.db.touch_session(&hash, now)?;
    }
    Ok(session)
}

/// Whether the session with this id hash is still signed in (fully, not
/// expired, not idle too long).
fn session_alive(server: &Server, id_hash: &str) -> bool {
    let now = now();
    server.db.session(id_hash).ok().flatten().is_some_and(|s| {
        s.stage == Stage::Full
            && s.expires_at > now
            && now.saturating_sub(s.last_seen) < server.config.idle_secs
    })
}

fn safe_method(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// The CSRF token must match the session's (changes only).
fn check_csrf(parts: &Parts, session: &SessionRow) -> Result<(), ApiError> {
    if safe_method(&parts.method) {
        return Ok(());
    }
    let sent = parts
        .headers
        .get(CSRF_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if crypto::same(sent, &session.csrf) {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "This page is out of date. Reload it and try again.",
        ))
    }
}

/// A signed-in request (CSRF checked for changes).
#[derive(Debug, Clone)]
pub struct Authed {
    /// Its session.
    pub session: SessionRow,
    /// Its user.
    pub user: User,
}

impl FromRequestParts<Arc<Server>> for Authed {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        server: &Arc<Server>,
    ) -> Result<Self, Self::Rejection> {
        let session = current_session(server, &parts.headers, Stage::Full)?;
        check_csrf(parts, &session)?;
        let user = server
            .db
            .user(&session.user_id)?
            .ok_or_else(ApiError::signed_out)?;
        Ok(Self { session, user })
    }
}

/// A request half way through signing in (password right, TOTP to come).
#[derive(Debug, Clone)]
pub struct HalfSignedIn {
    /// Its session.
    pub session: SessionRow,
    /// Its user.
    pub user: User,
}

impl FromRequestParts<Arc<Server>> for HalfSignedIn {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        server: &Arc<Server>,
    ) -> Result<Self, Self::Rejection> {
        let session = current_session(server, &parts.headers, Stage::Totp)?;
        check_csrf(parts, &session)?;
        let user = server
            .db
            .user(&session.user_id)?
            .ok_or_else(ApiError::signed_out)?;
        Ok(Self { session, user })
    }
}

/// The client's address, for rate limits: the connection's, or, when the
/// connection comes from a trusted proxy, the right-most `X-Forwarded-For`
/// entry that isn't one (looking at most `MOCKY_SERVER_PROXY_HOPS` entries
/// back). IPv6 clients are counted by their /64, which one person usually
/// has whole.
#[derive(Debug, Clone)]
pub struct ClientAddress(pub String);

/// Who sent a request: `peer` (the TCP connection), believing the
/// `forwarded` (`X-Forwarded-For`) entries only as far as they come
/// through `trusted` proxies, at most `hops` of them.
#[must_use]
pub fn client_address(
    peer: IpAddr,
    forwarded: &[&str],
    trusted: &[mail_sync::net::Cidr],
    hops: usize,
) -> IpAddr {
    let is_trusted = |ip: IpAddr| trusted.iter().any(|net| net.contains(ip));
    let mut client = mail_sync::net::canonical(peer);
    if !is_trusted(client) {
        return client;
    }
    let entries = forwarded
        .iter()
        .flat_map(|header| header.split(','))
        .map(str::trim)
        .collect::<Vec<_>>();
    for entry in entries.iter().rev().take(hops) {
        let Some(ip) = forwarded_ip(entry) else {
            break;
        };
        client = mail_sync::net::canonical(ip);
        if !is_trusted(client) {
            break;
        }
    }
    client
}

/// An `X-Forwarded-For` entry's address (`1.2.3.4`, `1.2.3.4:5678`,
/// `[2001:db8::1]:443`, `2001:db8::1`).
fn forwarded_ip(entry: &str) -> Option<IpAddr> {
    if let Ok(ip) = entry.parse::<IpAddr>() {
        return Some(ip);
    }
    entry.parse::<SocketAddr>().ok().map(|a| a.ip())
}

/// The rate-limit key for an address: IPv6 by its /64.
#[must_use]
pub fn address_key(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => {
            let [a, b, c, d, ..] = v6.segments();
            format!("{a:x}:{b:x}:{c:x}:{d:x}::/64")
        }
    }
}

impl FromRequestParts<Arc<Server>> for ClientAddress {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        server: &Arc<Server>,
    ) -> Result<Self, Self::Rejection> {
        let Some(peer) = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip())
        else {
            return Ok(Self("unknown".to_owned()));
        };
        let forwarded: Vec<&str> = parts
            .headers
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect();
        let client = client_address(
            peer,
            &forwarded,
            &server.config.trusted_proxies,
            server.config.proxy_hops,
        );
        Ok(Self(address_key(client)))
    }
}

// -------------------------------------------------------------- headers

/// The Content-Security-Policy: the desktop app's
/// (`apps/desktop/src-tauri/tauri.conf.json`), with the server's own
/// WebSocket instead of Tauri's IPC, and no framing by other sites.
#[must_use]
pub fn content_security_policy(server: &Server) -> String {
    let url = &server.config.public_url;
    let ws_scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    let host = url.host_str().unwrap_or("localhost");
    let host = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: cid: https:; font-src 'self'; connect-src 'self' {ws_scheme}://{host}; frame-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'self'"
    )
}

struct SecurityHeaders {
    headers: Vec<(HeaderName, HeaderValue)>,
}

impl SecurityHeaders {
    fn new(server: &Server) -> Self {
        let mut headers = vec![
            (
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_str(&content_security_policy(server))
                    .unwrap_or_else(|_| HeaderValue::from_static("default-src 'self'")),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            (
                header::REFERRER_POLICY,
                HeaderValue::from_static("no-referrer"),
            ),
            (
                HeaderName::from_static("permissions-policy"),
                HeaderValue::from_static(
                    "camera=(), microphone=(), geolocation=(), payment=(), usb=(), serial=(), bluetooth=(), display-capture=()",
                ),
            ),
            (
                header::X_FRAME_OPTIONS,
                HeaderValue::from_static("SAMEORIGIN"),
            ),
            (
                HeaderName::from_static("cross-origin-resource-policy"),
                HeaderValue::from_static("same-origin"),
            ),
        ];
        if server.config.hsts {
            headers.push((
                header::STRICT_TRANSPORT_SECURITY,
                HeaderValue::from_static("max-age=31536000"),
            ));
        }
        Self { headers }
    }
}

/// Every answer gets the security headers; API answers are never cached.
async fn security_headers(
    State(headers): State<Arc<SecurityHeaders>>,
    request: Request,
    next: Next,
) -> Response {
    let api = request.uri().path().starts_with("/api/");
    let mut response = next.run(request).await;
    let out = response.headers_mut();
    for (name, value) in &headers.headers {
        out.insert(name.clone(), value.clone());
    }
    if api {
        out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

/// Changes coming from another site's page are refused, whatever cookie
/// they carry.
async fn same_origin(State(server): State<Arc<Server>>, request: Request, next: Next) -> Response {
    if !safe_method(request.method()) {
        let origin = request
            .headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok());
        if let Some(origin) = origin
            && origin != server.config.origin()
        {
            return ApiError::forbidden("Requests from other sites are refused.").into_response();
        }
    }
    next.run(request).await
}

/// Built files have hashed names and never change; the page itself is
/// checked each time.
async fn static_cache(request: Request, next: Next) -> Response {
    let immutable = request.uri().path().starts_with("/assets/");
    let mut response = next.run(request).await;
    let value = if immutable && response.status().is_success() {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
    response
}

async fn health() -> &'static str {
    "ok"
}

async fn api_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "There is nothing here.")
}

/// The whole site.
pub fn router(server: &Arc<Server>) -> Router {
    let upload_limit = usize::try_from(server.config.max_upload_bytes)
        .unwrap_or(usize::MAX)
        .saturating_add(1024 * 1024);
    let api = Router::new()
        .route("/api/session", get(auth::session))
        .route("/api/auth/register", post(auth::register))
        .route("/api/auth/login", post(auth::login))
        .route("/api/auth/totp", post(auth::totp))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/auth/password", post(auth::change_password))
        .route("/api/auth/totp/enrol", post(auth::totp_enrol))
        .route("/api/auth/totp/confirm", post(auth::totp_confirm))
        .route("/api/auth/totp/disable", post(auth::totp_disable))
        .route(
            "/api/call/{command}",
            post(api::call).layer(DefaultBodyLimit::max(MAX_JSON_BYTES)),
        )
        .route("/api/events", get(api::events))
        .route(
            "/api/upload",
            post(api::upload).layer(DefaultBodyLimit::max(upload_limit)),
        )
        .route("/api/download/{token}", get(api::download))
        .route(
            "/api/attachments/{message_id}/{index}",
            get(api::attachment),
        )
        .route("/api/{*rest}", any(api_not_found))
        .route("/oauth/start", get(api::oauth_start))
        .route("/oauth/callback", get(api::oauth_callback))
        .route("/oauth/done.js", get(api::oauth_done_script))
        .route("/healthz", get(health))
        .layer(middleware::from_fn_with_state(
            Arc::clone(server),
            same_origin,
        ))
        .with_state(Arc::clone(server));

    let web_dir = &server.config.web_dir;
    let files = ServeDir::new(web_dir)
        .append_index_html_on_directories(true)
        .fallback(ServeFile::new(web_dir.join("index.html")));
    let site = Router::new()
        .fallback_service(CompressionLayer::new().layer(files))
        .layer(middleware::from_fn(static_cache));

    api.fallback_service(site)
        .layer(middleware::from_fn_with_state(
            Arc::new(SecurityHeaders::new(server)),
            security_headers,
        ))
}

/// `{ ok: value }` with any downloads.
fn ok_json(value: Value) -> Response {
    let mut answer = serde_json::Map::new();
    answer.insert("ok".to_owned(), value);
    Json(Value::Object(answer)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_addresses_are_checked_and_normalised() {
        assert_eq!(
            clean_email("  Ann@Example.COM ").as_deref(),
            Some("ann@example.com")
        );
        for bad in [
            "",
            "ann",
            "@example.com",
            "ann@",
            "ann@example",
            "a b@example.com",
            "a@b@c.com",
            "ann@.com",
        ] {
            assert_eq!(clean_email(bad), None, "{bad}");
        }
    }

    #[test]
    fn forwarded_addresses_are_believed_only_from_trusted_proxies() {
        use mail_sync::net::Cidr;
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let proxy = [Cidr::parse("10.0.1.0/24").unwrap()];
        // Not from a proxy: the header is the client's own claim.
        assert_eq!(
            client_address(ip("203.0.113.5"), &["1.1.1.1"], &proxy, 1),
            ip("203.0.113.5")
        );
        // From the proxy: the entry it added (the right-most), not one the
        // client wrote in front of it.
        assert_eq!(
            client_address(ip("10.0.1.7"), &["6.6.6.6, 198.51.100.9"], &proxy, 1),
            ip("198.51.100.9")
        );
        assert_eq!(
            client_address(ip("10.0.1.7"), &["6.6.6.6", "198.51.100.9:4711"], &proxy, 1),
            ip("198.51.100.9")
        );
        // Two proxies (a CDN in front): only with two hops, and only past
        // addresses that are proxies too.
        let two = [
            Cidr::parse("10.0.1.0/24").unwrap(),
            Cidr::parse("173.245.48.0/20").unwrap(),
        ];
        let chain = ["6.6.6.6, 198.51.100.9, 173.245.48.10"];
        assert_eq!(
            client_address(ip("10.0.1.7"), &chain, &two, 1),
            ip("173.245.48.10")
        );
        assert_eq!(
            client_address(ip("10.0.1.7"), &chain, &two, 3),
            ip("198.51.100.9")
        );
        // Nothing trusted by default; no header or a broken one: the proxy.
        assert_eq!(
            client_address(ip("10.0.1.7"), &["198.51.100.9"], &[], 1),
            ip("10.0.1.7")
        );
        assert_eq!(
            client_address(ip("10.0.1.7"), &[], &proxy, 1),
            ip("10.0.1.7")
        );
        assert_eq!(
            client_address(ip("10.0.1.7"), &["not an address"], &proxy, 1),
            ip("10.0.1.7")
        );
        assert_eq!(address_key(ip("198.51.100.9")), "198.51.100.9");
        assert_eq!(address_key(ip("2001:db8:1:2:3:4:5:6")), "2001:db8:1:2::/64");
    }
}
