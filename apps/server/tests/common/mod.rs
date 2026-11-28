//! A server in a temporary folder, and a browser-like client for it.

#![allow(dead_code, missing_docs, clippy::cast_possible_truncation)]

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use http_body_util::BodyExt as _;
use mocky_mail_server::Server;
use mocky_mail_server::config::Config;
use mocky_mail_server::crypto::MasterKey;
use serde_json::{Value, json};
use tower::ServiceExt as _;

pub const ORIGIN: &str = "https://mail.example.test";
pub const COOKIE: &str = "__Host-mocky_session";
pub const PASSWORD: &str = "correct horse battery";

pub struct TestServer {
    pub server: Arc<Server>,
    pub router: Router,
    pub dir: PathBuf,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.server.users.stop_all();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mocky-server-test-{name}-{}",
        mocky_mail_server::crypto::hex_id().unwrap()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn config(dir: &std::path::Path) -> Config {
    Config::for_tests(dir, MasterKey::repeated(9)).unwrap()
}

pub fn start(name: &str, adjust: impl FnOnce(&mut Config)) -> TestServer {
    let dir = temp_dir(name);
    let mut config = config(&dir);
    adjust(&mut config);
    start_in(dir, config)
}

pub fn start_in(dir: PathBuf, config: Config) -> TestServer {
    let server = Server::new(config).unwrap();
    let router = mocky_mail_server::http::router(&server);
    TestServer {
        server,
        router,
        dir,
    }
}

/// What a request got back.
pub struct Answer {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    pub fn session_cookie(&self) -> Option<String> {
        self.headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter_map(|v| v.split(';').next())
            .filter_map(|pair| pair.split_once('='))
            .find(|(k, _)| *k == COOKIE)
            .map(|(_, v)| v.to_owned())
    }
}

/// A browser: its session cookie and CSRF token.
#[derive(Debug, Clone, Default)]
pub struct Client {
    pub cookie: Option<String>,
    pub csrf: Option<String>,
    pub origin: Option<String>,
}

impl Client {
    pub fn new() -> Self {
        Self {
            origin: Some(ORIGIN.to_owned()),
            ..Self::default()
        }
    }

    /// Keep what a sign-in answer gave.
    pub fn absorb(&mut self, answer: &Answer) {
        if let Some(cookie) = answer.session_cookie() {
            self.cookie = (!cookie.is_empty()).then_some(cookie);
        }
        if let Some(csrf) = answer.json()["csrfToken"].as_str() {
            self.csrf = Some(csrf.to_owned());
        }
    }

    pub async fn send(
        &self,
        server: &TestServer,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Answer {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(cookie) = &self.cookie {
            request = request.header(header::COOKIE, format!("{COOKIE}={cookie}"));
        }
        if let Some(csrf) = &self.csrf {
            request = request.header("x-csrf-token", csrf);
        }
        if let Some(origin) = &self.origin {
            request = request.header(header::ORIGIN, origin);
        }
        let body = match body {
            Some(value) => {
                request = request.header(header::CONTENT_TYPE, "application/json");
                Body::from(value.to_string())
            }
            None => Body::empty(),
        };
        raw(server, request.body(body).unwrap()).await
    }

    pub async fn get(&self, server: &TestServer, path: &str) -> Answer {
        self.send(server, Method::GET, path, None).await
    }

    pub async fn post(&self, server: &TestServer, path: &str, body: Value) -> Answer {
        self.send(server, Method::POST, path, Some(body)).await
    }

    /// Run a command: the answer and its JSON.
    pub async fn call(&self, server: &TestServer, command: &str, args: Value) -> Answer {
        self.post(server, &format!("/api/call/{command}"), args)
            .await
    }

    pub async fn upload(&self, server: &TestServer, files: &[(&str, &[u8])]) -> Answer {
        let boundary = "mocky-test-boundary";
        let mut body = Vec::new();
        for (name, data) in files {
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
                )
                .as_bytes(),
            );
            body.extend_from_slice(data);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        let mut request = Request::builder()
            .method(Method::POST)
            .uri("/api/upload")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            );
        if let Some(cookie) = &self.cookie {
            request = request.header(header::COOKIE, format!("{COOKIE}={cookie}"));
        }
        if let Some(csrf) = &self.csrf {
            request = request.header("x-csrf-token", csrf);
        }
        raw(server, request.body(Body::from(body)).unwrap()).await
    }
}

pub async fn raw(server: &TestServer, request: Request<Body>) -> Answer {
    let response = server.router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    Answer {
        status,
        headers,
        body,
    }
}

/// Register and sign in.
pub async fn register(server: &TestServer, email: &str) -> Client {
    let mut client = Client::new();
    let answer = client
        .post(
            server,
            "/api/auth/register",
            json!({ "email": email, "password": PASSWORD }),
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.json());
    client.absorb(&answer);
    client
}

/// Sign in with the test password.
pub async fn login(server: &TestServer, email: &str, password: &str) -> (Client, Answer) {
    let mut client = Client::new();
    let answer = client
        .post(
            server,
            "/api/auth/login",
            json!({ "email": email, "password": password }),
        )
        .await;
    client.absorb(&answer);
    (client, answer)
}

/// RFC 4648 base32 without padding, decoded.
pub fn base32_decode(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = Vec::new();
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for c in text.bytes() {
        let value = ALPHABET.iter().position(|&a| a == c).unwrap() as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    out
}
