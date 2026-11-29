//! The server end to end, in process: accounts, sessions, CSRF, rate
//! limits, TOTP, the command allowlist, per-user isolation, uploads and
//! downloads, the WebSocket, security headers and static files.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines,
    missing_docs
)]

mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use common::{Client, ORIGIN, PASSWORD, TestServer, login, raw, register, start};
use futures::{SinkExt as _, StreamExt as _};
use mocky_mail_server::config::Registration;
use serde_json::{Value, json};

#[tokio::test]
async fn register_sign_out_and_sign_in_again() {
    let server = start("auth", |_| {});
    let client = register(&server, "Ann@Example.com").await;
    let session = client.get(&server, "/api/session").await.json();
    assert_eq!(session["signedIn"], true);
    assert_eq!(session["user"]["email"], "ann@example.com");
    assert_eq!(session["server"]["registration"], "open");

    let accounts = client.call(&server, "list_accounts", json!({})).await;
    assert_eq!(accounts.status, StatusCode::OK);
    assert_eq!(accounts.json(), json!({ "ok": [] }));

    // The cookie is HttpOnly, Secure, SameSite=Strict.
    let (_, answer) = login(&server, "ann@example.com", PASSWORD).await;
    let set = answer.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(set.starts_with("__Host-mocky_session="));
    for part in ["HttpOnly", "Secure", "SameSite=Strict", "Path=/"] {
        assert!(set.contains(part), "{set}");
    }

    let out = client.post(&server, "/api/auth/logout", json!({})).await;
    assert_eq!(out.status, StatusCode::OK);
    assert!(out.session_cookie().is_some_and(|c| c.is_empty()));
    let after = client.call(&server, "list_accounts", json!({})).await;
    assert_eq!(after.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        client.get(&server, "/api/session").await.json()["signedIn"],
        false
    );

    let (_, wrong) = login(&server, "ann@example.com", "not the password").await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    let (_, unknown) = login(&server, "nobody@example.com", PASSWORD).await;
    assert_eq!(unknown.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        wrong.json()["error"]["message"],
        unknown.json()["error"]["message"]
    );

    let (again, ok) = login(&server, "ANN@example.com", PASSWORD).await;
    assert_eq!(ok.status, StatusCode::OK);
    assert_eq!(
        again.call(&server, "list_accounts", json!({})).await.status,
        StatusCode::OK
    );

    // A second registration with the same address is refused.
    let mut other = Client::new();
    let dup = other
        .post(
            &server,
            "/api/auth/register",
            json!({ "email": "ann@example.com", "password": PASSWORD }),
        )
        .await;
    other.absorb(&dup);
    assert_eq!(dup.status, StatusCode::CONFLICT);
    assert!(other.cookie.is_none());

    // Weak passwords are refused.
    let weak = Client::new()
        .post(
            &server,
            "/api/auth/register",
            json!({ "email": "bob@example.com", "password": "short" }),
        )
        .await;
    assert_eq!(weak.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn changes_need_the_csrf_token_and_this_sites_origin() {
    let server = start("csrf", |_| {});
    let client = register(&server, "ann@example.com").await;

    let mut no_token = client.clone();
    no_token.csrf = None;
    assert_eq!(
        no_token
            .call(&server, "list_accounts", json!({}))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let mut wrong_token = client.clone();
    wrong_token.csrf = Some("not-the-token".into());
    assert_eq!(
        wrong_token
            .call(&server, "list_accounts", json!({}))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    // Another site's page, even with the right cookie and token.
    let mut elsewhere = client.clone();
    elsewhere.origin = Some("https://evil.example".into());
    assert_eq!(
        elsewhere
            .call(&server, "list_accounts", json!({}))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let login_from_elsewhere = elsewhere
        .post(
            &server,
            "/api/auth/login",
            json!({ "email": "ann@example.com", "password": PASSWORD }),
        )
        .await;
    assert_eq!(login_from_elsewhere.status, StatusCode::FORBIDDEN);
    // Commands take JSON only (a form post can't send it cross-site).
    let form = raw(
        &server,
        Request::builder()
            .method(Method::POST)
            .uri("/api/call/list_accounts")
            .header(
                header::COOKIE,
                format!("{}={}", common::COOKIE, client.cookie.clone().unwrap()),
            )
            .header("x-csrf-token", client.csrf.clone().unwrap())
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("a=b"))
            .unwrap(),
    )
    .await;
    assert_eq!(form.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    // GETs need no token.
    assert_eq!(
        no_token.get(&server, "/api/session").await.json()["signedIn"],
        true
    );
    assert_eq!(
        client
            .call(&server, "list_accounts", json!({}))
            .await
            .status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn sessions_end_at_their_lifetime_and_when_idle() {
    let lifetime = start("lifetime", |c| c.session_secs = 1);
    let client = register(&lifetime, "ann@example.com").await;
    assert_eq!(
        client
            .call(&lifetime, "list_accounts", json!({}))
            .await
            .status,
        StatusCode::OK
    );
    tokio::time::sleep(Duration::from_millis(2100)).await;
    assert_eq!(
        client
            .call(&lifetime, "list_accounts", json!({}))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );

    let idle = start("idle", |c| c.idle_secs = 1);
    let client = register(&idle, "ann@example.com").await;
    tokio::time::sleep(Duration::from_millis(2100)).await;
    let answer = client.call(&idle, "list_accounts", json!({})).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.json()["error"]["kind"], "auth");
}

#[tokio::test]
async fn failed_sign_ins_lock_the_account_and_then_the_address() {
    let server = start("limits", |_| {});
    register(&server, "ann@example.com").await;
    for _ in 0..6 {
        let (_, answer) = login(&server, "ann@example.com", "wrong password!").await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    }
    // Locked now, even with the right password.
    let (_, locked) = login(&server, "ann@example.com", PASSWORD).await;
    assert_eq!(locked.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(locked.headers.contains_key(header::RETRY_AFTER));

    // Many accounts tried from one address: the address is locked too.
    let mut seen_lock = None;
    for n in 0..30 {
        let (_, answer) = login(&server, &format!("guess{n}@example.com"), "wrong password!").await;
        if answer.status == StatusCode::TOO_MANY_REQUESTS {
            seen_lock = Some(n);
            break;
        }
    }
    let at = seen_lock.expect("the address was never locked");
    assert!(at >= 10, "locked after only {at} tries");
}

#[tokio::test]
async fn totp_enrolment_and_the_second_step() {
    let server = start("totp", |_| {});
    let client = register(&server, "ann@example.com").await;
    let enrol = client
        .post(&server, "/api/auth/totp/enrol", json!({}))
        .await;
    assert_eq!(enrol.status, StatusCode::OK);
    let enrol = enrol.json();
    assert!(
        enrol["otpauthUri"]
            .as_str()
            .unwrap()
            .starts_with("otpauth://totp/")
    );
    assert!(
        enrol["qrCode"]
            .as_str()
            .unwrap()
            .starts_with("data:image/svg+xml;base64,")
    );
    let secret = common::base32_decode(enrol["secret"].as_str().unwrap());
    let now = mocky_mail_server::now();
    let code = |step: u64| {
        format!(
            "{:06}",
            mocky_mail_server::totp::code_for_step(&secret, step)
        )
    };

    let bad = client
        .post(
            &server,
            "/api/auth/totp/confirm",
            json!({ "password": PASSWORD, "code": "000000" }),
        )
        .await;
    if code(now / 30) != "000000" {
        assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    }
    // Turning it on needs the password too.
    let no_password = client
        .post(
            &server,
            "/api/auth/totp/confirm",
            json!({ "password": "not the password", "code": code(now / 30) }),
        )
        .await;
    assert_eq!(no_password.status, StatusCode::FORBIDDEN);
    let missing = client
        .post(
            &server,
            "/api/auth/totp/confirm",
            json!({ "code": code(now / 30) }),
        )
        .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    let confirmed = client
        .post(
            &server,
            "/api/auth/totp/confirm",
            json!({ "password": PASSWORD, "code": code(now / 30) }),
        )
        .await;
    assert_eq!(confirmed.status, StatusCode::OK, "{:?}", confirmed.json());
    let recovery: Vec<String> =
        serde_json::from_value(confirmed.json()["recoveryCodes"].clone()).unwrap();
    assert_eq!(recovery.len(), 10);
    assert_eq!(
        client.get(&server, "/api/session").await.json()["user"]["totpEnabled"],
        true
    );

    // Signing in now stops half way.
    let (half, answer) = login(&server, "ann@example.com", PASSWORD).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.json()["totpRequired"], true);
    assert_eq!(answer.json()["signedIn"], false);
    assert_eq!(
        half.call(&server, "list_accounts", json!({})).await.status,
        StatusCode::UNAUTHORIZED
    );
    let wrong = half
        .post(&server, "/api/auth/totp", json!({ "code": "12345" }))
        .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    // The code just used to confirm can't be used again.
    let replay = half
        .post(&server, "/api/auth/totp", json!({ "code": code(now / 30) }))
        .await;
    assert_eq!(replay.status, StatusCode::UNAUTHORIZED);
    let mut full = half.clone();
    let done = half
        .post(
            &server,
            "/api/auth/totp",
            json!({ "code": code(now / 30 + 1) }),
        )
        .await;
    assert_eq!(done.status, StatusCode::OK, "{:?}", done.json());
    full.absorb(&done);
    assert_ne!(
        full.cookie, half.cookie,
        "a new session id after the second step"
    );
    assert_eq!(
        full.call(&server, "list_accounts", json!({})).await.status,
        StatusCode::OK
    );
    assert_eq!(
        half.call(&server, "list_accounts", json!({})).await.status,
        StatusCode::UNAUTHORIZED
    );

    // A recovery code works once.
    for (n, expected) in [(0, StatusCode::OK), (1, StatusCode::UNAUTHORIZED)] {
        let (half, _) = login(&server, "ann@example.com", PASSWORD).await;
        let _ = n;
        let answer = half
            .post(
                &server,
                "/api/auth/totp",
                json!({ "code": recovery[0].to_uppercase() }),
            )
            .await;
        assert_eq!(answer.status, expected);
    }

    // Someone with the password but not the code signs in again and
    // again: their half sign-ins push out only each other (five at most),
    // never the owner's.
    let mut halves = Vec::new();
    for _ in 0..12 {
        let (half, answer) = login(&server, "ann@example.com", PASSWORD).await;
        assert_eq!(answer.json()["totpRequired"], true);
        halves.push(half);
    }
    assert_eq!(
        full.call(&server, "list_accounts", json!({})).await.status,
        StatusCode::OK
    );
    assert_eq!(
        client.get(&server, "/api/session").await.json()["signedIn"],
        true
    );
    let waiting = |half: &Client| {
        let half = half.clone();
        let server = &server;
        async move { half.get(server, "/api/session").await.json()["totpRequired"] == true }
    };
    assert!(!waiting(&halves[0]).await, "the oldest half sign-in stayed");
    for half in &halves[7..] {
        assert!(waiting(half).await);
    }

    // Turning it off needs the password and a code.
    let off = full
        .post(
            &server,
            "/api/auth/totp/disable",
            json!({ "password": "wrong password!", "code": recovery[1] }),
        )
        .await;
    assert_eq!(off.status, StatusCode::FORBIDDEN);
    let off = full
        .post(
            &server,
            "/api/auth/totp/disable",
            json!({ "password": PASSWORD, "code": recovery[1] }),
        )
        .await;
    assert_eq!(off.status, StatusCode::OK);
    let (_, plain) = login(&server, "ann@example.com", PASSWORD).await;
    assert_eq!(plain.json()["signedIn"], true);
}

#[tokio::test]
async fn changing_the_password_ends_other_sessions() {
    let server = start("password", |_| {});
    let mut first = register(&server, "ann@example.com").await;
    let (second, _) = login(&server, "ann@example.com", PASSWORD).await;
    let wrong = first
        .post(
            &server,
            "/api/auth/password",
            json!({ "current": "not it at all", "next": "a new long password" }),
        )
        .await;
    assert_eq!(wrong.status, StatusCode::FORBIDDEN);
    let changed = first
        .post(
            &server,
            "/api/auth/password",
            json!({ "current": PASSWORD, "next": "a new long password" }),
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK);
    let old_cookie = first.cookie.clone();
    first.absorb(&changed);
    assert_ne!(first.cookie, old_cookie);
    assert_eq!(
        first.call(&server, "list_accounts", json!({})).await.status,
        StatusCode::OK
    );
    assert_eq!(
        second
            .call(&server, "list_accounts", json!({}))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    let (_, old) = login(&server, "ann@example.com", PASSWORD).await;
    assert_eq!(old.status, StatusCode::UNAUTHORIZED);
    let (_, new) = login(&server, "ann@example.com", "a new long password").await;
    assert_eq!(new.status, StatusCode::OK);
}

#[tokio::test]
async fn registration_can_be_closed_or_by_invitation() {
    let closed = start("closed", |c| c.registration = Registration::Closed);
    let answer = Client::new()
        .post(
            &closed,
            "/api/auth/register",
            json!({ "email": "ann@example.com", "password": PASSWORD }),
        )
        .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);

    let invite = start("invite", |c| c.registration = Registration::Invite);
    let register_with = |code: Option<String>, email: &'static str| {
        let invite = &invite;
        async move {
            Client::new()
                .post(
                    invite,
                    "/api/auth/register",
                    json!({ "email": email, "password": PASSWORD, "invite": code }),
                )
                .await
                .status
        }
    };
    assert_eq!(
        register_with(None, "ann@example.com").await,
        StatusCode::FORBIDDEN
    );
    let link = invite.server.invite("Ann@example.com", 7).unwrap();
    let url = url::Url::parse(&link).unwrap();
    // In the fragment, never sent to the server.
    assert_eq!(url.query(), None);
    let code = url::form_urlencoded::parse(url.fragment().unwrap().as_bytes())
        .find(|(k, _)| k == "invite")
        .map(|(_, v)| v.into_owned())
        .unwrap();
    assert!(link.starts_with("https://mail.example.test/#invite="));
    assert_eq!(
        register_with(Some(code.clone()), "bob@example.com").await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        register_with(Some(code.clone()), "ann@example.com").await,
        StatusCode::OK
    );
    assert_eq!(
        register_with(Some(code), "ann@example.com").await,
        StatusCode::FORBIDDEN
    );

    let full = start("full", |c| c.max_users = 1);
    register(&full, "ann@example.com").await;
    let answer = Client::new()
        .post(
            &full,
            "/api/auth/register",
            json!({ "email": "bob@example.com", "password": PASSWORD }),
        )
        .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn only_allowed_commands_run() {
    let server = start("allowlist", |_| {});
    let client = register(&server, "ann@example.com").await;
    for name in [
        "open_external",
        "install_update",
        "get_automation_info",
        "read_message_file",
        "open_message_window",
        "launch_rockets",
    ] {
        let answer = client.call(&server, name, json!({})).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{name}");
        assert_eq!(answer.json()["error"]["kind"], "invalid", "{name}");
    }
    // Bad arguments are the command's own `invalid`.
    let answer = client.call(&server, "get_contact", json!({})).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    let answer = client.call(&server, "get_contact", json!([1, 2])).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    // Settings say the browser has no tray or start at login.
    let settings = client.call(&server, "get_settings", json!({})).await.json();
    assert_eq!(settings["ok"]["device"]["tray"], false);
    assert_eq!(settings["ok"]["device"]["startAtLogin"], false);
}

fn contact(name: &str) -> Value {
    json!({
        "contact": {
            "id": null,
            "accountId": null,
            "name": name,
            "emails": [format!("{}@example.com", name.to_lowercase())],
            "phones": [],
            "organization": "",
            "title": "",
            "notes": ""
        }
    })
}

#[tokio::test]
async fn users_cannot_reach_each_others_mail_or_downloads() {
    let server = start("isolation", |_| {});
    let ann = register(&server, "ann@example.com").await;
    let bob = register(&server, "bob@example.com").await;
    let saved = ann.call(&server, "save_contact", contact("Carol")).await;
    assert_eq!(saved.status, StatusCode::OK, "{:?}", saved.json());
    let contact_id = saved.json()["ok"]["id"].as_str().unwrap().to_owned();

    let ann_list = ann
        .call(&server, "list_contacts", json!({ "query": "" }))
        .await
        .json();
    assert_eq!(ann_list["ok"].as_array().unwrap().len(), 1);
    let bob_list = bob
        .call(&server, "list_contacts", json!({ "query": "" }))
        .await
        .json();
    assert_eq!(bob_list["ok"], json!([]));
    let bob_get = bob
        .call(&server, "get_contact", json!({ "id": contact_id }))
        .await;
    assert_eq!(bob_get.status, StatusCode::NOT_FOUND);

    // Each user's mail is in a folder of its own.
    let ann_id = ann.get(&server, "/api/session").await.json()["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let bob_id = bob.get(&server, "/api/session").await.json()["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(ann_id, bob_id);
    assert!(
        server
            .dir
            .join("users")
            .join(&ann_id)
            .join("mail")
            .join("mail.db")
            .is_file()
    );
    assert!(
        server
            .dir
            .join("users")
            .join(&bob_id)
            .join("mail")
            .join("mail.db")
            .is_file()
    );

    // A save is a one-time download for its own user only.
    let export = ann
        .call(&server, "export_contacts", json!({ "accountId": null }))
        .await;
    assert_eq!(export.status, StatusCode::OK, "{:?}", export.json());
    let export = export.json();
    assert_eq!(export["ok"], "Contacts.vcf");
    let token = export["downloads"][0]["token"].as_str().unwrap().to_owned();
    assert_eq!(export["downloads"][0]["fileName"], "Contacts.vcf");
    let path = format!("/api/download/{token}");
    assert_eq!(bob.get(&server, &path).await.status, StatusCode::NOT_FOUND);
    let got = ann.get(&server, &path).await;
    assert_eq!(got.status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&got.body).contains("Carol"));
    let disposition = got.headers[header::CONTENT_DISPOSITION].to_str().unwrap();
    assert!(disposition.starts_with("attachment;"));
    assert_eq!(got.headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(
        got.headers[header::CONTENT_TYPE],
        "application/octet-stream"
    );
    assert_eq!(ann.get(&server, &path).await.status, StatusCode::NOT_FOUND);
    // Signed out, nothing.
    assert_eq!(
        Client::new().get(&server, &path).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn uploads_feed_the_next_picker_once() {
    let server = start("uploads", |c| c.max_upload_bytes = 1024);
    let ann = register(&server, "ann@example.com").await;
    let bob = register(&server, "bob@example.com").await;

    let uploaded = ann.upload(&server, &[("notes.txt", b"hello there")]).await;
    assert_eq!(uploaded.status, StatusCode::OK, "{:?}", uploaded.json());
    assert_eq!(uploaded.json()["uploads"][0]["fileName"], "notes.txt");
    assert_eq!(uploaded.json()["uploads"][0]["size"], 11);

    // Bob's picker doesn't see Ann's upload.
    let bobs = bob.call(&server, "pick_attachments", json!({})).await;
    assert_eq!(bobs.json(), json!({ "ok": [] }));

    let picked = ann
        .call(&server, "pick_attachments", json!({}))
        .await
        .json();
    let files = picked["ok"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["fileName"], "notes.txt");
    let ann_id = ann.get(&server, "/api/session").await.json()["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = std::path::PathBuf::from(files[0]["path"].as_str().unwrap());
    assert!(path.starts_with(server.dir.join("users").join(&ann_id).join("uploads")));
    // Used up.
    let again = ann.call(&server, "pick_attachments", json!({})).await;
    assert_eq!(again.json(), json!({ "ok": [] }));

    // The wrong kind of file for an import.
    ann.upload(&server, &[("notes.txt", b"BEGIN")]).await;
    let import = ann
        .call(
            &server,
            "import_contacts_file",
            json!({ "accountId": null }),
        )
        .await;
    assert_eq!(import.status, StatusCode::BAD_REQUEST);
    assert!(
        import.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains(".vcf")
    );

    // A contact card imports.
    ann.upload(
        &server,
        &[(
            "people.vcf",
            b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Dan Example\r\nEMAIL:dan@example.com\r\nEND:VCARD\r\n",
        )],
    )
    .await;
    let import = ann
        .call(
            &server,
            "import_contacts_file",
            json!({ "accountId": null }),
        )
        .await;
    assert_eq!(import.status, StatusCode::OK, "{:?}", import.json());
    let list = ann
        .call(&server, "list_contacts", json!({ "query": "" }))
        .await
        .json();
    assert_eq!(list["ok"].as_array().unwrap().len(), 1);

    // Too large, and no CSRF token.
    let big = vec![b'x'; 2048];
    let too_big = ann.upload(&server, &[("big.bin", &big)]).await;
    assert_eq!(too_big.status, StatusCode::PAYLOAD_TOO_LARGE);
    let mut no_token = ann.clone();
    no_token.csrf = None;
    assert_eq!(
        no_token.upload(&server, &[("a.txt", b"a")]).await.status,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn the_event_socket_checks_the_origin_and_the_session() {
    let server = start("socket-auth", |_| {});
    let ann = register(&server, "ann@example.com").await;
    let upgrade = |origin: Option<&str>, cookie: Option<String>| {
        let mut request = Request::builder()
            .method(Method::GET)
            .uri("/api/events")
            .header(header::CONNECTION, "upgrade")
            .header(header::UPGRADE, "websocket")
            .header(header::SEC_WEBSOCKET_VERSION, "13")
            .header(header::SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==");
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, format!("{}={cookie}", common::COOKIE));
        }
        request.body(Body::empty()).unwrap()
    };
    let cookie = ann.cookie.clone();
    assert_eq!(
        raw(&server, upgrade(None, cookie.clone())).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        raw(
            &server,
            upgrade(Some("https://evil.example"), cookie.clone())
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        raw(&server, upgrade(Some(ORIGIN), None)).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        raw(&server, upgrade(Some(ORIGIN), Some("forged".into())))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    // Past the checks: only the in-process test can't upgrade the connection.
    let through = raw(&server, upgrade(Some(ORIGIN), cookie)).await.status;
    assert!(
        through != StatusCode::FORBIDDEN && through != StatusCode::UNAUTHORIZED,
        "{through}"
    );
}

async fn socket(
    address: std::net::SocketAddr,
    cookie: &str,
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    let mut request = format!("ws://{address}/api/events")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert(header::ORIGIN, ORIGIN.parse().unwrap());
    request.headers_mut().insert(
        header::COOKIE,
        format!("{}={cookie}", common::COOKIE).parse().unwrap(),
    );
    tokio_tungstenite::connect_async(request).await.unwrap().0
}

#[tokio::test]
async fn each_user_hears_only_their_own_events() {
    let server: TestServer = start("events", |_| {});
    let ann = register(&server, "ann@example.com").await;
    let bob = register(&server, "bob@example.com").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = server
        .router
        .clone()
        .into_make_service_with_connect_info::<std::net::SocketAddr>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let mut ann_socket = socket(address, ann.cookie.as_deref().unwrap()).await;
    let mut bob_socket = socket(address, bob.cookie.as_deref().unwrap()).await;
    // Let both subscriptions settle.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let ann_id = ann.get(&server, "/api/session").await.json()["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let runtime = server.server.users.running(&ann_id).unwrap();
    runtime
        .ctx
        .emit("mail://tasks-changed", json!({ "for": "ann" }))
        .unwrap();

    let message = tokio::time::timeout(Duration::from_secs(5), ann_socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let event: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
    assert_eq!(
        event,
        json!({ "event": "mail://tasks-changed", "payload": { "for": "ann" } })
    );
    let nothing = tokio::time::timeout(Duration::from_millis(500), bob_socket.next()).await;
    assert!(nothing.is_err(), "Bob heard Ann's event: {nothing:?}");
    let _ = ann_socket.close(None).await;
    let _ = bob_socket
        .send(tokio_tungstenite::tungstenite::Message::Close(None))
        .await;
}

#[tokio::test]
async fn pages_carry_the_security_headers_and_the_app_falls_back_to_index() {
    let server = start("static", |_| {});
    let web = server.dir.join("web");
    std::fs::create_dir_all(web.join("assets")).unwrap();
    std::fs::write(
        web.join("index.html"),
        "<!doctype html><title>Mocky Mail</title>",
    )
    .unwrap();
    std::fs::write(web.join("assets").join("app-1234.js"), "console.log(1)").unwrap();
    let client = Client::new();

    let index = client.get(&server, "/").await;
    assert_eq!(index.status, StatusCode::OK);
    let csp = index.headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    for part in [
        "default-src 'self'",
        "script-src 'self'",
        "frame-src 'self'",
        "object-src 'none'",
        "base-uri 'none'",
        "form-action 'none'",
        "frame-ancestors 'self'",
        "connect-src 'self' wss://mail.example.test",
    ] {
        assert!(csp.contains(part), "{csp}");
    }
    assert_eq!(index.headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(index.headers[header::REFERRER_POLICY], "no-referrer");
    assert!(index.headers.contains_key("permissions-policy"));
    assert!(
        index
            .headers
            .contains_key(header::STRICT_TRANSPORT_SECURITY)
    );
    assert_eq!(index.headers[header::CACHE_CONTROL], "no-cache");

    let deep = client.get(&server, "/some/page?message=1").await;
    assert_eq!(deep.status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&deep.body).contains("Mocky Mail"));
    let asset = client.get(&server, "/assets/app-1234.js").await;
    assert_eq!(
        asset.headers[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable"
    );

    let api = client.get(&server, "/api/nothing-here").await;
    assert_eq!(api.status, StatusCode::NOT_FOUND);
    assert_eq!(api.json()["error"]["kind"], "not_found");
    assert_eq!(api.headers[header::CACHE_CONTROL], "no-store");
    let health = client.get(&server, "/healthz").await;
    assert_eq!(health.status, StatusCode::OK);
    assert_eq!(health.body, b"ok");
}

#[tokio::test]
async fn a_different_master_key_opens_no_ones_mail() {
    let dir = common::temp_dir("master-key");
    let first = common::start_in(dir.clone(), common::config(&dir));
    let ann = register(&first, "ann@example.com").await;
    assert_eq!(
        ann.call(&first, "list_accounts", json!({})).await.status,
        StatusCode::OK
    );
    first.server.users.stop_all();
    let users_db = dir.join("server.db");
    assert!(users_db.is_file());
    // The same data, another key: signing in works, the mail doesn't open.
    let mut config = common::config(&dir);
    config.master_key = mocky_mail_server::crypto::MasterKey::repeated(10);
    let second = common::start_in(common::temp_dir("master-key-unused"), config);
    let (client, answer) = login(&second, "ann@example.com", PASSWORD).await;
    assert_eq!(answer.status, StatusCode::OK);
    let call = client.call(&second, "list_accounts", json!({})).await;
    assert_eq!(call.status, StatusCode::INTERNAL_SERVER_ERROR);
    std::mem::forget(first);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn mail_servers_on_the_servers_own_network_are_refused() {
    let server = start("ssrf", |_| {});
    let client = register(&server, "ann@example.com").await;
    // Something on the server's own network, listening.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    for host in [
        "127.0.0.1",
        "localhost",
        "169.254.169.254",
        "::ffff:127.0.0.1",
    ] {
        let endpoint = json!({ "host": host, "port": port, "security": "tls" });
        let answer = client
            .call(
                &server,
                "add_account",
                json!({ "input": {
                    "email": "me@example.com",
                    "displayName": "Me",
                    "password": "secret",
                    "imap": endpoint,
                    "smtp": endpoint,
                } }),
            )
            .await;
        assert_eq!(
            answer.status,
            StatusCode::BAD_GATEWAY,
            "{host}: {:?}",
            answer.json()
        );
        // One message, without the port, the address or why.
        assert_eq!(answer.json()["error"]["kind"], "connect", "{host}");
        assert_eq!(
            answer.json()["error"]["message"],
            "Couldn't connect to that server.",
            "{host}"
        );
    }
    let accepted = tokio::time::timeout(Duration::from_millis(300), listener.accept()).await;
    assert!(accepted.is_err(), "the server connected to its own network");
    let listed = client
        .call(&server, "list_accounts", json!({}))
        .await
        .json();
    assert_eq!(listed["ok"], json!([]));
}

#[tokio::test]
async fn wrong_passwords_sent_at_once_are_not_all_checked() {
    let server = std::sync::Arc::new(start("race", |_| {}));
    register(&server, "ann@example.com").await;
    let tries: Vec<_> = (0..30)
        .map(|_| {
            let server = std::sync::Arc::clone(&server);
            tokio::spawn(async move {
                login(&server, "ann@example.com", "wrong password!")
                    .await
                    .1
                    .status
            })
        })
        .collect();
    let mut checked = 0;
    let mut turned_away = 0;
    for status in futures::future::join_all(tries).await {
        match status.unwrap() {
            StatusCode::UNAUTHORIZED => checked += 1,
            StatusCode::TOO_MANY_REQUESTS => turned_away += 1,
            other => panic!("{other}"),
        }
    }
    // The five free tries and the one that locks, however many came at once.
    assert!(checked <= 6, "{checked} wrong passwords were checked");
    assert_eq!(checked + turned_away, 30);
    let (_, locked) = login(&server, "ann@example.com", PASSWORD).await;
    assert_eq!(locked.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn sign_ins_are_turned_away_when_hashing_is_busy() {
    let server = start("busy", |_| {});
    register(&server, "ann@example.com").await;
    // Every turn at hashing taken (as by a flood of sign-ins).
    let all = server
        .server
        .hashing
        .acquire_many(u32::try_from(mocky_mail_server::hashing_permits()).unwrap())
        .await
        .unwrap();
    let (_, busy) = login(&server, "ann@example.com", PASSWORD).await;
    assert_eq!(busy.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        busy.json()["error"]["message"],
        "Too many sign-in attempts, try again shortly."
    );
    drop(all);
    // Not counted as a failure: the right password works straight after.
    let (_, fine) = login(&server, "ann@example.com", PASSWORD).await;
    assert_eq!(fine.status, StatusCode::OK);
}

#[tokio::test]
async fn each_user_has_limits_on_sessions_sockets_accounts_and_space() {
    let server = start("quotas", |c| {
        c.max_sessions_per_user = 3;
        c.max_sockets_per_user = 1;
        c.max_accounts_per_user = 0;
    });
    let first = register(&server, "ann@example.com").await;
    let mut later = Vec::new();
    for _ in 0..3 {
        let (client, answer) = login(&server, "ann@example.com", PASSWORD).await;
        assert_eq!(answer.status, StatusCode::OK);
        later.push(client);
    }
    // Three sign-ins at most: the oldest ended.
    assert_eq!(
        first.get(&server, "/api/session").await.json()["signedIn"],
        false
    );
    for client in &later {
        assert_eq!(
            client.get(&server, "/api/session").await.json()["signedIn"],
            true
        );
    }
    let ann = later.pop().unwrap();

    // No more mail accounts than allowed.
    let refused = ann
        .call(
            &server,
            "add_account",
            json!({ "input": {
                "email": "me@example.com",
                "displayName": "Me",
                "password": "secret",
                "imap": { "host": "imap.example.com", "port": 993, "security": "tls" },
                "smtp": { "host": "smtp.example.com", "port": 465, "security": "tls" },
            } }),
        )
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert!(
        refused.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("up to 0 mail accounts")
    );

    // One event socket at a time.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = server
        .router
        .clone()
        .into_make_service_with_connect_info::<std::net::SocketAddr>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let open = socket(address, ann.cookie.as_deref().unwrap()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut second = {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
        format!("ws://{address}/api/events")
            .into_client_request()
            .unwrap()
    };
    second
        .headers_mut()
        .insert(header::ORIGIN, ORIGIN.parse().unwrap());
    second.headers_mut().insert(
        header::COOKIE,
        format!("{}={}", common::COOKIE, ann.cookie.as_deref().unwrap())
            .parse()
            .unwrap(),
    );
    match tokio_tungstenite::connect_async(second).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        }
        other => panic!("a second socket opened: {other:?}"),
    }
    drop(open);
}

#[tokio::test]
async fn uploads_stop_at_the_users_quota_and_the_servers_limit() {
    let full = start("quota-full", |c| c.user_quota_bytes = 1);
    let ann = register(&full, "ann@example.com").await;
    let answer = ann.upload(&full, &[("a.txt", b"hello")]).await;
    assert_eq!(answer.status, StatusCode::INSUFFICIENT_STORAGE);
    assert!(
        answer.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("space on this server is full")
    );

    let busy = start("quota-busy", |c| c.max_upload_bytes_in_flight = 10);
    let bob = register(&busy, "bob@example.com").await;
    let answer = bob.upload(&busy, &[("big.bin", &[7u8; 100])]).await;
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    // Nothing is kept, and the limit is free again.
    assert_eq!(busy.server.uploads.in_flight(), 0);
    let small = bob.upload(&busy, &[("small.txt", b"ok")]).await;
    assert_eq!(small.status, StatusCode::OK);
}

#[tokio::test]
async fn no_more_users_run_than_allowed() {
    let server = start("running", |c| c.max_running_users = 1);
    let ann = register(&server, "ann@example.com").await;
    let bob = register(&server, "bob@example.com").await;
    // Ann was busy a moment ago, so Bob's mail can't start yet.
    let answer = bob.call(&server, "list_accounts", json!({})).await;
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer.json()["error"]["kind"], "busy");
    assert!(answer.headers.contains_key(header::RETRY_AFTER));
    let answer = ann.call(&server, "list_accounts", json!({})).await;
    assert_eq!(answer.status, StatusCode::OK);
}

#[tokio::test]
async fn registrations_at_once_stop_at_the_user_limit() {
    let server = std::sync::Arc::new(start("full-up", |c| c.max_users = 2));
    let tries: Vec<_> = (0..5)
        .map(|n| {
            let server = std::sync::Arc::clone(&server);
            tokio::spawn(async move {
                Client::new()
                    .post(
                        &server,
                        "/api/auth/register",
                        json!({ "email": format!("user{n}@example.com"), "password": PASSWORD }),
                    )
                    .await
                    .status
            })
        })
        .collect();
    let mut made = 0;
    for status in futures::future::join_all(tries).await {
        if status.unwrap() == StatusCode::OK {
            made += 1;
        }
    }
    assert_eq!(made, 2);
    assert_eq!(server.server.db.count_users().unwrap(), 2);
}
