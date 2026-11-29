//! The Host mail-app runs in on the server, one per user: events go to
//! that user's WebSocket subscribers, file pickers take what the browser
//! uploaded, saves become one-time downloads, and Google and Microsoft
//! sign-in sends the browser to the provider and back. What only a
//! computer or phone can do (opening files and links, windows, the tray,
//! start at login, updates, printing) answers `invalid`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use mail_app::host::{FilePick, Host, SaveChoice, WindowSpec};
use mail_app::{AppError, AppResult};
use mail_auth::{AuthError, Grant, OAuthTokens, Provider, WebSignIn};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::files::{DownloadReady, Downloads, Upload};
use crate::now;
use crate::oauth::{OAuthFlows, SIGN_IN_SECS};
use crate::quota::DiskQuota;

/// Events kept for a subscriber that falls behind.
const EVENT_BACKLOG: usize = 512;

tokio::task_local! {
    /// The request a command runs for: which session, and the downloads
    /// it made (sent back with its answer).
    pub static CALL: CallContext;
}

/// What the host knows about the request running a command.
#[derive(Debug, Clone)]
pub struct CallContext {
    /// The session's id hash.
    pub session: String,
    /// Saves made while the command ran.
    pub downloads: Arc<Mutex<Vec<DownloadReady>>>,
}

