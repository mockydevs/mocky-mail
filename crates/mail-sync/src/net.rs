//! Which addresses Mocky Mail may connect to.
//!
//! On a computer or phone every address is fine: people run mail servers
//! at home and on office networks. On a server that runs Mocky Mail for
//! other people, the host names people type (IMAP, SMTP, Sieve, `CalDAV`
//! and `CardDAV`, Exchange, Autodiscover, WKD) would otherwise let them
//! reach the server's own network: its loopback services, the cloud
//! metadata address, the private network behind it.
//!
//! The host sets a [`NetPolicy`] once, at start-up ([`set_policy`]); the
//! default allows everything. Under a policy that restricts, every
//! connection goes through here:
//!
//! - TCP ([`connect`], used by IMAP and Sieve) resolves the name once,
//!   drops the addresses the policy refuses, and connects to one of those
//!   left. There is no second lookup, so a name can't answer with a public
//!   address when checked and a private one when used (DNS rebinding).
//!   TLS still checks the certificate against the host name.
//! - SMTP ([`pinned_address`]) is handed the vetted address to connect to,
//!   with the host name kept for TLS.
//! - HTTP clients ([`http_client`]) resolve through [`PolicyResolver`],
//!   which filters the same way, follow redirects only to permitted
//!   addresses ([`redirects`]), and don't use a proxy from the
//!   environment (a proxy would resolve names itself). Addresses written as
//!   IP literals never reach a resolver, so [`vet_url`] checks them before
//!   each request.

use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::str::FromStr;
use std::sync::{Arc, PoisonError, RwLock};

use reqwest::Url;
use tokio::net::TcpStream;

use crate::SyncError;

/// A network: an address and how many leading bits of it count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    net: IpAddr,
    prefix: u8,
}

impl Cidr {
    /// `10.0.0.0/8`, `fd00::/8`, or a single address (`192.168.1.5`).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix.trim().parse::<u8>().ok()?)),
            None => (text, None),
        };
        let net =
            IpAddr::from_str(address.trim().trim_start_matches('[').trim_end_matches(']')).ok()?;
        let bits = if net.is_ipv4() { 32 } else { 128 };
        let prefix = prefix.unwrap_or(bits);
        (prefix <= bits).then_some(Self {
            net: canonical(net),
            prefix,
        })
    }

    const fn v4(a: u8, b: u8, c: u8, d: u8, prefix: u8) -> Self {
        Self {
            net: IpAddr::V4(Ipv4Addr::new(a, b, c, d)),
            prefix,
        }
    }

    const fn v6(segments: [u16; 8], prefix: u8) -> Self {
        let [s0, s1, s2, s3, s4, s5, s6, s7] = segments;
        Self {
            net: IpAddr::V6(Ipv6Addr::new(s0, s1, s2, s3, s4, s5, s6, s7)),
            prefix,
        }
    }

    /// Whether `ip` is in this network (IPv4-mapped IPv6 counts as IPv4).
    #[must_use]
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.net, canonical(ip)) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => same_prefix(
                u128::from(u32::from(net)),
                u128::from(u32::from(ip)),
                self.prefix,
                32,
            ),
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                same_prefix(u128::from(net), u128::from(ip), self.prefix, 128)
            }
            _ => false,
        }
    }
}

impl std::fmt::Display for Cidr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.net, self.prefix)
    }
}

/// Whether the first `prefix` of `bits` bits of `a` and `b` agree.
fn same_prefix(a: u128, b: u128, prefix: u8, bits: u32) -> bool {
    let host_bits = bits.saturating_sub(u32::from(prefix).min(bits));
    // Shifting by 128 is "nothing left to compare" (a /0).
    a.checked_shr(host_bits).unwrap_or(0) == b.checked_shr(host_bits).unwrap_or(0)
}

/// IPv4-mapped IPv6 (`::ffff:10.0.0.1`) as the IPv4 address it is.
#[must_use]
pub fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    }
}

