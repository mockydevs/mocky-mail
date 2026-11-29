//! Each user's running mail: their own mail-app state and workers (sync,
//! outbox, calendars, contacts, reminders), on a small runtime of their
//! own so they can be stopped whole. Started the first time the user signs
//! in (or calls a command), kept running for sync and sending after the
//! browser closes, and stopped after a long time with nobody using it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use mail_app::{AppError, AppResult, Ctx};
use serde_json::Value;
use tokio::sync::OnceCell;

use crate::config::Config;
use crate::db::User;
use crate::files::{DownloadReady, Downloads};
use crate::host::{CALL, CallContext, ServerHost, UserDirs};
use crate::now;
use crate::oauth::OAuthFlows;
use crate::secrets::EncryptedSecretStore;

/// One user's mail, running.
pub struct UserRuntime {
    /// mail-app's context.
    pub ctx: Ctx,
    /// The host it runs in.
    pub host: Arc<ServerHost>,
    runtime: Mutex<Option<tokio::runtime::Runtime>>,
    handle: tokio::runtime::Handle,
    last_active: AtomicU64,
    /// Held while a mail account is added, so the per-user limit holds.
    pub adding: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for UserRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserRuntime")
            .field("user", &self.host.user_id())
            .finish_non_exhaustive()
    }
}

impl UserRuntime {
    /// Open the user's mail and start its workers (blocking: opens the
    /// database; call from `spawn_blocking`).
    fn start(
        config: &Config,
        user: &User,
        downloads: Arc<Downloads>,
        oauth: Arc<OAuthFlows>,
    ) -> Result<Self, String> {
        let dirs = UserDirs::new(&config.data_dir, &user.id);
        dirs.create()
            .map_err(|e| format!("can't make the folders for user {}: {e}", user.id))?;
        let key = config
            .master_key
            .unwrap_key(&user.id, &user.wrapped_key)
            .map_err(|_| {
                format!(
                    "user {}'s data key doesn't open with this master key (MOCKY_SERVER_MASTER_KEY changed?)",
                    user.id
                )
            })?;
        let secrets = EncryptedSecretStore::open(&dirs.secrets, &user.id, key)
            .map_err(|e| format!("user {}'s secrets: {e}", user.id))?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("mocky-user")
            .enable_all()
            .build()
            .map_err(|e| format!("can't start a runtime: {e}"))?;
        let state = mail_app::open(&dirs.mail, &dirs.cache, Arc::new(secrets))
            .map_err(|e| format!("can't open user {}'s mail: {e}", user.id))?;
        let host = Arc::new(ServerHost::new(
            &user.id,
            dirs,
            downloads,
            oauth,
            config.oauth_redirect(),
            config.user_quota_bytes,
        ));
        let ctx = Ctx::new(
            Arc::new(state),
            Arc::clone(&host) as Arc<dyn mail_app::Host>,
            runtime.handle().clone(),
        );
        {
            // Anything mail-app starts lands on the user's own runtime.
            let _inside = runtime.enter();
            mail_app::start(&ctx)
                .map_err(|e| format!("can't start user {}'s mail: {e}", user.id))?;
        }
        Ok(Self {
            ctx,
            host,
            handle: runtime.handle().clone(),
            runtime: Mutex::new(Some(runtime)),
            last_active: AtomicU64::new(now()),
            adding: tokio::sync::Mutex::new(()),
        })
    }

    /// Note that the user did something.
    pub fn touch(&self) {
        self.last_active.store(now(), Ordering::Relaxed);
    }

    /// When the user last did something.
    #[must_use]
    pub fn last_active(&self) -> u64 {
        self.last_active.load(Ordering::Relaxed)
    }

    /// Run a command for `session`: its answer, and the downloads it made.
    pub async fn call(
        &self,
        session: &str,
        command: &str,
        args: Value,
    ) -> (AppResult<Value>, Vec<DownloadReady>) {
        self.touch();
        let call = CallContext::new(session);
        let ctx = self.ctx.clone();
        let name = command.to_owned();
        let task = CALL.scope(call.clone(), async move {
            mail_app::registry::dispatch(&ctx, &name, args).await
        });
        let result = match self.handle.spawn(task).await {
            Ok(result) => result,
            Err(_) => Err(AppError::internal(
                "That stopped unexpectedly. Please try again.",
            )),
        };
        (result, call.take_downloads())
    }

    /// Stop the workers (their runtime) for good.
    pub fn stop(&self) {
        let runtime = self
            .runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(runtime) = runtime {
            runtime.shutdown_background();
        }
    }
}

