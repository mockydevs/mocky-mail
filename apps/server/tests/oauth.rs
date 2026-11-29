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
    clippy::too_many_lines,
    missing_docs
)]

mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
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

    // The window got a cookie of its own for this sign-in.
    let set_cookie: Vec<&str> = window
        .headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    let sign_in_cookie = set_cookie
        .iter()
        .find(|c| c.starts_with("__Host-mocky_oauth="))
        .expect("a sign-in cookie");
    for attribute in [
        "Path=/",
        "Secure",
        "HttpOnly",
        "SameSite=Lax",
        "Max-Age=300",
    ] {
        assert!(sign_in_cookie.contains(attribute), "{sign_in_cookie}");
    }
    let browser = sign_in_cookie
        .split(';')
        .next()
        .and_then(|pair| pair.split_once('='))
        .map(|(_, v)| v.to_owned())
        .unwrap();
    assert!(browser.len() >= 43);

    let callback = |cookies: String, query: String| {
        let server = std::sync::Arc::clone(&server);
        async move {
            let mut request = Request::builder()
                .method(Method::GET)
                .uri(format!("/oauth/callback?{query}"));
            if !cookies.is_empty() {
                request = request.header(header::COOKIE, cookies);
            }
            common::raw(&server, request.body(Body::empty()).unwrap()).await
        }
    };
    let denied = format!("state={state}&error=access_denied");

    // A made-up state is turned away.
    let forged = callback(
        format!("__Host-mocky_oauth={browser}"),
        "state=made-up&code=abc".into(),
    )
    .await;
    assert_eq!(forged.status, StatusCode::BAD_REQUEST);
    // The right state from a browser without the cookie (someone else got
    // Ann's link), with a made-up one, or carrying another session: refused,
    // and nothing reaches Ann's command.
    for cookies in [
        String::new(),
        "__Host-mocky_oauth=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned(),
        format!(
            "__Host-mocky_oauth={browser}; __Host-mocky_session={}",
            bob.cookie.clone().unwrap()
        ),
    ] {
        let refused = callback(cookies.clone(), denied.clone()).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{cookies}");
        assert!(!String::from_utf8_lossy(&refused.body).contains("/oauth/done.js"));
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !command.is_finished(),
        "a refused callback finished the sign-in"
    );

    // Ann's own window comes back: the command ends, the cookie is cleared.
    let back = callback(
        format!(
            "__Host-mocky_oauth={browser}; __Host-mocky_session={}",
            ann.cookie.clone().unwrap()
        ),
        denied.clone(),
    )
    .await;
    assert_eq!(back.status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&back.body).contains("/oauth/done.js"));
    let cleared = back.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(cleared.starts_with("__Host-mocky_oauth=;") && cleared.contains("Max-Age=0"));

    let answer = tokio::time::timeout(Duration::from_secs(10), command)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(answer.json()["error"]["kind"], "auth");
    assert_eq!(answer.json()["error"]["message"], "Sign-in was declined");

    // The same answer again finds no sign-in.
    let replay = callback(format!("__Host-mocky_oauth={browser}"), denied.clone()).await;
    assert_eq!(replay.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_sign_in_whose_session_ended_is_not_finished() {
    let server = start("oauth-ended", |c| {
        c.google = Some(OAuthClient {
            client_id: "web-client.apps.example".into(),
            client_secret: Some("web-secret".into()),
        });
    });
    let ann = register(&server, "ann@example.com").await;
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
    let window = ann.get(&server, "/oauth/start").await;
    assert_eq!(window.status, StatusCode::SEE_OTHER);
    let location = url::Url::parse(window.headers[header::LOCATION].to_str().unwrap()).unwrap();
    let state = location
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .unwrap();
    let browser = window
        .headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|c| c.strip_prefix("__Host-mocky_oauth="))
        .and_then(|rest| rest.split(';').next())
        .unwrap()
        .to_owned();
    // Ann signs out before the provider sends the browser back.
    assert_eq!(
        ann.post(&server, "/api/auth/logout", json!({}))
            .await
            .status,
        StatusCode::OK
    );
    let request = Request::builder()
        .uri(format!("/oauth/callback?state={state}&code=abc"))
        .header(header::COOKIE, format!("__Host-mocky_oauth={browser}"))
        .body(Body::empty())
        .unwrap();
    let late = common::raw(&server, request).await;
    assert_eq!(late.status, StatusCode::FORBIDDEN);
    command.abort();
}
