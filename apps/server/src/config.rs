//! The server's settings: environment variables, optionally on top of a
//! TOML file given with `--config`. Environment variables win.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use mail_sync::net::{Cidr, NetPolicy};
use serde::Deserialize;
use url::Url;

use crate::crypto::MasterKey;

/// Who may make an account here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Registration {
    /// Anyone who can reach the server.
    Open,
    /// Only with an invitation made with `mocky-mail-server invite`.
    Invite,
    /// Nobody; existing users only.
    Closed,
}

impl Registration {
    /// As written in the configuration and sent to the interface.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Invite => "invite",
            Self::Closed => "closed",
        }
    }

    fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "open" => Ok(Self::Open),
            "invite" => Ok(Self::Invite),
            "closed" => Ok(Self::Closed),
            other => Err(format!(
                "MOCKY_SERVER_REGISTRATION must be open, invite or closed, not {other:?}"
            )),
        }
    }
}

/// A Google or Microsoft web client registration.
#[derive(Debug, Clone, Default)]
pub struct OAuthClient {
    /// The client id.
    pub client_id: String,
    /// The client secret.
    pub client_secret: Option<String>,
}

/// Everything the server is set up with.
#[derive(Debug, Clone)]
pub struct Config {
    /// Where to listen (`MOCKY_SERVER_BIND`, default `0.0.0.0:8080`).
    pub bind: SocketAddr,
    /// The address people open, as the browser sees it
    /// (`MOCKY_SERVER_PUBLIC_URL`). Origins are checked against it and the
    /// OAuth redirect address is made from it.
    pub public_url: Url,
    /// Users, sessions and every user's mail (`MOCKY_SERVER_DATA`).
    pub data_dir: PathBuf,
    /// The web build of the interface (`MOCKY_SERVER_WEB_DIR`).
    pub web_dir: PathBuf,
    /// Wraps every user's data key (`MOCKY_SERVER_MASTER_KEY` or
    /// `MOCKY_SERVER_MASTER_KEY_FILE`).
    pub master_key: MasterKey,
    /// Who may make an account (`MOCKY_SERVER_REGISTRATION`).
    pub registration: Registration,
    /// Longest a sign-in lasts, seconds (`MOCKY_SERVER_SESSION_HOURS`).
    pub session_secs: u64,
    /// A sign-in unused this long ends, seconds
    /// (`MOCKY_SERVER_SESSION_IDLE_MINUTES`).
    pub idle_secs: u64,
    /// Most accounts (`MOCKY_SERVER_MAX_USERS`).
    pub max_users: u64,
    /// A user's mail workers stop after this long with no one signed in
    /// using them, seconds (`MOCKY_SERVER_STOP_AFTER_HOURS`).
    pub stop_after_secs: u64,
    /// Largest upload, bytes (`MOCKY_SERVER_MAX_UPLOAD_MB`; the attachment
    /// limit by default).
    pub max_upload_bytes: u64,
    /// How much each user may keep here, bytes: mail, uploads, downloads
    /// (`MOCKY_SERVER_USER_QUOTA_MB`, default 5 GB; 0 for no limit).
    pub user_quota_bytes: u64,
    /// Uploads one session may send at once
    /// (`MOCKY_SERVER_MAX_UPLOADS_PER_SESSION`, default 2).
    pub max_uploads_per_session: u32,
    /// Upload bytes being received at once, all users together
    /// (`MOCKY_SERVER_MAX_UPLOADS_IN_FLIGHT_MB`, default 1024).
    pub max_upload_bytes_in_flight: u64,
    /// Sign-ins one user may have; the oldest ends to make room
    /// (`MOCKY_SERVER_MAX_SESSIONS_PER_USER`, default 10).
    pub max_sessions_per_user: u64,
    /// Event sockets (open tabs) one user may have
    /// (`MOCKY_SERVER_MAX_SOCKETS_PER_USER`, default 5).
    pub max_sockets_per_user: usize,
    /// Mail accounts one user may add (`MOCKY_SERVER_MAX_ACCOUNTS_PER_USER`,
    /// default 20).
    pub max_accounts_per_user: u64,
    /// Users whose mail runs at once; past it the least recently used idle
    /// one is stopped (`MOCKY_SERVER_MAX_RUNNING_USERS`, default 50).
    pub max_running_users: usize,
    /// The server's own database (`MOCKY_SERVER_DB`, default
    /// `<data>/server.db`).
    pub db_path: PathBuf,
    /// Send `Strict-Transport-Security` (`MOCKY_SERVER_HSTS`; on when the
    /// public address is https).
    pub hsts: bool,
    /// The reverse proxies in front of the server
    /// (`MOCKY_SERVER_TRUSTED_PROXIES`, networks; none by default):
    /// `X-Forwarded-For` is believed only from a connection that comes
    /// from one of them.
    pub trusted_proxies: Vec<Cidr>,
    /// How many `X-Forwarded-For` entries, from the right, may be proxies
    /// (`MOCKY_SERVER_PROXY_HOPS`, default 1).
    pub proxy_hops: usize,
    /// Google web client (`MOCKY_MAIL_GOOGLE_CLIENT_ID`/`_SECRET`).
    pub google: Option<OAuthClient>,
    /// Microsoft web client (`MOCKY_MAIL_MS_CLIENT_ID`/`_SECRET`).
    pub microsoft: Option<OAuthClient>,
    /// Argon2id memory cost, KiB (fixed in production; tests lower it).
    pub argon2_kib: u32,
    /// How long `/oauth/start` waits for the sign-in its command starts,
    /// seconds.
    pub oauth_wait_secs: u64,
    /// Password hashes worked on at once ([`crate::hashing_permits`];
    /// tests lower it).
    pub hashing_permits: usize,
    /// Where users' mail connections may go: public addresses only,
    /// unless `MOCKY_SERVER_ALLOW_PRIVATE_HOSTS` allows private ones (all,
    /// or listed networks and host names); `MOCKY_SERVER_BLOCKED_NETWORKS`
    /// refuses more.
    pub net_policy: NetPolicy,
}