/// Addresses that are never the public internet: this machine, private
/// and shared networks, link-local (with the cloud metadata address
/// 169.254.169.254), multicast, broadcast, reserved and documentation
/// ranges, in IPv4 and IPv6.
const NOT_PUBLIC: &[Cidr] = &[
    Cidr::v4(0, 0, 0, 0, 8),                        // "this network", unspecified
    Cidr::v4(10, 0, 0, 0, 8),                       // private
    Cidr::v4(100, 64, 0, 0, 10),                    // carrier-grade NAT
    Cidr::v4(127, 0, 0, 0, 8),                      // loopback
    Cidr::v4(169, 254, 0, 0, 16),                   // link-local, cloud metadata
    Cidr::v4(172, 16, 0, 0, 12),                    // private
    Cidr::v4(192, 0, 0, 0, 24),                     // IETF protocol assignments
    Cidr::v4(192, 0, 2, 0, 24),                     // documentation
    Cidr::v4(192, 88, 99, 0, 24),                   // 6to4 relays (deprecated)
    Cidr::v4(192, 168, 0, 0, 16),                   // private
    Cidr::v4(198, 18, 0, 0, 15),                    // benchmarking
    Cidr::v4(198, 51, 100, 0, 24),                  // documentation
    Cidr::v4(203, 0, 113, 0, 24),                   // documentation
    Cidr::v4(224, 0, 0, 0, 4),                      // multicast
    Cidr::v4(240, 0, 0, 0, 4),                      // reserved, broadcast
    Cidr::v6([0, 0, 0, 0, 0, 0, 0, 0], 96),         // unspecified, loopback, IPv4-compatible
    Cidr::v6([0x64, 0xff9b, 1, 0, 0, 0, 0, 0], 48), // local-use NAT64
    Cidr::v6([0x100, 0, 0, 0, 0, 0, 0, 0], 64),     // discard
    Cidr::v6([0x2001, 0x2, 0, 0, 0, 0, 0, 0], 48),  // benchmarking
    Cidr::v6([0x2001, 0xdb8, 0, 0, 0, 0, 0, 0], 32), // documentation
    Cidr::v6([0x3fff, 0, 0, 0, 0, 0, 0, 0], 20),    // documentation
    Cidr::v6([0xfc00, 0, 0, 0, 0, 0, 0, 0], 7),     // unique local
    Cidr::v6([0xfe80, 0, 0, 0, 0, 0, 0, 0], 10),    // link-local
    Cidr::v6([0xfec0, 0, 0, 0, 0, 0, 0, 0], 10),    // site-local (deprecated)
    Cidr::v6([0xff00, 0, 0, 0, 0, 0, 0, 0], 8),     // multicast
];

/// NAT64's well-known prefix: the IPv4 address in its last 32 bits is
/// what is really reached.
const NAT64: Cidr = Cidr::v6([0x64, 0xff9b, 0, 0, 0, 0, 0, 0], 96);

/// Whether `ip` is on the public internet (see [`NOT_PUBLIC`]).
#[must_use]
pub fn is_public(ip: IpAddr) -> bool {
    let ip = canonical(ip);
    if let IpAddr::V6(v6) = ip
        && NAT64.contains(ip)
    {
        let [.., a, b, c, d] = v6.octets();
        return is_public(IpAddr::V4(Ipv4Addr::new(a, b, c, d)));
    }
    !NOT_PUBLIC.iter().any(|net| net.contains(ip))
}

/// Where connections may go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetPolicy {
    allow_private: bool,
    allowed: Vec<Cidr>,
    blocked: Vec<Cidr>,
    allowed_hosts: Vec<String>,
}

impl Default for NetPolicy {
    fn default() -> Self {
        Self::allow_all()
    }
}

/// A host name as compared: lower case, no trailing dot.
fn normal_host(host: &str) -> String {
    host.trim()
        .trim_end_matches('.')
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase()
}

impl NetPolicy {
    /// Anywhere (the desktop and Android apps).
    #[must_use]
    pub const fn allow_all() -> Self {
        Self {
            allow_private: true,
            allowed: Vec::new(),
            blocked: Vec::new(),
            allowed_hosts: Vec::new(),
        }
    }

    /// Public internet addresses only (a server for other people).
    #[must_use]
    pub const fn public_only() -> Self {
        Self {
            allow_private: false,
            allowed: Vec::new(),
            blocked: Vec::new(),
            allowed_hosts: Vec::new(),
        }
    }

    /// Also allow these networks, even private ones.
    #[must_use]
    pub fn allow_networks(mut self, networks: impl IntoIterator<Item = Cidr>) -> Self {
        self.allowed.extend(networks);
        self
    }

