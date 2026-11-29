//! Mocky Mail in the browser: a web server that runs the same application
//! layer (`mail-app`) as the desktop app, one instance per user, behind
//! accounts of its own (Argon2id passwords, optional TOTP, server-side
//! sessions with CSRF tokens), and serves the web build of the interface.
//!
//! See `docs/server.md` for running it and `docs/server-threat-model.md`
//! for what it protects against.

pub mod allowlist;
pub mod config;
pub mod crypto;
pub mod db;
pub mod files;
pub mod host;
pub mod http;
pub mod limiter;
pub mod oauth;
pub mod passwords;
pub mod quota;
pub mod secrets;
pub mod totp;
pub mod users;

use std::sync::Arc;

use crate::config::Config;
use crate::db::{Db, User};
use crate::files::Downloads;
use crate::limiter::{Limiter, Policy};
use crate::oauth::OAuthFlows;
use crate::users::{StartError, UserRuntime, Users};

/// Seconds since the Unix epoch.
#[must_use]
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Everything the server shares between requests.
#[derive(Debug)]
pub struct Server {
    /// Its settings.
    pub config: Config,
    /// Users, sessions, invitations.
    pub db: Db,
    /// Failed sign-ins per account.
    pub account_limiter: Limiter,
    /// Failed sign-ins per client address.
    pub address_limiter: Limiter,
    /// Registrations per client address.
    pub register_limiter: Limiter,
    /// Each user's running mail.
    pub users: Users,
    /// Google and Microsoft sign-ins under way.
    pub oauth: Arc<OAuthFlows>,
    /// One-time download tokens.
    pub downloads: Arc<Downloads>,
    /// Uploads being received.
    pub uploads: quota::UploadGate,
    /// Checked for addresses with no account, so they take as long.
    pub dummy_hash: String,
    /// Password hashing at once (twice the processors, at least two);
    /// past that, sign-ins wait briefly and are then turned away.
    pub hashing: Arc<tokio::sync::Semaphore>,
}

/// How many password hashes may be worked on at once.
#[must_use]
pub fn hashing_permits() -> usize {
    std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .saturating_mul(2)
        .max(2)
}

impl Server {
    /// Open the data folder and the server's database, and register the
    /// OAuth clients.
    ///
    /// # Errors
    /// A message for the operator.
    pub fn new(config: Config) -> Result<Arc<Self>, String> {
        std::fs::create_dir_all(config.data_dir.join("users")).map_err(|e| {
            format!(
                "can't make the data folder {}: {e}",
                config.data_dir.display()
            )
        })?;
        if let Some(parent) = config.db_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("can't make {}: {e}", parent.display()))?;
        }
        let db = Db::open(&config.db_path).map_err(|e| e.to_string())?;
        let registration = |client: &Option<config::OAuthClient>| {
            client.as_ref().map(|c| mail_auth::ClientRegistration {
                client_id: c.client_id.clone(),
                client_secret: c.client_secret.clone(),
            })
        };
        // Users' mail connections reach only the public internet unless the
        // operator allowed more (one policy for the process).
        mail_sync::net::set_policy(config.net_policy.clone());
        // Once per process; the server's own, never the desktop build's.
        let _ = mail_auth::register_clients(
            registration(&config.google),
            registration(&config.microsoft),
        );
        let dummy_hash = passwords::dummy(config.argon2_kib)?;
        Ok(Arc::new(Self {
            dummy_hash,
            uploads: quota::UploadGate::new(
                config.max_uploads_per_session,
                config.max_upload_bytes_in_flight,
            ),
            hashing: Arc::new(tokio::sync::Semaphore::new(config.hashing_permits)),
            config,
            db,
            account_limiter: Limiter::new(Policy::ACCOUNT),
            address_limiter: Limiter::new(Policy::ADDRESS),
            register_limiter: Limiter::new(Policy::REGISTER),
            users: Users::default(),
            oauth: Arc::new(OAuthFlows::default()),
            downloads: Arc::new(Downloads::default()),
        }))
    }

    /// The user's running mail, started if needed.
    ///
    /// # Errors
    /// [`StartError::Busy`] when no more users' mail may run, or why it
    /// failed (for the log).
    pub async fn user_runtime(&self, user: &User) -> Result<Arc<UserRuntime>, StartError> {
        self.users
            .get(&self.config, user, &self.downloads, &self.oauth)
            .await
    }

    /// Housekeeping, once a minute: end expired sessions, forget old
    /// sign-ins and downloads, remove leftover files, stop idle users.
    pub fn maintain(&self) {
        let now = now();
        if let Err(error) = self.db.purge_sessions(now, self.config.idle_secs) {
            eprintln!("{error}");
        }
        self.oauth.purge(now);
        for path in self.downloads.purge(now) {
            let _ = std::fs::remove_file(path);
        }
        // Every user's leftovers, running or not (a restart or a stopped
        // user leaves files behind too).
        let users_dir = self.config.data_dir.join("users");
        if let Ok(entries) = std::fs::read_dir(&users_dir) {
            for entry in entries.flatten() {
                let root = entry.path();
                files::sweep(&root.join("uploads"), files::LEFTOVER_SECS);
                files::sweep(&root.join("downloads"), files::LEFTOVER_SECS);
            }
        }
        self.users.stop_idle(now, self.config.stop_after_secs);
    }

    /// Make an invitation for `email`, valid for `days`; the link to send.
    ///
    /// # Errors
    /// A message for the operator.
    pub fn invite(&self, email: &str, days: u64) -> Result<String, String> {
        let email = http::clean_email(email).ok_or("That isn't an email address.")?;
        let code = crypto::token().map_err(|e| e.to_string())?;
        let now = now();
        self.db
            .insert_invite(
                &crypto::sha256_hex(&code),
                &email,
                now,
                now.saturating_add(days.saturating_mul(86_400)),
            )
            .map_err(|e| e.to_string())?;
        let mut link = self.config.public_url.clone();
        link.set_path("/");
        link.set_query(None);
        // In the fragment, which browsers don't send: the code never
        // reaches this server's or a proxy's request log.
        let fragment = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("invite", &code)
            .append_pair("email", &email)
            .finish();
        link.set_fragment(Some(&fragment));
        Ok(link.to_string())
    }

    /// Turn off TOTP for a user who lost their device and recovery codes.
    ///
    /// # Errors
    /// A message for the operator.
    pub fn reset_totp(&self, email: &str) -> Result<(), String> {
        let user = self
            .db
            .user_by_email(email.trim())
            .map_err(|e| e.to_string())?
            .ok_or("There is no user with that address.")?;
        self.db
            .set_totp(&user.id, None, &[], 0)
            .map_err(|e| e.to_string())?;
        self.db
            .delete_user_sessions(&user.id, None)
            .map_err(|e| e.to_string())
    }
}
