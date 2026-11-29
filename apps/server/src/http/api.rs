//! The mail API: commands, events, uploads, downloads, attachment
//! previews, and the pages Google and Microsoft sign-in goes through.

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Multipart, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::http::header::{self, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Redirect, Response};
use base64::Engine as _;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::broadcast::error::RecvError;

use super::{
    ApiError, Authed, current_session, is_json, oauth_cookie, ok_json, session_alive,
    session_cookie, set_oauth_cookie,
};
use crate::db::Stage;
use crate::files::{Upload, content_disposition};
use crate::oauth::{Browser, Callback};
use crate::users::UserRuntime;
use crate::{Server, allowlist, crypto, now};

/// Most files in one upload.
const MAX_FILES: usize = 50;

/// The commands that add a mail account (limited per user).
const ADDS_ACCOUNT: &[&str] = &["add_account", "add_oauth_account", "add_exchange_account"];

/// The HTTP status for a command's error kind. A mail server refusing a
/// sign-in is 422, never 401, which means the session here ended.
fn status_for(kind: &str) -> StatusCode {
    match kind {
        "invalid" => StatusCode::BAD_REQUEST,
        "not_found" => StatusCode::NOT_FOUND,
        "too_large" => StatusCode::PAYLOAD_TOO_LARGE,
        "auth" => StatusCode::UNPROCESSABLE_ENTITY,
        "connect" | "tls" => StatusCode::BAD_GATEWAY,
        "config" => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

/// What every connection failure says to the browser.
pub const CONNECT_FAILED: &str = "Couldn't connect to that server.";

/// A command's error as the browser sees it. Connection and TLS failures
/// (and the connection policy's refusals) say only [`CONNECT_FAILED`]:
/// the host, port, TLS or greeting detail would let someone map what the
/// server can reach. The detail goes to the server's log.
fn shown(user_id: &str, command: &str, mut error: mail_app::AppError) -> mail_app::AppError {
    if matches!(error.kind, "connect" | "tls") {
        eprintln!("{command} for user {user_id}: {}", error.message);
        CONNECT_FAILED.clone_into(&mut error.message);
    }
    error
}

async fn runtime(server: &Server, authed: &Authed) -> Result<Arc<UserRuntime>, ApiError> {
    Ok(server.user_runtime(&authed.user).await?)
}

/// `POST /api/call/<command>` with the arguments as a JSON object:
/// `{ ok, downloads? }` or `{ error: { kind, message, adminConsentUrl? } }`.
pub async fn call(
    State(server): State<Arc<Server>>,
    authed: Authed,
    Path(command): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    if !allowlist::allowed(&command) {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "invalid",
            format!("{command} is not available in the browser."),
        ));
    }
    let args: Value = if body.is_empty() {
        Value::Null
    } else if is_json(&headers) {
        serde_json::from_slice(&body)
            .map_err(|_| ApiError::invalid("The arguments must be JSON."))?
    } else {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "invalid",
            "Send the arguments as JSON.",
        ));
    };
    if !matches!(args, Value::Object(_) | Value::Null) {
        return Err(ApiError::invalid("The arguments must be a JSON object."));
    }
    let user = runtime(&server, &authed).await?;
    // Adding a mail account: one at a time per user, and not past the
    // limit.
    let _adding = if ADDS_ACCOUNT.contains(&command.as_str()) {
        let guard = user.adding.lock().await;
        let count = user
            .ctx
            .state
            .store
            .list_accounts()
            .map_err(ApiError::internal)?
            .len();
        if u64::try_from(count).unwrap_or(u64::MAX) >= server.config.max_accounts_per_user {
            return Err(ApiError::forbidden(format!(
                "You can have up to {} mail accounts here. Remove one to add another.",
                server.config.max_accounts_per_user
            )));
        }
        Some(guard)
    } else {
        None
    };
    let (result, downloads) = user.call(&authed.session.id_hash, &command, args).await;
    Ok(match result {
        Ok(value) if downloads.is_empty() => ok_json(value),
        Ok(value) => Json(json!({ "ok": value, "downloads": downloads })).into_response(),
        Err(error) => {
            let error = shown(&authed.user.id, &command, error);
            (status_for(error.kind), Json(json!({ "error": error }))).into_response()
        }
    })
}