    /// Never these networks, even public ones (and even when allowed above).
    #[must_use]
    pub fn block_networks(mut self, networks: impl IntoIterator<Item = Cidr>) -> Self {
        self.blocked.extend(networks);
        self
    }

    /// Also allow these host names wherever they point: `mail.internal`,
    /// or `*.corp.example` for every name under `corp.example`.
    #[must_use]
    pub fn allow_hosts<S: AsRef<str>>(mut self, hosts: impl IntoIterator<Item = S>) -> Self {
        self.allowed_hosts
            .extend(hosts.into_iter().map(|h| normal_host(h.as_ref())));
        self.allowed_hosts.retain(|h| !h.is_empty());
        self
    }

    /// Whether this policy allows every address (nothing to check).
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.allow_private && self.blocked.is_empty()
    }

    /// Whether private and local addresses are allowed.
    #[must_use]
    pub const fn allows_private(&self) -> bool {
        self.allow_private
    }

    fn host_allowed(&self, host: &str) -> bool {
        let host = normal_host(host);
        self.allowed_hosts.iter().any(|allowed| {
            allowed.strip_prefix("*.").map_or_else(
                || *allowed == host,
                |parent| {
                    host.strip_suffix(parent)
                        .is_some_and(|rest| rest.ends_with('.') && rest.len() > 1)
                },
            )
        })
    }

    /// Whether a connection to `ip`, found for `host`, may be made.
    #[must_use]
    pub fn permits(&self, host: &str, ip: IpAddr) -> bool {
        let ip = canonical(ip);
        if self.blocked.iter().any(|net| net.contains(ip)) {
            return false;
        }
        if self.allow_private || is_public(ip) {
            return true;
        }
        self.allowed.iter().any(|net| net.contains(ip)) || self.host_allowed(host)
    }

    /// The addresses found for `host` that may be used; an error when
    /// there were some and none may.
    ///
    /// # Errors
    /// [`SyncError::Blocked`] when every address is refused.
    pub fn vet(&self, host: &str, found: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, SyncError> {
        let any = !found.is_empty();
        let kept: Vec<SocketAddr> = found
            .into_iter()
            .filter(|a| self.permits(host, a.ip()))
            .collect();
        if any && kept.is_empty() {
            return Err(blocked(host));
        }
        Ok(kept)
    }
}

/// A refusal by the policy, with the reason in the log only.
fn refused(host: &str, why: &str) -> SyncError {
    eprintln!("not connecting to {host}: {why}");
    SyncError::Blocked {
        host: host.to_owned(),
    }
}

fn blocked(host: &str) -> SyncError {
    refused(host, "only addresses the connection policy refuses")
}

static POLICY: RwLock<Option<Arc<NetPolicy>>> = RwLock::new(None);

/// Set where connections may go, for the whole process (the host does
/// this once, at start-up).
pub fn set_policy(policy: NetPolicy) {
    *POLICY.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(policy));
}

/// The policy in force (everything, unless the host set one).
#[must_use]
pub fn policy() -> Arc<NetPolicy> {
    POLICY
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_else(|| Arc::new(NetPolicy::allow_all()))
}

/// Look `host` up once and keep the addresses `policy` permits.
///
/// # Errors
/// [`SyncError::Connect`] when the name can't be found,
/// [`SyncError::Blocked`] when it only points where the policy refuses.
pub async fn resolve_with(
    policy: &NetPolicy,
    host: &str,
    port: u16,
) -> Result<Vec<SocketAddr>, SyncError> {
    let found = tokio::net::lookup_host((host, port))
        .await
        .map(Iterator::collect);
    vetted(policy, host, port, found)
}

/// What a lookup found, as far as `policy` lets it be used. Under a policy
/// that restricts, a name that can't be found and a name that only points
/// somewhere refused give the same error, so people can't tell which
/// internal names exist; the reason goes to the log.
fn vetted(
    policy: &NetPolicy,
    host: &str,
    port: u16,
    found: std::io::Result<Vec<SocketAddr>>,
) -> Result<Vec<SocketAddr>, SyncError> {
    let not_found = "the server name could not be found. Check the spelling";
    match found {
        Err(error) if policy.is_open() => Err(SyncError::Connect {
            host: host.to_owned(),
            port,
            reason: crate::error::connect_reason(&error),
        }),
        Err(error) => Err(refused(host, &format!("the name lookup failed: {error}"))),
        Ok(found) if found.is_empty() && policy.is_open() => Err(SyncError::Connect {
            host: host.to_owned(),
            port,
            reason: not_found.to_owned(),
        }),
        Ok(found) if found.is_empty() => Err(refused(host, "the name has no addresses")),
        Ok(found) => policy.vet(host, found),
    }
}