/// `true`/`false`, or a list, in the configuration file.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum FlagOrList {
    Flag(bool),
    Text(String),
    List(Vec<String>),
}

impl FlagOrList {
    fn text(&self) -> String {
        match self {
            Self::Flag(on) => on.to_string(),
            Self::Text(text) => text.clone(),
            Self::List(items) => items.join(","),
        }
    }
}

/// Items of a list setting: separated by commas or white space.
fn items(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Whether `text` is a host name (or `*.domain`) for an allowlist.
fn host_pattern(text: &str) -> bool {
    let name = text.strip_prefix("*.").unwrap_or(text);
    !name.is_empty()
        && name.len() <= 253
        && name.contains(|c: char| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// The connection policy from `MOCKY_SERVER_ALLOW_PRIVATE_HOSTS` (`true`,
/// or networks and host names) and `MOCKY_SERVER_BLOCKED_NETWORKS`.
fn net_policy(allow: Option<&str>, blocked: Option<&str>) -> Result<NetPolicy, String> {
    let allow = allow.unwrap_or_default().trim();
    let mut policy = match allow.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => NetPolicy::allow_all(),
        "" | "0" | "false" | "no" | "off" => NetPolicy::public_only(),
        _ => {
            let mut networks = Vec::new();
            let mut hosts = Vec::new();
            for item in items(allow) {
                if let Some(network) = Cidr::parse(item) {
                    networks.push(network);
                } else if host_pattern(item) {
                    hosts.push(item.to_owned());
                } else {
                    return Err(format!(
                        "MOCKY_SERVER_ALLOW_PRIVATE_HOSTS: {item:?} isn't true, false, a network (10.0.0.0/8) or a host name"
                    ));
                }
            }
            NetPolicy::public_only()
                .allow_networks(networks)
                .allow_hosts(hosts)
        }
    };
    let mut refused = Vec::new();
    for item in items(blocked.unwrap_or_default()) {
        refused.push(Cidr::parse(item).ok_or_else(|| {
            format!("MOCKY_SERVER_BLOCKED_NETWORKS: {item:?} isn't a network (like 203.0.113.0/24)")
        })?);
    }
    policy = policy.block_networks(refused);
    Ok(policy)
}

/// The configuration file's keys (all optional).
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    bind: Option<String>,
    public_url: Option<String>,
    data_dir: Option<PathBuf>,
    web_dir: Option<PathBuf>,
    master_key: Option<String>,
    master_key_file: Option<PathBuf>,
    registration: Option<String>,
    session_hours: Option<u64>,
    session_idle_minutes: Option<u64>,
    max_users: Option<u64>,
    stop_after_hours: Option<u64>,
    max_upload_mb: Option<u64>,
    user_quota_mb: Option<u64>,
    max_uploads_per_session: Option<u64>,
    max_uploads_in_flight_mb: Option<u64>,
    max_sessions_per_user: Option<u64>,
    max_sockets_per_user: Option<u64>,
    max_accounts_per_user: Option<u64>,
    max_running_users: Option<u64>,
    db: Option<PathBuf>,
    hsts: Option<bool>,
    trusted_proxies: Option<FlagOrList>,
    proxy_hops: Option<u64>,
    google_client_id: Option<String>,
    google_client_secret: Option<String>,
    ms_client_id: Option<String>,
    ms_client_secret: Option<String>,
    allow_private_hosts: Option<FlagOrList>,
    blocked_networks: Option<FlagOrList>,
}

/// Argon2id memory cost used in production (OWASP's 19 MiB, 2 passes).
pub const ARGON2_KIB: u32 = 19 * 1024;

impl Config {
    /// Read the configuration: `file` (TOML) if given, then the
    /// environment on top.
    ///
    /// # Errors
    /// A message for the operator: a missing or malformed master key, a
    /// bad value, an unreadable file.
    pub fn load(file: Option<&Path>) -> Result<Self, String> {
        let from_file = match file {
            Some(path) => {
                let text = std::fs::read_to_string(path)
                    .map_err(|e| format!("can't read {}: {e}", path.display()))?;
                toml::from_str::<FileConfig>(&text)
                    .map_err(|e| format!("{} isn't valid: {e}", path.display()))?
            }
            None => FileConfig::default(),
        };
        Self::from_sources(&from_file, &|name| std::env::var(name).ok())
    }

    #[allow(clippy::too_many_lines, reason = "one setting after another")]
    fn from_sources(
        file: &FileConfig,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let text = |var: &str, from_file: Option<&String>| {
            env(var)
                .filter(|v| !v.trim().is_empty())
                .or_else(|| from_file.cloned())
        };
        let number = |var: &str, from_file: Option<u64>, default: u64| -> Result<u64, String> {
            match env(var).filter(|v| !v.trim().is_empty()) {
                Some(v) => v
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| format!("{var} must be a whole number")),
                None => Ok(from_file.unwrap_or(default)),
            }
        };
        let flag = |var: &str, from_file: Option<bool>| -> Result<Option<bool>, String> {
            match env(var).filter(|v| !v.trim().is_empty()) {
                Some(v) => match v.trim().to_ascii_lowercase().as_str() {
                    "1" | "true" | "yes" | "on" => Ok(Some(true)),
                    "0" | "false" | "no" | "off" => Ok(Some(false)),
                    _ => Err(format!("{var} must be true or false")),
                },
                None => Ok(from_file),
            }
        };

        let bind = text("MOCKY_SERVER_BIND", file.bind.as_ref())
            .unwrap_or_else(|| "0.0.0.0:8080".to_owned())
            .parse::<SocketAddr>()
            .map_err(|_| "MOCKY_SERVER_BIND must be an address and port, like 0.0.0.0:8080")?;
        let public_url = text("MOCKY_SERVER_PUBLIC_URL", file.public_url.as_ref())
            .unwrap_or_else(|| "http://localhost:8080".to_owned());
        let public_url = Url::parse(public_url.trim())
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
            .ok_or("MOCKY_SERVER_PUBLIC_URL must be an http or https address")?;
        let data_dir = env("MOCKY_SERVER_DATA")
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| file.data_dir.clone())
            .unwrap_or_else(|| PathBuf::from("data"));
        let web_dir = env("MOCKY_SERVER_WEB_DIR")
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| file.web_dir.clone())
            .unwrap_or_else(|| PathBuf::from("web"));

        let key_text = if let Some(key) = text("MOCKY_SERVER_MASTER_KEY", file.master_key.as_ref())
        {
            key
        } else {
            let path = env("MOCKY_SERVER_MASTER_KEY_FILE")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from)
                .or_else(|| file.master_key_file.clone())
                .ok_or(
                    "MOCKY_SERVER_MASTER_KEY is not set. Make one with `mocky-mail-server generate-master-key`, keep a copy somewhere safe, and set it (or MOCKY_SERVER_MASTER_KEY_FILE).",
                )?;
            std::fs::read_to_string(&path)
                .map_err(|e| format!("can't read the master key file {}: {e}", path.display()))?
        };
        let master_key = MasterKey::from_base64(key_text.trim())?;

        let registration = match text("MOCKY_SERVER_REGISTRATION", file.registration.as_ref()) {
            Some(mode) => Registration::parse(&mode)?,
            None => Registration::Invite,
        };
        let hours = |h: u64| h.saturating_mul(3600);
        let session_secs = hours(number(
            "MOCKY_SERVER_SESSION_HOURS",
            file.session_hours,
            24 * 7,
        )?);
        let idle_secs = number(
            "MOCKY_SERVER_SESSION_IDLE_MINUTES",
            file.session_idle_minutes,
            8 * 60,
        )?
        .saturating_mul(60);
        if session_secs == 0 || idle_secs == 0 {
            return Err("session lifetimes must be more than zero".to_owned());
        }
        let max_users = number("MOCKY_SERVER_MAX_USERS", file.max_users, 100)?;
        let stop_after_secs = hours(number(
            "MOCKY_SERVER_STOP_AFTER_HOURS",
            file.stop_after_hours,
            72,
        )?);
        let max_upload_bytes = number(
            "MOCKY_SERVER_MAX_UPLOAD_MB",
            file.max_upload_mb,
            mail_app::attachments::MAX_ATTACHMENT_BYTES / (1024 * 1024),
        )?
        .saturating_mul(1024 * 1024);
        let mb = |n: u64| n.saturating_mul(1024 * 1024);
        let user_quota_bytes = mb(number(
            "MOCKY_SERVER_USER_QUOTA_MB",
            file.user_quota_mb,
            5 * 1024,
        )?);
        let at_least_one = |var: &str, from_file: Option<u64>, default: u64| {
            number(var, from_file, default).and_then(|n| {
                if n == 0 {
                    Err(format!("{var} must be at least 1"))
                } else {
                    Ok(n)
                }
            })
        };
        let max_uploads_per_session = u32::try_from(at_least_one(
            "MOCKY_SERVER_MAX_UPLOADS_PER_SESSION",
            file.max_uploads_per_session,
            2,
        )?)
        .unwrap_or(u32::MAX);
        let max_upload_bytes_in_flight = mb(at_least_one(
            "MOCKY_SERVER_MAX_UPLOADS_IN_FLIGHT_MB",
            file.max_uploads_in_flight_mb,
            1024,
        )?);
        let max_sessions_per_user = at_least_one(
            "MOCKY_SERVER_MAX_SESSIONS_PER_USER",
            file.max_sessions_per_user,
            10,
        )?;
        let max_sockets_per_user = usize::try_from(at_least_one(
            "MOCKY_SERVER_MAX_SOCKETS_PER_USER",
            file.max_sockets_per_user,
            5,
        )?)
        .unwrap_or(usize::MAX);
        let max_accounts_per_user = at_least_one(
            "MOCKY_SERVER_MAX_ACCOUNTS_PER_USER",
            file.max_accounts_per_user,
            20,
        )?;
        let max_running_users = usize::try_from(at_least_one(
            "MOCKY_SERVER_MAX_RUNNING_USERS",
            file.max_running_users,
            50,
        )?)
        .unwrap_or(usize::MAX);
        let db_path = env("MOCKY_SERVER_DB")
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| file.db.clone())
            .unwrap_or_else(|| data_dir.join("server.db"));
        let hsts = flag("MOCKY_SERVER_HSTS", file.hsts)?.unwrap_or(public_url.scheme() == "https");
        if flag("MOCKY_SERVER_TRUST_PROXY", None)? == Some(true) {
            return Err("MOCKY_SERVER_TRUST_PROXY is replaced by MOCKY_SERVER_TRUSTED_PROXIES: set it to your reverse proxy's addresses (for Coolify or Traefik in Docker, the proxy network, like 10.0.1.0/24).".to_owned());
        }
        let mut trusted_proxies = Vec::new();
        let proxies_text = env("MOCKY_SERVER_TRUSTED_PROXIES")
            .filter(|v| !v.trim().is_empty())
            .or_else(|| file.trusted_proxies.as_ref().map(FlagOrList::text))
            .unwrap_or_default();
        for item in items(&proxies_text) {
            trusted_proxies.push(Cidr::parse(item).ok_or_else(|| {
                format!("MOCKY_SERVER_TRUSTED_PROXIES: {item:?} isn't an address or network (like 10.0.1.0/24)")
            })?);
        }
        let proxy_hops = usize::try_from(number("MOCKY_SERVER_PROXY_HOPS", file.proxy_hops, 1)?)
            .unwrap_or(usize::MAX)
            .clamp(1, 10);

        let list = |var: &str, from_file: Option<&FlagOrList>| {
            env(var)
                .filter(|v| !v.trim().is_empty())
                .or_else(|| from_file.map(FlagOrList::text))
        };
        let net_policy = net_policy(
            list(
                "MOCKY_SERVER_ALLOW_PRIVATE_HOSTS",
                file.allow_private_hosts.as_ref(),
            )
            .as_deref(),
            list(
                "MOCKY_SERVER_BLOCKED_NETWORKS",
                file.blocked_networks.as_ref(),
            )
            .as_deref(),
        )?;

        let client = |id_var: &str,
                      id_file: Option<&String>,
                      secret_var: &str,
                      secret_file: Option<&String>| {
            text(id_var, id_file).map(|client_id| OAuthClient {
                client_id: client_id.trim().to_owned(),
                client_secret: text(secret_var, secret_file).map(|s| s.trim().to_owned()),
            })
        };
        let google = client(
            "MOCKY_MAIL_GOOGLE_CLIENT_ID",
            file.google_client_id.as_ref(),
            "MOCKY_MAIL_GOOGLE_CLIENT_SECRET",
            file.google_client_secret.as_ref(),
        );
        let microsoft = client(
            "MOCKY_MAIL_MS_CLIENT_ID",
            file.ms_client_id.as_ref(),
            "MOCKY_MAIL_MS_CLIENT_SECRET",
            file.ms_client_secret.as_ref(),
        );

        Ok(Self {
            bind,
            public_url,
            data_dir,
            web_dir,
            master_key,
            registration,
            session_secs,
            idle_secs,
            max_users,
            stop_after_secs,
            max_upload_bytes,
            user_quota_bytes,
            max_uploads_per_session,
            max_upload_bytes_in_flight,
            max_sessions_per_user,
            max_sockets_per_user,
            max_accounts_per_user,
            max_running_users,
            db_path,
            hsts,
            trusted_proxies,
            proxy_hops,
            google,
            microsoft,
            argon2_kib: ARGON2_KIB,
            oauth_wait_secs: 20,
            hashing_permits: crate::hashing_permits(),
            net_policy,
        })
    }

    /// A configuration for tests: everything in `data_dir`, open
    /// registration, a fixed key, cheap password hashing.
    ///
    /// # Errors
    /// Never in practice: the address is fixed.
    pub fn for_tests(data_dir: &Path, master_key: MasterKey) -> Result<Self, url::ParseError> {
        Ok(Self {
            bind: SocketAddr::from(([127, 0, 0, 1], 0)),
            public_url: Url::parse("https://mail.example.test")?,
            data_dir: data_dir.to_path_buf(),
            web_dir: data_dir.join("web"),
            master_key,
            registration: Registration::Open,
            session_secs: 3600,
            idle_secs: 600,
            max_users: 10,
            stop_after_secs: 3600,
            max_upload_bytes: 1024 * 1024,
            user_quota_bytes: 64 * 1024 * 1024,
            max_uploads_per_session: 2,
            max_upload_bytes_in_flight: 16 * 1024 * 1024,
            max_sessions_per_user: 10,
            max_sockets_per_user: 5,
            max_accounts_per_user: 20,
            max_running_users: 50,
            db_path: data_dir.join("server.db"),
            hsts: true,
            trusted_proxies: Vec::new(),
            proxy_hops: 1,
            google: None,
            microsoft: None,
            argon2_kib: 64,
            oauth_wait_secs: 2,
            hashing_permits: crate::hashing_permits(),
            net_policy: NetPolicy::public_only(),
        })
    }

    /// The public origin (`https://mail.example.com`), for Origin checks.
    #[must_use]
    pub fn origin(&self) -> String {
        self.public_url.origin().ascii_serialization()
    }

    /// Where Google and Microsoft send the browser back to.
    #[must_use]
    pub fn oauth_redirect(&self) -> String {
        let mut url = self.public_url.clone();
        url.set_path("/oauth/callback");
        url.set_query(None);
        url.set_fragment(None);
        url.to_string()
    }

    /// Whether the public address is https (Secure cookies get the
    /// `__Host-` prefix).
    #[must_use]
    pub fn https(&self) -> bool {
        self.public_url.scheme() == "https"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

    fn load(vars: &[(&str, &str)]) -> Result<Config, String> {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Config::from_sources(&FileConfig::default(), &|name| map.get(name).cloned())
    }

    #[test]
    fn refuses_to_start_without_a_master_key() {
        let error = load(&[]).unwrap_err();
        assert!(error.contains("MOCKY_SERVER_MASTER_KEY"), "{error}");
        assert!(load(&[("MOCKY_SERVER_MASTER_KEY", "short")]).is_err());
        assert!(load(&[("MOCKY_SERVER_MASTER_KEY", KEY)]).is_ok());
    }

    #[test]
    fn defaults_are_safe() {
        let config = load(&[("MOCKY_SERVER_MASTER_KEY", KEY)]).unwrap();
        assert_eq!(config.registration, Registration::Invite);
        assert_eq!(config.bind.port(), 8080);
        assert!(!config.hsts);
        assert!(config.trusted_proxies.is_empty());
        assert_eq!(config.max_upload_bytes, 100 * 1024 * 1024);
        let https = load(&[
            ("MOCKY_SERVER_MASTER_KEY", KEY),
            ("MOCKY_SERVER_PUBLIC_URL", "https://mail.example.com/"),
            ("MOCKY_SERVER_REGISTRATION", "closed"),
        ])
        .unwrap();
        assert!(https.hsts);
        assert_eq!(https.registration, Registration::Closed);
        assert_eq!(https.origin(), "https://mail.example.com");
        assert_eq!(
            https.oauth_redirect(),
            "https://mail.example.com/oauth/callback"
        );
        assert!(
            load(&[
                ("MOCKY_SERVER_MASTER_KEY", KEY),
                ("MOCKY_SERVER_REGISTRATION", "maybe")
            ])
            .is_err()
        );
    }

    #[test]
    fn the_file_is_read_and_the_environment_wins() {
        let file: FileConfig = toml::from_str(
            "public_url = \"https://a.example\"\nmax_users = 3\nmaster_key = \"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=\"\n",
        )
        .unwrap();
        let env: HashMap<String, String> =
            [("MOCKY_SERVER_MAX_USERS".to_owned(), "5".to_owned())].into();
        let config = Config::from_sources(&file, &|name| env.get(name).cloned()).unwrap();
        assert_eq!(config.max_users, 5);
        assert_eq!(config.origin(), "https://a.example");
        assert!(toml::from_str::<FileConfig>("nonsense = 1").is_err());
    }

    #[test]
    fn private_hosts_are_refused_unless_allowed() {
        use std::net::IpAddr;
        let ip = |text: &str| text.parse::<IpAddr>().unwrap();
        let default = load(&[("MOCKY_SERVER_MASTER_KEY", KEY)]).unwrap();
        assert_eq!(default.net_policy, NetPolicy::public_only());
        assert!(!default.net_policy.permits("x", ip("169.254.169.254")));

        let all = load(&[
            ("MOCKY_SERVER_MASTER_KEY", KEY),
            ("MOCKY_SERVER_ALLOW_PRIVATE_HOSTS", "true"),
        ])
        .unwrap();
        assert!(all.net_policy.is_open());

        let some = load(&[
            ("MOCKY_SERVER_MASTER_KEY", KEY),
            (
                "MOCKY_SERVER_ALLOW_PRIVATE_HOSTS",
                "10.8.0.0/16, mail.internal *.corp.example",
            ),
            ("MOCKY_SERVER_BLOCKED_NETWORKS", "198.51.100.0/24"),
        ])
        .unwrap();
        let policy = &some.net_policy;
        assert!(policy.permits("x", ip("10.8.1.1")));
        assert!(!policy.permits("x", ip("10.9.1.1")));
        assert!(policy.permits("mail.internal", ip("192.168.1.1")));
        assert!(policy.permits("imap.corp.example", ip("192.168.1.1")));
        assert!(!policy.permits("x", ip("198.51.100.1")));

        for bad in [
            ("MOCKY_SERVER_ALLOW_PRIVATE_HOSTS", "10.0.0.0/99"),
            ("MOCKY_SERVER_ALLOW_PRIVATE_HOSTS", "mail_server!"),
            ("MOCKY_SERVER_BLOCKED_NETWORKS", "mail.example.com"),
        ] {
            assert!(
                load(&[("MOCKY_SERVER_MASTER_KEY", KEY), bad]).is_err(),
                "{bad:?}"
            );
        }
        let file: FileConfig = toml::from_str(
            "allow_private_hosts = [\"192.168.5.0/24\"]\nblocked_networks = \"8.8.8.8\"\nmaster_key = \"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=\"\n",
        )
        .unwrap();
        let config = Config::from_sources(&file, &|_| None).unwrap();
        assert!(config.net_policy.permits("x", ip("192.168.5.9")));
        assert!(!config.net_policy.permits("x", ip("8.8.8.8")));
        let flag: FileConfig = toml::from_str("allow_private_hosts = true").unwrap();
        assert!(matches!(
            flag.allow_private_hosts,
            Some(FlagOrList::Flag(true))
        ));
    }

    #[test]
    fn proxies_are_trusted_only_when_listed() {
        let config = load(&[
            ("MOCKY_SERVER_MASTER_KEY", KEY),
            ("MOCKY_SERVER_TRUSTED_PROXIES", "10.0.1.0/24, 172.18.0.2"),
            ("MOCKY_SERVER_PROXY_HOPS", "2"),
        ])
        .unwrap();
        assert_eq!(config.trusted_proxies.len(), 2);
        assert_eq!(config.proxy_hops, 2);
        assert!(
            load(&[
                ("MOCKY_SERVER_MASTER_KEY", KEY),
                ("MOCKY_SERVER_TRUSTED_PROXIES", "traefik")
            ])
            .is_err()
        );
        // The old all-or-nothing switch is refused with what to use instead.
        let old = load(&[
            ("MOCKY_SERVER_MASTER_KEY", KEY),
            ("MOCKY_SERVER_TRUST_PROXY", "true"),
        ])
        .unwrap_err();
        assert!(old.contains("MOCKY_SERVER_TRUSTED_PROXIES"), "{old}");
    }
}