/// `GET /api/events`: a WebSocket of `{event, payload}` for the signed-in
/// user, from pages of this site only.
pub async fn events(
    State(server): State<Arc<Server>>,
    headers: HeaderMap,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, ApiError> {
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    if origin != Some(server.config.origin().as_str()) {
        return Err(ApiError::forbidden(
            "Events are only for this site's pages.",
        ));
    }
    let session = current_session(&server, &headers, Stage::Full)?;
    let user = server
        .db
        .user(&session.user_id)?
        .ok_or_else(ApiError::signed_out)?;
    let upgrade = upgrade.map_err(|rejection| {
        ApiError::new(rejection.status(), "invalid", "Open this as a WebSocket.")
    })?;
    let runtime = server.user_runtime(&user).await?;
    // Held for as long as the socket is open.
    let Some(slot) = runtime.host.open_socket(server.config.max_sockets_per_user) else {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "busy",
            "Mocky Mail is open in too many tabs. Close some and reload this one.",
        ));
    };
    let events = runtime.host.subscribe();
    let id_hash = session.id_hash;
    Ok(upgrade.on_upgrade(move |socket| async move {
        pump(socket, events, server, id_hash, runtime).await;
        drop(slot);
    }))
}

/// Forward the user's events until the socket closes or the session ends.
async fn pump(
    mut socket: WebSocket,
    mut events: tokio::sync::broadcast::Receiver<String>,
    server: Arc<Server>,
    id_hash: String,
    user: Arc<UserRuntime>,
) {
    let mut check = tokio::time::interval(Duration::from_secs(30));
    check.tick().await;
    loop {
        tokio::select! {
            event = events.recv() => {
                let text = match event {
                    Ok(text) => text,
                    // Fell behind: the page reloads what it shows.
                    Err(RecvError::Lagged(_)) => json!({ "event": "server://resync", "payload": {} }).to_string(),
                    Err(RecvError::Closed) => break,
                };
                if socket.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => user.touch(),
            },
            _ = check.tick() => {
                if !session_alive(&server, &id_hash) {
                    let _ = socket
                        .send(Message::Close(Some(CloseFrame { code: 4001, reason: "signed out".into() })))
                        .await;
                    break;
                }
                user.touch();
            }
        }
    }
}

/// `POST /api/upload` (multipart): files for this session's next file
/// picker (`pick_attachments`, imports), replacing any not picked yet.
/// A session sends a few at a time at most, everyone's uploads together
/// stay under a limit, and none takes the user past their disk quota.
pub async fn upload(
    State(server): State<Arc<Server>>,
    authed: Authed,
    multipart: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> Result<Response, ApiError> {
    let mut multipart = multipart.map_err(|_| ApiError::invalid("Send the files as a form."))?;
    let Some(mut ticket) = server.uploads.enter(&authed.session.id_hash) else {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "busy",
            "Wait for the files already being sent to finish.",
        ));
    };
    let user = runtime(&server, &authed).await?;
    let quota = user.host.quota();
    let user_dir = user.host.dirs().root.clone();
    let mut room = quota.remaining(&user_dir, true);
    if room == 0 {
        return Err(ApiError::new(
            StatusCode::INSUFFICIENT_STORAGE,
            "too_large",
            quota.full_message(),
        ));
    }
    let max = server.config.max_upload_bytes;
    let mut uploads: Vec<Upload> = Vec::new();
    let failed = |uploads: &[Upload], error: ApiError| {
        for upload in uploads {
            if let Some(dir) = upload.path.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        Err(error)
    };
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(_) => return failed(&uploads, ApiError::invalid("The upload broke off.")),
        };
        let Some(name) = field.file_name().map(str::to_owned) else {
            continue;
        };
        if uploads.len() >= MAX_FILES {
            return failed(&uploads, ApiError::invalid("Choose fewer files at once."));
        }
        let mut file_name = mail_core::message::safe_file_name(&name);
        if file_name.is_empty() {
            "file".clone_into(&mut file_name);
        }
        let id = crypto::hex_id()?;
        let dir = user.host.dirs().uploads.join(&id);
        let path = dir.join(&file_name);
        let limits = Limits {
            file: max,
            room,
            quota_message: quota.full_message(),
        };
        let written = write_field(field, &dir, &path, &limits, &mut ticket).await;
        let size = match written {
            Ok(size) => size,
            Err(error) => {
                let _ = std::fs::remove_dir_all(&dir);
                return failed(&uploads, error);
            }
        };
        room = room.saturating_sub(size);
        uploads.push(Upload {
            id,
            path,
            file_name,
            size,
        });
    }
    let listed: Vec<Value> = uploads
        .iter()
        .map(|u| json!({ "id": u.id, "fileName": u.file_name, "size": u.size }))
        .collect();
    user.host.set_uploads(&authed.session.id_hash, uploads);
    Ok(Json(json!({ "uploads": listed })).into_response())
}