/// Open a TCP connection to `host` under the process's policy.
///
/// # Errors
/// As [`connect_with`].
pub async fn connect(host: &str, port: u16) -> Result<TcpStream, SyncError> {
    connect_with(&policy(), host, port).await
}

/// Open a TCP connection to `host` under `policy`: one lookup, then the
/// permitted addresses in turn.
///
/// # Errors
/// [`SyncError::Blocked`] for a refused address, [`SyncError::Connect`]
/// when it can't be reached.
pub async fn connect_with(
    policy: &NetPolicy,
    host: &str,
    port: u16,
) -> Result<TcpStream, SyncError> {
    let failed = |e: &std::io::Error| SyncError::Connect {
        host: host.to_owned(),
        port,
        reason: crate::error::connect_reason(e),
    };
    if policy.is_open() {
        return TcpStream::connect((host, port))
            .await
            .map_err(|e| failed(&e));
    }
    let mut last = None;
    for address in resolve_with(policy, host, port).await? {
        match TcpStream::connect(address).await {
            Ok(stream) => return Ok(stream),
            Err(error) => last = Some(error),
        }
    }
    Err(last.map_or_else(|| blocked(host), |e| failed(&e)))
}

/// The address an SMTP client should connect to for `host` (the host name
/// stays for TLS): `None` under an open policy (the name itself, as
/// before), otherwise the first permitted address.
///
/// # Errors
/// As [`resolve_with`].
pub async fn pinned_address(host: &str, port: u16) -> Result<Option<IpAddr>, SyncError> {
    let policy = policy();
    if policy.is_open() {
        return Ok(None);
    }
    let addresses = resolve_with(&policy, host, port).await?;
    Ok(addresses.first().map(SocketAddr::ip))
}

/// Check an address written into a URL as an IP literal (names are
/// checked when they are resolved).
///
/// # Errors
/// [`SyncError::Blocked`] when the policy refuses it.
pub fn vet_url(url: &Url) -> Result<(), SyncError> {
    vet_url_with(&policy(), url)
}

/// [`vet_url`] under `policy`.
///
/// # Errors
/// [`SyncError::Blocked`] when the policy refuses it.
pub fn vet_url_with(policy: &NetPolicy, url: &Url) -> Result<(), SyncError> {
    if policy.is_open() {
        return Ok(());
    }
    // The URL parser writes IP literals out canonically (`0x7f.1` is
    // `127.0.0.1`, IPv6 in brackets).
    let host = url.host_str().unwrap_or_default();
    let Ok(ip) = IpAddr::from_str(host.trim_start_matches('[').trim_end_matches(']')) else {
        return Ok(());
    };
    if policy.permits(host, ip) {
        Ok(())
    } else {
        Err(blocked(host))
    }
}

type Lookup = Arc<
    dyn Fn(String) -> Pin<Box<dyn Future<Output = std::io::Result<Vec<IpAddr>>> + Send>>
        + Send
        + Sync,
>;

/// A DNS resolver for HTTP clients that drops the addresses the policy
/// refuses (the client then connects only to what it returned).
#[derive(Clone)]
pub struct PolicyResolver {
    policy: Arc<NetPolicy>,
    lookup: Option<Lookup>,
}

impl std::fmt::Debug for PolicyResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PolicyResolver")
            .field("policy", &self.policy)
            .finish_non_exhaustive()
    }
}

impl PolicyResolver {
    /// Resolve with the system resolver, filtered by `policy`.
    #[must_use]
    pub fn new(policy: Arc<NetPolicy>) -> Self {
        Self {
            policy,
            lookup: None,
        }
    }

