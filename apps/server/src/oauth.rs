//! Google and Microsoft sign-in in the browser version.
//!
//! The desktop app listens on a loopback port; here the user's browser is
//! sent to the provider and comes back to `https://<host>/oauth/callback`.
//! A command that signs in (`add_oauth_account`, `reconnect_account`,
//! `connect_calendar_and_contacts`) asks the host, which starts a sign-in
//! bound to the session that ran the command and waits for it. The
//! interface opens a small window at `/oauth/start` as it sends the
//! command; that page (the session's own cookie) is redirected to the
//! provider once the sign-in exists, and gets a cookie of its own for this
//! sign-in: 256 random bits in `__Host-mocky_oauth` (`HttpOnly; Secure;
//! SameSite=Lax`, five minutes), of which the sign-in keeps only the
//! SHA-256.
//!
//! The callback is found by its `state` (256 random bits, PKCE alongside),
//! and is accepted only from the browser holding that cookie (compared in
//! constant time) while the session that started it is still signed in.
//! A `state` alone is not enough: someone who starts a sign-in in their
//! own session and gets another person to finish it at the provider would
//! otherwise receive that person's mailbox. Its code goes only to the
//! command waiting in that session, which exchanges it on the server.
//!
//! The session cookie is SameSite=Strict, so it isn't sent on the
//! provider's cross-site redirect back; the sign-in cookie (Lax) is, and
//! it was only ever given to that session's browser.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mail_auth::{AuthError, WebSignIn};
use tokio::sync::{Notify, oneshot};

use crate::crypto;

/// A sign-in is given this long to finish.
pub const SIGN_IN_SECS: u64 = 5 * 60;

struct Pending {
    session: String,
    started: u64,
    /// SHA-256 of the cookie given to the window that opened it.
    browser: Option<String>,
    sign_in: Arc<WebSignIn>,
    done: Option<oneshot::Sender<Result<String, AuthError>>>,
}

/// What the callback page did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Callback {
    /// No sign-in is waiting for this `state`.
    Unknown,
    /// A sign-in is waiting, but not for this browser (no cookie, another
    /// one, or its session ended). Nothing was handed over.
    WrongBrowser,
    /// The code was handed over.
    Signed,
    /// The provider said no (or the answer was malformed).
    Refused(String),
}

/// The callback's request, as far as binding goes.
#[derive(Debug, Clone, Copy, Default)]
pub struct Browser<'a> {
    /// The sign-in cookie it carried.
    pub sign_in_cookie: Option<&'a str>,
    /// The hash of the session cookie it carried, if any.
    pub session: Option<&'a str>,
}

/// Sign-ins under way, for every user.
#[derive(Default)]
pub struct OAuthFlows {
    pending: Mutex<HashMap<String, Pending>>,
    changed: Notify,
}

impl std::fmt::Debug for OAuthFlows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthFlows").finish_non_exhaustive()
    }
}

impl OAuthFlows {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Pending>> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Start waiting for a sign-in made for `session`; the code (or the
    /// refusal) comes through the receiver.
    pub fn begin(
        &self,
        session: &str,
        sign_in: Arc<WebSignIn>,
        now: u64,
    ) -> oneshot::Receiver<Result<String, AuthError>> {
        let (tx, rx) = oneshot::channel();
        let mut pending = self.lock();
        // One sign-in per session at a time: a newer one replaces it.
        pending.retain(|_, p| p.session != session);
        pending.insert(
            sign_in.state.clone(),
            Pending {
                session: session.to_owned(),
                started: now,
                browser: None,
                sign_in,
                done: Some(tx),
            },
        );
        drop(pending);
        self.changed.notify_waiters();
        rx
    }

    /// Forget a sign-in (finished or given up).
    pub fn end(&self, state: &str) {
        self.lock().remove(state);
    }

    fn take_unopened(&self, session: &str, browser: &str) -> Option<String> {
        self.lock()
            .values_mut()
            .find(|p| p.session == session && p.browser.is_none())
            .map(|p| {
                p.browser = Some(browser.to_owned());
                p.sign_in.url.clone()
            })
    }

    /// The provider page for `session`'s sign-in, waiting up to `wait` for
    /// the command to start it (the window opens as the command is sent).
    /// `browser_cookie` is the cookie the window is given; only a callback
    /// carrying it is accepted.
    pub async fn next_for(
        &self,
        session: &str,
        browser_cookie: &str,
        wait: Duration,
    ) -> Option<String> {
        let browser = crypto::sha256_hex(browser_cookie);
        let deadline = tokio::time::Instant::now().checked_add(wait)?;
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(url) = self.take_unopened(session, &browser) {
                return Some(url);
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return None;
            }
        }
    }

    /// The provider sent `browser` back with `query`. `signed_in` says
    /// whether a session (by its id's hash) is still signed in.
    pub fn callback(
        &self,
        query: &str,
        browser: Browser<'_>,
        signed_in: impl Fn(&str) -> bool,
    ) -> Callback {
        let Some(state) = mail_auth::state_in(query) else {
            return Callback::Unknown;
        };
        let mut pending = self.lock();
        let Some(flow) = pending.get_mut(&state) else {
            return Callback::Unknown;
        };
        let cookie_matches = match (&flow.browser, browser.sign_in_cookie) {
            (Some(expected), Some(cookie)) => crypto::same(&crypto::sha256_hex(cookie), expected),
            _ => false,
        };
        let same_session = browser
            .session
            .is_none_or(|session| crypto::same(session, &flow.session));
        if !cookie_matches || !same_session || !signed_in(&flow.session) {
            return Callback::WrongBrowser;
        }
        let Some(answer) = flow.sign_in.code_from(query) else {
            return Callback::Unknown;
        };
        let Some(done) = flow.done.take() else {
            return Callback::Unknown;
        };
        let outcome = match &answer {
            Ok(_) => Callback::Signed,
            Err(error) => Callback::Refused(error.to_string()),
        };
        let _ = done.send(answer);
        outcome
    }

    /// Forget sign-ins older than [`SIGN_IN_SECS`].
    pub fn purge(&self, now: u64) {
        self.lock()
            .retain(|_, p| now.saturating_sub(p.started) <= SIGN_IN_SECS);
    }
}