/// How much one uploaded file may be.
struct Limits {
    /// The largest upload.
    file: u64,
    /// What is left of the user's quota.
    room: u64,
    /// What to say when that runs out.
    quota_message: String,
}

/// Write one uploaded file, refusing it past the limits.
async fn write_field(
    mut field: axum::extract::multipart::Field<'_>,
    dir: &std::path::Path,
    path: &std::path::Path,
    limits: &Limits,
    ticket: &mut crate::quota::UploadTicket<'_>,
) -> Result<u64, ApiError> {
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(ApiError::internal)?;
    let mut file = tokio::fs::File::create(path)
        .await
        .map_err(ApiError::internal)?;
    let mut size: u64 = 0;
    loop {
        let chunk = match field.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(_) => {
                return Err(ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "too_large",
                    "That upload is too large or broke off.",
                ));
            }
        };
        let length = u64::try_from(chunk.len()).unwrap_or(u64::MAX);
        size = size.saturating_add(length);
        if size > limits.file {
            return Err(ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                format!(
                    "That file is too large. The limit is {} MB.",
                    limits.file / (1024 * 1024)
                ),
            ));
        }
        if size > limits.room {
            return Err(ApiError::new(
                StatusCode::INSUFFICIENT_STORAGE,
                "too_large",
                limits.quota_message.clone(),
            ));
        }
        if !ticket.take(length) {
            return Err(ApiError {
                retry_after: Some(30),
                ..ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "busy",
                    "The server is busy receiving other files. Try again in a moment.",
                )
            });
        }
        file.write_all(&chunk).await.map_err(ApiError::internal)?;
    }
    file.flush().await.map_err(ApiError::internal)?;
    Ok(size)
}

/// `GET /api/download/<token>`: a save, once, by the user it was made for.
pub async fn download(
    State(server): State<Arc<Server>>,
    authed: Authed,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let owner = crate::files::owner(&authed.user.id, &authed.session.id_hash);
    let Some(download) = server.downloads.take(&token, &owner, now()) else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "That download has expired. Save it again.",
        ));
    };
    let file = tokio::fs::File::open(&download.path)
        .await
        .map_err(|_| ApiError::new(StatusCode::NOT_FOUND, "not_found", "That file is gone."))?;
    let length = file.metadata().await.map(|m| m.len()).ok();
    // Gone from the folder now on systems that allow it (the open file
    // still streams); otherwise housekeeping removes it.
    let _ = tokio::fs::remove_file(&download.path).await;
    let mut response = Body::from_stream(tokio_util::io::ReaderStream::new(file)).into_response();
    let out = response.headers_mut();
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(value) = HeaderValue::from_str(&content_disposition(&download.file_name)) {
        out.insert(header::CONTENT_DISPOSITION, value);
    }
    if let Some(length) = length {
        out.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    }
    Ok(response)
}

/// `GET /api/attachments/<message>/<index>`: an attachment's bytes for the
/// in-app preview (photos, PDFs and text only, as `preview_attachment`).
pub async fn attachment(
    State(server): State<Arc<Server>>,
    authed: Authed,
    Path((message_id, index)): Path<(String, usize)>,
) -> Result<Response, ApiError> {
    let user = runtime(&server, &authed).await?;
    let (result, _) = user
        .call(
            &authed.session.id_hash,
            "preview_attachment",
            json!({ "messageId": message_id, "index": index }),
        )
        .await;
    let encoded = match result {
        Ok(Value::String(encoded)) => encoded,
        Ok(_) => return Err(ApiError::internal("preview_attachment didn't return bytes")),
        Err(error) => {
            let error = shown(&authed.user.id, "preview_attachment", error);
            return Ok((status_for(error.kind), Json(json!({ "error": error }))).into_response());
        }
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(ApiError::internal)?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            ),
            (
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment"),
            ),
        ],
        bytes,
    )
        .into_response())
}