impl Drop for UserRuntime {
    // A runtime can't be dropped on an async thread; shut it down instead.
    fn drop(&mut self) {
        self.stop();
    }
}

type Slot = Arc<OnceCell<Arc<UserRuntime>>>;

/// Why a user's mail didn't start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartError {
    /// As many users' mail is running as the server allows, and none of
    /// it is idle enough to stop.
    Busy,
    /// It failed (for the log).
    Failed(String),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => f.write_str("too many users' mail is running"),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

/// A user with no open tab and nothing done for this long may be stopped
/// to make room for another, seconds.
const EVICTABLE_AFTER: u64 = 60;

/// Every user's running mail.
#[derive(Debug, Default)]
pub struct Users {
    running: Mutex<HashMap<String, Slot>>,
}

impl Users {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Slot>> {
        self.running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The slot for `user_id`, made if there is room: at most `max`
    /// running, stopping the least recently used idle one if need be.
    fn slot(&self, user_id: &str, max: usize, now: u64) -> Result<Slot, StartError> {
        let mut running = self.lock();
        if let Some(slot) = running.get(user_id) {
            return Ok(Arc::clone(slot));
        }
        let mut evicted = None;
        if running.len() >= max {
            let idlest = running
                .iter()
                .filter_map(|(id, slot)| slot.get().map(|user| (id, user)))
                .filter(|(_, user)| {
                    user.host.subscribers() == 0
                        && now.saturating_sub(user.last_active()) >= EVICTABLE_AFTER
                })
                .min_by_key(|(_, user)| user.last_active())
                .map(|(id, _)| id.clone());
            let Some(id) = idlest else {
                return Err(StartError::Busy);
            };
            evicted = running.remove(&id);
        }
        let slot = Arc::clone(running.entry(user_id.to_owned()).or_default());
        drop(running);
        if let Some(user) = evicted.as_ref().and_then(|slot| slot.get()) {
            eprintln!(
                "stopping user {}'s mail to make room for another",
                user.host.user_id()
            );
            user.stop();
        }
        Ok(slot)
    }

    /// The user's running mail, started if it isn't yet.
    ///
    /// # Errors
    /// [`StartError::Busy`] when no more users' mail may run;
    /// [`StartError::Failed`] (for the log) when it can't start.
    pub async fn get(
        &self,
        config: &Config,
        user: &User,
        downloads: &Arc<Downloads>,
        oauth: &Arc<OAuthFlows>,
    ) -> Result<Arc<UserRuntime>, StartError> {
        let slot = self.slot(&user.id, config.max_running_users, now())?;
        let runtime = slot
            .get_or_try_init(|| {
                let config = config.clone();
                let user = user.clone();
                let downloads = Arc::clone(downloads);
                let oauth = Arc::clone(oauth);
                async move {
                    tokio::task::spawn_blocking(move || {
                        UserRuntime::start(&config, &user, downloads, oauth).map(Arc::new)
                    })
                    .await
                    .map_err(|e| e.to_string())?
                }
            })
            .await
            .map_err(StartError::Failed)?;
        Ok(Arc::clone(runtime))
    }

    /// The user's mail if it is running.
    #[must_use]
    pub fn running(&self, user_id: &str) -> Option<Arc<UserRuntime>> {
        self.lock()
            .get(user_id)
            .and_then(|slot| slot.get().cloned())
    }

    /// Stop the mail of users nobody has used for `after_secs`, with no
    /// WebSocket open.
    pub fn stop_idle(&self, now: u64, after_secs: u64) {
        let mut stopped = Vec::new();
        self.lock().retain(|_, slot| {
            let Some(user) = slot.get() else {
                return true;
            };
            let idle = now.saturating_sub(user.last_active()) >= after_secs
                && user.host.subscribers() == 0;
            if idle {
                stopped.push(Arc::clone(user));
            }
            !idle
        });
        for user in stopped {
            eprintln!(
                "stopping user {}'s mail after a long time unused",
                user.host.user_id()
            );
            user.stop();
        }
    }

    /// Stop everyone's (the server is stopping).
    pub fn stop_all(&self) {
        let all: Vec<Slot> = self.lock().drain().map(|(_, slot)| slot).collect();
        for slot in all {
            if let Some(user) = slot.get() {
                user.stop();
            }
        }
    }

    /// Every running user.
    #[must_use]
    pub fn all(&self) -> Vec<Arc<UserRuntime>> {
        self.lock()
            .values()
            .filter_map(|slot| slot.get().cloned())
            .collect()
    }
}
