//! Google sign-in through the browser version: the window the interface
//! opens is sent to the provider only for the session whose command
//! started the sign-in, and the provider's answer goes back to that
//! command. (Its own test binary: OAuth clients are registered once per
//! process.)
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    missing_docs
)]

mod common;

use std::time::Duration;

use axum::http::{StatusCode, header};
use common::{register, start};
use mocky_mail_server::config::OAuthClient;
use serde_json::json;

#[tokio::test]
async fn a_sign_in_belongs_to_the_session_that_started_it() {
    let server = start("oauth", |c| {
        c.google = Some(OAuthClient {
            client_id: "web-client.apps.example".into(),
            client_secret: Some("web-secret".into()),
        });
    });
    let ann = register(&server, "ann@example.com").await;
    let bob = register(&server, "bob@example.com").await;
    assert_eq!(
        ann.get(&server, "/api/session").await.json()["server"]["google"],
        true
    );

    // Bob's window finds nothing to sign in to.
    let nothing = bob.get(&server, "/oauth/start").await;
    assert_eq!(nothing.status, StatusCode::NOT_FOUND);

    let server = std::sync::Arc::new(server);
    let command = {
        let (server, ann) = (std::sync::Arc::clone(&server), ann.clone());
        tokio::spawn(async move {
            ann.call(
                &server,
                "add_oauth_account",
                json!({ "input": { "provider": "google", "email": "", "displayName": "" } }),
            )
            .await
        })
    };

    // Ann's window is sent to Google, with PKCE and the server's own
    // callback address.
    let window = ann.get(&server, "/oauth/start").await;
    assert_eq!(
        window.status,
        StatusCode::SEE_OTHER,
        "{}",
        String::from_utf8_lossy(&window.body)
    );
    let location = window.headers[header::LOCATION]
        .to_str()
        .unwrap()
        .to_owned();
    let url = url::Url::parse(&location).unwrap();
    assert_eq!(url.host_str(), Some("accounts.google.com"));
    let param = |name: &str| {
        url.query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
    };
    assert_eq!(
        param("redirect_uri").as_deref(),
        Some("https://mail.example.test/oauth/callback")
    );
    assert_eq!(
        param("client_id").as_deref(),
        Some("web-client.apps.example")
    );
    assert_eq!(param("code_challenge_method").as_deref(), Some("S256"));
    let state = param("state").unwrap();
    assert!(state.len() >= 43);

    // Once only: Bob (or a second window) gets nothing.
    assert_eq!(
        bob.get(&server, "/oauth/start").await.status,
        StatusCode::NOT_FOUND
    );

    // A made-up state is turned away; the real one ends the command.
    let forged = common::Client::default()
        .get(&server, "/oauth/callback?state=made-up&code=abc")
        .await;
    assert_eq!(forged.status, StatusCode::BAD_REQUEST);
    let back = common::Client::default()
        .get(
            &server,
            &format!("/oauth/callback?state={state}&error=access_denied"),
        )
        .await;
    assert_eq!(back.status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&back.body).contains("/oauth/done.js"));

    let answer = tokio::time::timeout(Duration::from_secs(10), command)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(answer.json()["error"]["kind"], "auth");
    assert_eq!(answer.json()["error"]["message"], "Sign-in was declined");

    // The same answer again finds no sign-in.
    let replay = common::Client::default()
        .get(
            &server,
            &format!("/oauth/callback?state={state}&error=access_denied"),
        )
        .await;
    assert_eq!(replay.status, StatusCode::BAD_REQUEST);
}
