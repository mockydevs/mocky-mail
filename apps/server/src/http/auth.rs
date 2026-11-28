//! Accounts on the server itself: register, sign in (with a TOTP code when
//! enrolled), sign out, change password, enrol and remove TOTP.

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::http::header::{self, HeaderMap};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    ApiError, Authed, ClientAddress, HalfSignedIn, clean_email, current_session, json_body,
    new_session, set_cookie,
};
use crate::config::Registration;
use crate::db::{Stage, User};
use crate::{Server, crypto, now, passwords, totp};

/// What the page learns about the signed-in user.
fn user_json(server: &Server, user: &User) -> Value {
    let codes = if user.totp.is_some() {
        server.db.recovery_codes_left(&user.id).unwrap_or(0)
    } else {
        0
    };
    json!({
        "id": user.id,
        "email": user.email,
        "totpEnabled": user.totp.is_some(),
        "recoveryCodesLeft": codes,
    })
}

/// What the page needs before anyone signs in.
fn server_json(server: &Server) -> Value {
    json!({
        "registration": server.config.registration.as_str(),
        "google": mail_auth::configured(mail_auth::Provider::Google),
        "microsoft": mail_auth::configured(mail_auth::Provider::Microsoft),
    })
}

/// Sign `user` in fully: a new session, its cookie, and the user.
fn signed_in(server: &Server, user: &User) -> Result<Response, ApiError> {
    let (id, row) = new_session(server, &user.id, Stage::Full)?;
    let mut response = Json(json!({
        "signedIn": true,
        "user": user_json(server, user),
        "csrfToken": row.csrf,
        "server": server_json(server),
    }))
    .into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        set_cookie(server, Some(&id), server.config.session_secs),
    );
    Ok(response)
}

/// `GET /api/session`: who is signed in, with the CSRF token.
pub async fn session(State(server): State<Arc<Server>>, headers: HeaderMap) -> Response {
    if let Ok(session) = current_session(&server, &headers, Stage::Full)
        && let Ok(Some(user)) = server.db.user(&session.user_id)
    {
        return Json(json!({
            "signedIn": true,
            "user": user_json(&server, &user),
            "csrfToken": session.csrf,
            "server": server_json(&server),
        }))
        .into_response();
    }
    if let Ok(session) = current_session(&server, &headers, Stage::Totp) {
        return Json(json!({
            "signedIn": false,
            "totpRequired": true,
            "csrfToken": session.csrf,
            "server": server_json(&server),
        }))
        .into_response();
    }
    Json(json!({ "signedIn": false, "server": server_json(&server) })).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisterInput {
    email: String,
    password: String,
    #[serde(default)]
    invite: Option<String>,
}

/// `POST /api/auth/register`.
pub async fn register(
    State(server): State<Arc<Server>>,
    ClientAddress(address): ClientAddress,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let input: RegisterInput = json_body(&headers, &body)?;
    if server.config.registration == Registration::Closed {
        return Err(ApiError::forbidden(
            "New accounts can't be made here. Ask whoever runs this server.",
        ));
    }
    let now = now();
    let key = format!("register:{address}");
    server
        .register_limiter
        .check(&key, now)
        .map_err(ApiError::too_many)?;
    server.register_limiter.fail(&key, now);
    let email = clean_email(&input.email)
        .ok_or_else(|| ApiError::invalid("Enter a valid email address."))?;
    passwords::check_new(&input.password).map_err(ApiError::invalid)?;
    if server.db.count_users()? >= server.config.max_users {
        return Err(ApiError::forbidden(
            "This server has no room for more accounts.",
        ));
    }
    let invite_hash = match server.config.registration {
        Registration::Invite => {
            let code = input.invite.as_deref().unwrap_or_default().trim();
            let hash = crypto::sha256_hex(code);
            if code.is_empty() || !server.db.take_invite(&hash, &email, now)? {
                return Err(ApiError::forbidden(
                    "That invitation isn't valid for this address, or it was used or has expired.",
                ));
            }
            Some(hash)
        }
        Registration::Open | Registration::Closed => None,
    };
    let made = make_user(&server, &email, input.password).await;
    let user = match made {
        Ok(Some(user)) => user,
        other => {
            if let Some(hash) = invite_hash {
                server.db.restore_invite(&hash)?;
            }
            return match other {
                Ok(_) => Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "invalid",
                    "There is already an account with this address. Sign in instead.",
                )),
                Err(error) => Err(error),
            };
        }
    };
    if let Err(error) = server.user_runtime(&user).await {
        eprintln!("{error}");
    }
    signed_in(&server, &user)
}