    /// Resolve with `lookup` instead (tests: a name that answers what a
    /// hostile DNS server would).
    #[must_use]
    pub fn with_lookup<F, Fut>(policy: Arc<NetPolicy>, lookup: F) -> Self
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = std::io::Result<Vec<IpAddr>>> + Send + 'static,
    {
        let lookup: Lookup = Arc::new(move |name| Box::pin(lookup(name)));
        Self {
            policy,
            lookup: Some(lookup),
        }
    }
}

impl reqwest::dns::Resolve for PolicyResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        let policy = Arc::clone(&self.policy);
        let lookup = self.lookup.clone();
        Box::pin(async move {
            let found: std::io::Result<Vec<SocketAddr>> = match lookup {
                Some(lookup) => lookup(host.clone())
                    .await
                    .map(|ips| ips.into_iter().map(|ip| SocketAddr::new(ip, 0)).collect()),
                None => tokio::net::lookup_host((host.as_str(), 0))
                    .await
                    .map(Iterator::collect),
            };
            let kept = vetted(&policy, &host, 0, found)?;
            let addresses: reqwest::dns::Addrs = Box::new(kept.into_iter());
            Ok(addresses)
        })
    }
}

/// An HTTP client builder under the process's policy.
pub fn http_client() -> reqwest::ClientBuilder {
    http_client_with(&policy())
}

/// An HTTP client builder under `policy`: as `reqwest` builds it when the
/// policy is open; otherwise resolving through [`PolicyResolver`] and with
/// no proxy from the environment.
pub fn http_client_with(policy: &Arc<NetPolicy>) -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder();
    if policy.is_open() {
        return builder;
    }
    builder
        .no_proxy()
        .dns_resolver(PolicyResolver::new(Arc::clone(policy)))
}