impl CallContext {
    /// For a request from `session`.
    #[must_use]
    pub fn new(session: &str) -> Self {
        Self {
            session: session.to_owned(),
            downloads: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// The downloads made so far.
    #[must_use]
    pub fn take_downloads(&self) -> Vec<DownloadReady> {
        std::mem::take(&mut *lock(&self.downloads))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A user's folders, all inside `users/<id>/`.
#[derive(Debug, Clone)]
pub struct UserDirs {
    /// `users/<id>`.
    pub root: PathBuf,
    /// mail-app's database.
    pub mail: PathBuf,
    /// mail-app's temporary files.
    pub cache: PathBuf,
    /// Files uploaded for the next picker.
    pub uploads: PathBuf,
    /// Files waiting to be downloaded.
    pub downloads: PathBuf,
    /// The encrypted secrets.
    pub secrets: PathBuf,
}

impl UserDirs {
    /// The folders for `user_id` under the data folder.
    #[must_use]
    pub fn new(data_dir: &Path, user_id: &str) -> Self {
        let root = data_dir.join("users").join(user_id);
        Self {
            mail: root.join("mail"),
            cache: root.join("cache"),
            uploads: root.join("uploads"),
            downloads: root.join("downloads"),
            secrets: root.join("secrets.json"),
            root,
        }
    }

    /// Make them.
    ///
    /// # Errors
    /// When the disk refuses.
    pub fn create(&self) -> std::io::Result<()> {
        for dir in [&self.mail, &self.cache, &self.uploads, &self.downloads] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

/// The host for one user.
pub struct ServerHost {
    user_id: String,
    dirs: UserDirs,
    events: broadcast::Sender<String>,
    uploads: Mutex<HashMap<String, Vec<Upload>>>,
    downloads: Arc<Downloads>,
    oauth: Arc<OAuthFlows>,
    redirect_uri: String,
    quota: DiskQuota,
    sockets: AtomicUsize,
}

impl std::fmt::Debug for ServerHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerHost")
            .field("user_id", &self.user_id)
            .finish_non_exhaustive()
    }
}

/// The error for what the browser version can't do.
fn not_in_browser(what: &str) -> AppError {
    AppError::invalid(format!("{what} is not available in the browser."))
}

impl ServerHost {
    /// A host for `user_id`, with the server's download tokens and
    /// sign-ins, returning sign-ins to `redirect_uri`.
    #[must_use]
    pub fn new(
        user_id: &str,
        dirs: UserDirs,
        downloads: Arc<Downloads>,
        oauth: Arc<OAuthFlows>,
        redirect_uri: String,
        quota_bytes: u64,
    ) -> Self {
        Self {
            user_id: user_id.to_owned(),
            dirs,
            events: broadcast::channel(EVENT_BACKLOG).0,
            uploads: Mutex::new(HashMap::new()),
            downloads,
            oauth,
            redirect_uri,
            quota: DiskQuota::new(quota_bytes),
            sockets: AtomicUsize::new(0),
        }
    }

    /// Whose host this is.
    #[must_use]
    pub fn user_id(&self) -> &str {
        &self.user_id
    }

    /// The user's folders.
    #[must_use]
    pub const fn dirs(&self) -> &UserDirs {
        &self.dirs
    }

    /// The user's disk quota.
    #[must_use]
    pub const fn quota(&self) -> &DiskQuota {
        &self.quota
    }

    /// Hear this user's events (`{event, payload}` as JSON text).
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.events.subscribe()
    }

    /// Take one of the user's `max` event sockets; `None` when all are in
    /// use. Counted and checked in one step, so sockets opened at the same
    /// moment can't pass the limit together. Given back when dropped.
    #[must_use]
    pub fn open_socket(self: &Arc<Self>, max: usize) -> Option<SocketSlot> {
        self.sockets
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |open| {
                (open < max).then(|| open.saturating_add(1))
            })
            .ok()?;
        Some(SocketSlot {
            host: Arc::clone(self),
        })
    }

    /// How many `WebSocket`s are listening.
    #[must_use]
    pub fn subscribers(&self) -> usize {
        self.events.receiver_count()
    }

    /// The files `session` uploaded for its next picker (replacing any
    /// uploaded before and not picked).
    pub fn set_uploads(&self, session: &str, uploads: Vec<Upload>) {
        let mut all = lock(&self.uploads);
        if let Some(old) = all.insert(session.to_owned(), uploads) {
            remove_uploads(&old);
        }
    }

    /// Forget a session's uploads (it ended).
    pub fn forget_session(&self, session: &str) {
        if let Some(old) = lock(&self.uploads).remove(session) {
            remove_uploads(&old);
        }
    }

    fn current_session() -> Option<String> {
        CALL.try_with(|call| call.session.clone()).ok()
    }
}

/// One of a user's event sockets, held while it is open.
#[derive(Debug)]
pub struct SocketSlot {
    host: Arc<ServerHost>,
}

impl Drop for SocketSlot {
    fn drop(&mut self) {
        let _ = self
            .host
            .sockets
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |open| {
                Some(open.saturating_sub(1))
            });
    }
}

fn remove_uploads(uploads: &[Upload]) {
    for upload in uploads {
        if let Some(dir) = upload.path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Whether `file_name` has one of `extensions` (case ignored).
fn has_extension(file_name: &str, extensions: &[&str]) -> bool {
    Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| extensions.iter().any(|want| want.eq_ignore_ascii_case(ext)))
}

#[async_trait]
impl Host for ServerHost {
    fn emit(&self, event: &str, payload: Value) -> AppResult<()> {
        if self.events.receiver_count() == 0 {
            return Ok(());
        }
        let text = serde_json::to_string(&json!({ "event": event, "payload": payload }))
            .map_err(|e| AppError::internal(e.to_string()))?;
        let _ = self.events.send(text);
        Ok(())
    }

    /// No system notifications on a server: the interface hears the event
    /// the notification goes with (new mail, reminders), and this one, and
    /// shows a browser notification where the user allowed them.
    fn notify(&self, title: &str, body: &str) {
        let _ = self.emit(
            "server://notification",
            json!({ "title": title, "body": body }),
        );
    }

    fn open_url(&self, url: &str) -> AppResult<()> {
        let _ = url;
        Err(not_in_browser("Opening links on the server"))
    }

    async fn open_file(&self, path: &Path, file_name: &str, mime_type: &str) -> AppResult<()> {
        let _ = (path, file_name, mime_type);
        Err(not_in_browser("Opening files in another app"))
    }

    /// The files the browser uploaded just before this command, for this
    /// session; none (cancelled) when it uploaded nothing.
    async fn pick_files(&self, pick: FilePick<'_>) -> AppResult<Vec<PathBuf>> {
        let Some(session) = Self::current_session() else {
            return Err(not_in_browser("Picking files outside a request"));
        };
        let uploads = lock(&self.uploads).remove(&session).unwrap_or_default();
        if uploads.is_empty() {
            return Ok(Vec::new());
        }
        let refuse = |error: AppError| {
            remove_uploads(&uploads);
            Err(error)
        };
        if !pick.many && uploads.len() > 1 {
            return refuse(AppError::invalid("Choose one file."));
        }
        for upload in &uploads {
            if let Some((kind, extensions)) = pick.filter
                && !has_extension(&upload.file_name, extensions)
            {
                let wanted: Vec<String> = extensions.iter().map(|e| format!(".{e}")).collect();
                return refuse(AppError::invalid(format!(
                    "{} isn't one of the {} this needs ({}).",
                    upload.file_name,
                    kind.to_lowercase(),
                    wanted.join(", ")
                )));
            }
            if upload.size > pick.max_bytes {
                return refuse(AppError::new(
                    "too_large",
                    format!("{} is too large.", upload.file_name),
                ));
            }
        }
        Ok(uploads.into_iter().map(|u| u.path).collect())
    }

    /// Written to the cache first, then offered as a download.
    async fn save_dialog(&self, file_name: &str) -> AppResult<SaveChoice> {
        let _ = file_name;
        if Self::current_session().is_none() {
            return Err(not_in_browser("Saving files outside a request"));
        }
        Ok(SaveChoice::AfterWrite)
    }

    /// Move the written file to the downloads folder and give the browser
    /// a one-time token for it, sent back with the command's answer.
    async fn save_from_cache(
        &self,
        path: &Path,
        file_name: &str,
        mime_type: &str,
    ) -> AppResult<Option<String>> {
        let _ = mime_type;
        let Ok((downloads, session)) =
            CALL.try_with(|call| (Arc::clone(&call.downloads), call.session.clone()))
        else {
            return Err(not_in_browser("Saving files outside a request"));
        };
        let slot = crate::crypto::hex_id().map_err(|e| AppError::internal(e.to_string()))?;
        let target = self.dirs.downloads.join(slot);
        if tokio::fs::rename(path, &target).await.is_err() {
            tokio::fs::copy(path, &target).await?;
            let _ = tokio::fs::remove_file(path).await;
        }
        // A save that takes the user past their quota isn't kept.
        if self.quota.exceeded(&self.dirs.root) {
            let _ = tokio::fs::remove_file(&target).await;
            return Err(AppError::new("too_large", self.quota.full_message()));
        }
        let token = self
            .downloads
            .add(
                &crate::files::owner(&self.user_id, &session),
                target,
                file_name,
                now(),
            )
            .map_err(|e| AppError::internal(e.to_string()))?;
        lock(&downloads).push(DownloadReady {
            token,
            file_name: file_name.to_owned(),
        });
        Ok(Some(file_name.to_owned()))
    }

    async fn print_html(&self, html: &str, title: &str) -> AppResult<()> {
        let _ = (html, title);
        Err(AppError::invalid("Printing is done by the browser."))
    }

    fn app_version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_owned()
    }

    fn data_dir(&self) -> AppResult<PathBuf> {
        Ok(self.dirs.mail.clone())
    }

    fn cache_dir(&self) -> AppResult<PathBuf> {
        Ok(self.dirs.cache.clone())
    }

    fn open_window(&self, window: &WindowSpec) -> Result<(), String> {
        let _ = window;
        Err("windows of their own are not available in the browser".to_owned())
    }

    fn start_at_login(&self) -> AppResult<bool> {
        Err(not_in_browser("Start at login"))
    }

    fn set_start_at_login(&self, on: bool) -> AppResult<()> {
        let _ = on;
        Err(not_in_browser("Start at login"))
    }

    async fn browser_sign_in(
        &self,
        provider: Provider,
        grant: Grant,
        login_hint: &str,
    ) -> Option<Result<OAuthTokens, AuthError>> {
        Some(self.sign_in(provider, &grant, login_hint).await)
    }
}

impl ServerHost {
    /// Start a sign-in for the session running this command and wait for
    /// the browser to come back with its code.
    async fn sign_in(
        &self,
        provider: Provider,
        grant: &Grant,
        login_hint: &str,
    ) -> Result<OAuthTokens, AuthError> {
        let session = Self::current_session().ok_or(AuthError::Local)?;
        let sign_in = Arc::new(WebSignIn::start(
            provider,
            grant,
            login_hint,
            &self.redirect_uri,
        )?);
        let state = sign_in.state.clone();
        let answer = self.oauth.begin(&session, Arc::clone(&sign_in), now());
        let waited = tokio::time::timeout(Duration::from_secs(SIGN_IN_SECS), answer).await;
        self.oauth.end(&state);
        let code = match waited {
            Ok(Ok(answer)) => answer?,
            Ok(Err(_)) => return Err(AuthError::Local),
            Err(_) => return Err(AuthError::Timeout),
        };
        sign_in.finish(&code).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_are_matched_without_case() {
        assert!(has_extension("Mail.MBOX", &["eml", "mbox"]));
        assert!(!has_extension("mail.mbox.exe", &["mbox"]));
        assert!(!has_extension("noext", &["eml"]));
    }

    #[test]
    fn sockets_opened_at_once_stay_within_the_limit() {
        let dir = std::env::temp_dir().join("mocky-socket-test");
        let host = Arc::new(ServerHost::new(
            "u",
            UserDirs::new(&dir, "u"),
            Arc::new(Downloads::default()),
            Arc::new(OAuthFlows::default()),
            "https://mail.example.test/oauth/callback".into(),
            0,
        ));
        let opened: Vec<Option<SocketSlot>> = std::thread::scope(|scope| {
            let tries: Vec<_> = (0..16)
                .map(|_| scope.spawn(|| host.open_socket(3)))
                .collect();
            tries.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(opened.iter().filter(|s| s.is_some()).count(), 3);
        drop(opened);
        assert!(host.open_socket(3).is_some());
    }
}