/// Make a user with a fresh data key; `None` when the address is taken.
async fn make_user(
    server: &Server,
    email: &str,
    password: String,
) -> Result<Option<User>, ApiError> {
    let hash = passwords::hash_async(password, server.config.argon2_kib)
        .await
        .map_err(ApiError::internal)?;
    let id = crypto::hex_id()?;
    let key = crypto::DataKey::generate()?;
    let wrapped = server.config.master_key.wrap(&id, &key)?;
    if !server.db.insert_user(&id, email, &hash, &wrapped, now())? {
        return Ok(None);
    }
    crate::host::UserDirs::new(&server.config.data_dir, &id)
        .create()
        .map_err(ApiError::internal)?;
    Ok(server.db.user(&id)?)
}

#[derive(Deserialize)]
struct LoginInput {
    email: String,
    password: String,
}

fn account_key(email: &str) -> String {
    format!("account:{}", email.trim().to_lowercase())
}

/// `POST /api/auth/login`.
pub async fn login(
    State(server): State<Arc<Server>>,
    ClientAddress(address): ClientAddress,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let input: LoginInput = json_body(&headers, &body)?;
    let now = now();
    let address_key = format!("address:{address}");
    let account = account_key(&input.email);
    server
        .address_limiter
        .check(&address_key, now)
        .map_err(ApiError::too_many)?;
    server
        .account_limiter
        .check(&account, now)
        .map_err(ApiError::too_many)?;
    let user = match clean_email(&input.email) {
        Some(email) if input.password.len() <= passwords::MAX_LEN => {
            server.db.user_by_email(&email)?
        }
        _ => None,
    };
    let right = passwords::verify_async(
        input.password,
        user.as_ref().map(|u| u.password_hash.clone()),
        server.config.argon2_kib,
    )
    .await;
    let Some(user) = user.filter(|_| right) else {
        server.address_limiter.fail(&address_key, now);
        server.account_limiter.fail(&account, now);
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "auth",
            "That email address and password don't match an account here.",
        ));
    };
    if user.totp.is_some() {
        let (id, row) = new_session(&server, &user.id, Stage::Totp)?;
        let mut response = Json(json!({
            "signedIn": false,
            "totpRequired": true,
            "csrfToken": row.csrf,
            "server": server_json(&server),
        }))
        .into_response();
        response.headers_mut().insert(
            header::SET_COOKIE,
            set_cookie(&server, Some(&id), super::TOTP_STAGE_SECS),
        );
        return Ok(response);
    }
    server.account_limiter.succeed(&account);
    if let Err(error) = server.user_runtime(&user).await {
        eprintln!("{error}");
    }
    signed_in(&server, &user)
}

/// The user's TOTP secret, decrypted.
fn totp_secret(server: &Server, user: &User, sealed: &[u8]) -> Result<Vec<u8>, ApiError> {
    let key = server
        .config
        .master_key
        .unwrap_key(&user.id, &user.wrapped_key)?;
    Ok(key.open(&totp_aad(&user.id), sealed)?)
}

fn totp_aad(user_id: &str) -> Vec<u8> {
    format!("mocky-mail-server totp v1\0{user_id}").into_bytes()
}

/// Whether `code` is the user's current TOTP code (used up if so) or one
/// of their recovery codes (used up if so).
fn second_factor(server: &Server, user: &User, code: &str) -> Result<bool, ApiError> {
    let Some(sealed) = &user.totp else {
        return Ok(false);
    };
    let digits: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() == 6 && digits.chars().all(|c| c.is_ascii_digit()) {
        let secret = totp_secret(server, user, sealed)?;
        return match totp::matching_step(&secret, &digits, now()) {
            Some(step) => Ok(server.db.use_totp_step(&user.id, step)?),
            None => Ok(false),
        };
    }
    Ok(server
        .db
        .use_recovery_code(&user.id, &totp::recovery_hash(code))?)
}

#[derive(Deserialize)]
struct CodeInput {
    code: String,
}

/// `POST /api/auth/totp`: the second step of signing in.
pub async fn totp(
    State(server): State<Arc<Server>>,
    ClientAddress(address): ClientAddress,
    half: HalfSignedIn,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let input: CodeInput = json_body(&headers, &body)?;
    let now = now();
    let account = account_key(&half.user.email);
    let address_key = format!("address:{address}");
    server
        .account_limiter
        .check(&account, now)
        .map_err(ApiError::too_many)?;
    if !second_factor(&server, &half.user, &input.code)? {
        server.account_limiter.fail(&account, now);
        server.address_limiter.fail(&address_key, now);
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "auth",
            "That code isn't right. Check your authenticator app and try again.",
        ));
    }
    server.account_limiter.succeed(&account);
    // A new session id once fully signed in.
    server.db.delete_session(&half.session.id_hash)?;
    let user = server
        .db
        .user(&half.user.id)?
        .ok_or_else(ApiError::signed_out)?;
    if let Err(error) = server.user_runtime(&user).await {
        eprintln!("{error}");
    }
    signed_in(&server, &user)
}