/// `text` safe inside HTML (element content or a quoted attribute).
fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// A small page of its own (the sign-in window).
fn page(status: StatusCode, title: &str, text: &str, close: bool) -> Response {
    let script = if close {
        "<script src=\"/oauth/done.js\"></script>"
    } else {
        ""
    };
    // The text can carry what the provider sent back: escaped.
    let (title, text) = (escape_html(title), escape_html(text));
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>{title}</title><style>body{{font:16px/1.5 system-ui,sans-serif;max-width:32em;margin:15vh auto;padding:0 1em;color:#1c2333}}@media(prefers-color-scheme:dark){{body{{background:#121620;color:#e8ecf4}}}}</style></head><body><h1>{title}</h1><p>{text}</p>{script}</body></html>"
    );
    (
        status,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        )],
        html,
    )
        .into_response()
}

/// `GET /oauth/start`: the sign-in window, opened as a sign-in command is
/// sent; once the command has started the sign-in, off to the provider,
/// with a cookie that only this window's browser holds.
pub async fn oauth_start(State(server): State<Arc<Server>>, headers: HeaderMap) -> Response {
    let Ok(session) = current_session(&server, &headers, Stage::Full) else {
        return page(
            StatusCode::UNAUTHORIZED,
            "Sign in first",
            "Sign in to Mocky Mail in its own tab, then try again.",
            false,
        );
    };
    let Ok(browser) = crypto::token() else {
        return ApiError::internal("no randomness for the sign-in cookie").into_response();
    };
    let wait = Duration::from_secs(server.config.oauth_wait_secs);
    match server
        .oauth
        .next_for(&session.id_hash, &browser, wait)
        .await
    {
        Some(url) => {
            let mut response = Redirect::to(&url).into_response();
            response.headers_mut().insert(
                header::SET_COOKIE,
                set_oauth_cookie(&server, Some(&browser)),
            );
            response
        }
        None => page(
            StatusCode::NOT_FOUND,
            "No sign-in is waiting",
            "Close this window and try again from Mocky Mail.",
            false,
        ),
    }
}

/// `GET /oauth/callback`: where Google and Microsoft send the browser back.
/// Only the browser that `/oauth/start` sent there, while its session is
/// signed in, finishes the sign-in; the sign-in cookie is cleared.
pub async fn oauth_callback(
    State(server): State<Arc<Server>>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    let cookie = oauth_cookie(&server, &headers);
    let session = session_cookie(&server, &headers).map(|id| crypto::sha256_hex(&id));
    let browser = Browser {
        sign_in_cookie: cookie.as_deref(),
        session: session.as_deref(),
    };
    let outcome = server
        .oauth
        .callback(query.as_deref().unwrap_or_default(), browser, |hash| {
            session_alive(&server, hash)
        });
    let mut response = match outcome {
        Callback::Signed => page(
            StatusCode::OK,
            "Signed in",
            "You can close this window. Mocky Mail carries on in its own tab.",
            true,
        ),
        Callback::Refused(reason) => page(
            StatusCode::OK,
            "Sign-in didn't finish",
            &format!("{reason}. Close this window; Mocky Mail says what to do next."),
            true,
        ),
        Callback::WrongBrowser => page(
            StatusCode::FORBIDDEN,
            "This sign-in isn't yours",
            "It was started in another browser, or that browser signed out. Start again from Mocky Mail in this browser.",
            false,
        ),
        Callback::Unknown => page(
            StatusCode::BAD_REQUEST,
            "This sign-in has ended",
            "It took too long or was already used. Close this window and try again from Mocky Mail.",
            false,
        ),
    };
    response
        .headers_mut()
        .insert(header::SET_COOKIE, set_oauth_cookie(&server, None));
    response
}

/// The sign-in window closes itself (scripts come only from this site).
pub async fn oauth_done_script() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/javascript; charset=utf-8"),
        )],
        "window.setTimeout(function () { window.close(); }, 800);\n",
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_escape_what_they_show() {
        assert_eq!(
            escape_html("<script>alert('x')</script> & \"y\""),
            "&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt; &amp; &quot;y&quot;"
        );
        let response = page(
            StatusCode::OK,
            "Sign-in didn't finish",
            "<img src=x onerror=alert(1)>",
            false,
        );
        assert_eq!(response.status(), StatusCode::OK);
    }
}