/// Follow at most `max` redirects, and none to a refused IP literal (names
/// go through the resolver).
#[must_use]
pub fn redirects(max: usize) -> reqwest::redirect::Policy {
    let policy = policy();
    if policy.is_open() {
        return reqwest::redirect::Policy::limited(max);
    }
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() > max {
            let error = SyncError::Protocol("the server redirected too many times".to_owned());
            return attempt.error(error);
        }
        match vet_url_with(&policy, attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(error) => attempt.error(error),
        }
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use reqwest::dns::Resolve as _;

    fn ip(text: &str) -> IpAddr {
        IpAddr::from_str(text).unwrap()
    }

    #[test]
    fn private_and_special_ranges_are_not_public() {
        for blocked in [
            "127.0.0.1",
            "127.255.255.254",
            "0.0.0.0",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.255",
            "224.0.0.251",
            "239.255.255.250",
            "255.255.255.255",
            "240.0.0.1",
            "192.0.2.10",
            "198.51.100.7",
            "203.0.113.9",
            "198.18.0.1",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:169.254.169.254",
            "64:ff9b::a9fe:a9fe",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
        ] {
            assert!(!is_public(ip(blocked)), "{blocked} counted as public");
        }
        for public in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "172.32.0.1",
            "100.128.0.1",
            "192.169.0.1",
            "2606:4700:4700::1111",
            "2a00:1450:4001::1",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
        ] {
            assert!(is_public(ip(public)), "{public} counted as private");
        }
    }

    #[test]
    fn networks_are_parsed_and_matched() {
        let net = Cidr::parse("10.20.0.0/16").unwrap();
        assert!(net.contains(ip("10.20.255.1")));
        assert!(net.contains(ip("::ffff:10.20.0.1")));
        assert!(!net.contains(ip("10.21.0.1")));
        assert!(
            Cidr::parse("192.168.1.5")
                .unwrap()
                .contains(ip("192.168.1.5"))
        );
        assert!(
            !Cidr::parse("192.168.1.5")
                .unwrap()
                .contains(ip("192.168.1.6"))
        );
        assert!(Cidr::parse("0.0.0.0/0").unwrap().contains(ip("8.8.8.8")));
        assert!(Cidr::parse("::/0").unwrap().contains(ip("2001:db8::1")));
        assert!(Cidr::parse("fd00::/8").unwrap().contains(ip("fd00:1::2")));
        assert_eq!(Cidr::parse("10.0.0.0/33"), None);
        assert_eq!(Cidr::parse("nonsense"), None);
        assert_eq!(Cidr::parse("10.0.0.0/x"), None);
        assert_eq!(Cidr::parse("10.0.0.0/8").unwrap().to_string(), "10.0.0.0/8");
    }

    #[test]
    fn the_desktop_policy_allows_everything() {
        let desktop = NetPolicy::allow_all();
        assert!(desktop.is_open());
        assert_eq!(NetPolicy::default(), desktop);
        for any in [
            "127.0.0.1",
            "192.168.1.10",
            "169.254.169.254",
            "8.8.8.8",
            "::1",
        ] {
            assert!(desktop.permits("mail.home", ip(any)), "{any}");
        }
        // Nothing is resolved or rewritten under it.
        let url = Url::parse("https://192.168.1.10/dav/").unwrap();
        assert!(vet_url_with(&desktop, &url).is_ok());
    }

    #[test]
    fn the_server_policy_refuses_private_addresses() {
        let server = NetPolicy::public_only();
        assert!(!server.is_open());
        assert!(server.permits("mail.example.com", ip("93.184.216.34")));
        assert!(server.permits("mail.example.com", ip("2606:4700:4700::1111")));
        for private in ["127.0.0.1", "10.0.0.5", "169.254.169.254", "::1", "fd00::5"] {
            assert!(
                !server.permits("mail.example.com", ip(private)),
                "{private}"
            );
        }
        let found = vec![
            SocketAddr::new(ip("10.0.0.5"), 993),
            SocketAddr::new(ip("93.184.216.34"), 993),
        ];
        assert_eq!(
            server.vet("mail.example.com", found).unwrap(),
            vec![SocketAddr::new(ip("93.184.216.34"), 993)]
        );
        let only_private = vec![SocketAddr::new(ip("127.0.0.1"), 993)];
        let error = server.vet("localhost", only_private).unwrap_err();
        assert!(matches!(error, SyncError::Blocked { .. }), "{error:?}");
        assert_eq!(error.kind().as_str(), "connect");
        assert!(!error.is_transient());

        for url in [
            "https://127.0.0.1/",
            "http://169.254.169.254/latest/meta-data/",
            "https://[::1]:8443/",
            "https://[::ffff:10.0.0.1]/",
            "http://0x7f.1/",
        ] {
            let url = Url::parse(url).unwrap();
            assert!(vet_url_with(&server, &url).is_err(), "{url}");
        }
        assert!(vet_url_with(&server, &Url::parse("https://8.8.8.8/").unwrap()).is_ok());
        // Names are left to the resolver.
        assert!(vet_url_with(&server, &Url::parse("https://localhost/").unwrap()).is_ok());
    }

    #[test]
    fn operators_can_allow_or_block_more() {
        let policy = NetPolicy::public_only()
            .allow_networks([Cidr::parse("10.10.0.0/16").unwrap()])
            .allow_hosts(["Mail.Internal.", "*.corp.example"])
            .block_networks([Cidr::parse("8.8.8.0/24").unwrap()]);
        assert!(policy.permits("anything", ip("10.10.3.4")));
        assert!(!policy.permits("anything", ip("10.11.3.4")));
        assert!(policy.permits("mail.internal", ip("192.168.0.9")));
        assert!(policy.permits("imap.corp.example", ip("192.168.0.9")));
        assert!(!policy.permits("corp.example", ip("192.168.0.9")));
        assert!(!policy.permits("evilcorp.example", ip("192.168.0.9")));
        assert!(!policy.permits("anything", ip("8.8.8.8")));
        assert!(policy.permits("anything", ip("8.8.4.4")));
        // Blocking wins even on a policy that otherwise allows all.
        let home = NetPolicy::allow_all().block_networks([Cidr::parse("169.254.0.0/16").unwrap()]);
        assert!(!home.is_open());
        assert!(!home.permits("x", ip("169.254.169.254")));
        assert!(home.permits("x", ip("192.168.1.1")));
    }

    #[tokio::test]
    async fn the_resolver_drops_what_a_rebinding_name_answers() {
        let server = Arc::new(NetPolicy::public_only());
        let rebinding = PolicyResolver::with_lookup(Arc::clone(&server), |_| async {
            Ok(vec![ip("127.0.0.1")])
        });
        let name = reqwest::dns::Name::from_str("rebind.example.com").unwrap();
        let error = rebinding.resolve(name).await.err().expect("refused");
        assert!(error.to_string().contains("rebind.example.com"), "{error}");

        let mixed = PolicyResolver::with_lookup(Arc::clone(&server), |_| async {
            Ok(vec![ip("169.254.169.254"), ip("93.184.216.34")])
        });
        let name = reqwest::dns::Name::from_str("mixed.example.com").unwrap();
        let kept: Vec<SocketAddr> = mixed.resolve(name).await.unwrap().collect();
        assert_eq!(kept, vec![SocketAddr::new(ip("93.184.216.34"), 0)]);

        let desktop = PolicyResolver::with_lookup(Arc::new(NetPolicy::allow_all()), |_| async {
            Ok(vec![ip("192.168.1.10")])
        });
        let name = reqwest::dns::Name::from_str("nas.home").unwrap();
        assert_eq!(desktop.resolve(name).await.unwrap().count(), 1);
    }

    #[tokio::test]
    async fn tcp_connections_to_refused_addresses_are_never_opened() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = NetPolicy::public_only();
        for host in ["127.0.0.1", "localhost"] {
            let error = connect_with(&server, host, port).await.unwrap_err();
            assert!(
                matches!(error, SyncError::Blocked { .. }),
                "{host}: {error:?}"
            );
        }
        // Nothing reached the listener.
        let accepted =
            tokio::time::timeout(std::time::Duration::from_millis(200), listener.accept()).await;
        assert!(accepted.is_err(), "a connection was made");

        // The desktop connects as before; so does an allowed network.
        assert!(
            connect_with(&NetPolicy::allow_all(), "127.0.0.1", port)
                .await
                .is_ok()
        );
        let allowed =
            NetPolicy::public_only().allow_networks([Cidr::parse("127.0.0.0/8").unwrap()]);
        assert!(connect_with(&allowed, "127.0.0.1", port).await.is_ok());
    }

    #[tokio::test]
    async fn http_clients_refuse_private_targets_by_name_literal_and_redirect() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = Arc::new(NetPolicy::public_only());
        let client = http_client_with(&server).build().unwrap();
        // By name: the resolver refuses it.
        let by_name = client
            .get(format!("http://localhost:{port}/"))
            .send()
            .await
            .unwrap_err();
        assert!(by_name.is_connect() || by_name.is_request(), "{by_name:?}");
        // As a literal: checked before the request.
        let literal = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
        assert!(vet_url_with(&server, &literal).is_err());
        let accepted =
            tokio::time::timeout(std::time::Duration::from_millis(200), listener.accept()).await;
        assert!(accepted.is_err(), "a connection was made");

        // The desktop's client reaches it.
        let desktop = http_client_with(&Arc::new(NetPolicy::allow_all()))
            .build()
            .unwrap();
        let serve = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = [0u8; 1024];
            let _ = socket.read(&mut buffer).await.unwrap();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await
                .unwrap();
        });
        let answer = desktop
            .get(format!("http://127.0.0.1:{port}/"))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 200);
        serve.await.unwrap();
    }

    #[tokio::test]
    async fn unknown_and_refused_names_look_the_same_on_a_server() {
        let server = NetPolicy::public_only();
        let missing = vetted(
            &server,
            "db.internal",
            993,
            Err(std::io::Error::other("No such host is known.")),
        )
        .unwrap_err();
        let private = vetted(
            &server,
            "db.internal",
            993,
            Ok(vec![SocketAddr::new(ip("10.0.0.7"), 993)]),
        )
        .unwrap_err();
        let empty = vetted(&server, "db.internal", 993, Ok(Vec::new())).unwrap_err();
        assert_eq!(missing.to_string(), private.to_string());
        assert_eq!(empty.to_string(), private.to_string());
        assert_eq!(missing.kind(), private.kind());
        assert!(!private.to_string().contains("private"), "{private}");
        let error = resolve_with(&server, "no-such-host.invalid", 993)
            .await
            .unwrap_err();
        assert!(matches!(error, SyncError::Blocked { .. }), "{error:?}");

        // The desktop still says what went wrong.
        let desktop = vetted(
            &NetPolicy::allow_all(),
            "mail.exmaple.com",
            993,
            Err(std::io::Error::other("No such host is known.")),
        )
        .unwrap_err();
        assert!(
            desktop.to_string().contains("could not be found"),
            "{desktop}"
        );
    }
}