/// `POST /api/auth/logout`.
pub async fn logout(
    State(server): State<Arc<Server>>,
    authed: Authed,
) -> Result<Response, ApiError> {
    server.db.delete_session(&authed.session.id_hash)?;
    if let Some(user) = server.users.running(&authed.user.id) {
        user.host.forget_session(&authed.session.id_hash);
    }
    let mut response = Json(json!({ "ok": true })).into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, set_cookie(&server, None, 0));
    Ok(response)
}

/// Check the user's password, counting a wrong one against the account.
async fn check_password(server: &Server, user: &User, password: String) -> Result<(), ApiError> {
    let now = now();
    let account = account_key(&user.email);
    server
        .account_limiter
        .check(&account, now)
        .map_err(ApiError::too_many)?;
    if password.len() > passwords::MAX_LEN
        || !passwords::verify_async(
            password,
            Some(user.password_hash.clone()),
            server.config.argon2_kib,
        )
        .await
    {
        server.account_limiter.fail(&account, now);
        return Err(ApiError::forbidden("Your current password isn't right."));
    }
    Ok(())
}

#[derive(Deserialize)]
struct PasswordInput {
    current: String,
    next: String,
}

/// `POST /api/auth/password`: every other session ends, this one gets a
/// new id.
pub async fn change_password(
    State(server): State<Arc<Server>>,
    authed: Authed,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let input: PasswordInput = json_body(&headers, &body)?;
    passwords::check_new(&input.next).map_err(ApiError::invalid)?;
    check_password(&server, &authed.user, input.current).await?;
    let hash = passwords::hash_async(input.next, server.config.argon2_kib)
        .await
        .map_err(ApiError::internal)?;
    server.db.set_password(&authed.user.id, &hash)?;
    server.db.delete_user_sessions(&authed.user.id, None)?;
    signed_in(&server, &authed.user)
}

/// `POST /api/auth/totp/enrol`: a new secret to scan, not on until a code
/// from it is confirmed.
pub async fn totp_enrol(
    State(server): State<Arc<Server>>,
    authed: Authed,
) -> Result<Response, ApiError> {
    if authed.user.totp.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "invalid",
            "Two-step sign-in is already on. Turn it off first to set up a new device.",
        ));
    }
    let secret = totp::new_secret()?;
    let key = server
        .config
        .master_key
        .unwrap_key(&authed.user.id, &authed.user.wrapped_key)?;
    let sealed = key.seal(&totp_aad(&authed.user.id), &secret)?;
    server.db.set_totp_pending(&authed.user.id, Some(&sealed))?;
    let uri = totp::otpauth_uri(&secret, &authed.user.email);
    let qr = totp::qr_svg(&uri).map(|svg| {
        format!(
            "data:image/svg+xml;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(svg)
        )
    });
    Ok(Json(json!({
        "secret": totp::base32(&secret),
        "otpauthUri": uri,
        "qrCode": qr,
    }))
    .into_response())
}

/// `POST /api/auth/totp/confirm`: turn TOTP on with a code from the new
/// secret; the recovery codes, shown once.
pub async fn totp_confirm(
    State(server): State<Arc<Server>>,
    authed: Authed,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let input: CodeInput = json_body(&headers, &body)?;
    let Some(sealed) = &authed.user.totp_pending else {
        return Err(ApiError::invalid(
            "Start setting up two-step sign-in first.",
        ));
    };
    let secret = totp_secret(&server, &authed.user, sealed)?;
    let Some(step) = totp::matching_step(&secret, &input.code, now()) else {
        return Err(ApiError::invalid(
            "That code isn't right. Check the time on your phone and try the newest code.",
        ));
    };
    let codes = totp::recovery_codes()?;
    let hashes: Vec<String> = codes.iter().map(|c| totp::recovery_hash(c)).collect();
    server
        .db
        .set_totp(&authed.user.id, Some(sealed), &hashes, step)?;
    // Other browsers signed in without the second step: sign them out.
    server
        .db
        .delete_user_sessions(&authed.user.id, Some(&authed.session.id_hash))?;
    Ok(Json(json!({ "recoveryCodes": codes })).into_response())
}

#[derive(Deserialize)]
struct DisableInput {
    password: String,
    code: String,
}

/// `POST /api/auth/totp/disable`: needs the password and a code.
pub async fn totp_disable(
    State(server): State<Arc<Server>>,
    authed: Authed,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let input: DisableInput = json_body(&headers, &body)?;
    check_password(&server, &authed.user, input.password).await?;
    if !second_factor(&server, &authed.user, &input.code)? {
        server
            .account_limiter
            .fail(&account_key(&authed.user.email), now());
        return Err(ApiError::forbidden("That code isn't right."));
    }
    server.db.set_totp(&authed.user.id, None, &[], 0)?;
    Ok(Json(json!({ "ok": true })).into_response())
}
