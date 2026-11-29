# Mocky Mail in the browser (mocky-mail-server)

`mocky-mail-server` runs Mocky Mail for several people on one server and
serves the interface to their browsers. It runs the same application layer
as the desktop app (`crates/mail-app`): each user gets their own mail
database, their own sync, outbox, calendar and contacts workers, and keeps
syncing and sending after they close the tab.

The server has accounts of its own (an email address and a password, with
optional two-step sign-in); inside, each person adds their mail accounts
exactly as on the desktop.

See [server-threat-model.md](server-threat-model.md) for what it protects
against and what it doesn't.

## Quick start (Docker)

```bash
docker build -f packaging/server/Dockerfile -t mocky-mail-server .
mkdir -p secrets && chmod 700 secrets
docker run --rm mocky-mail-server generate-master-key > secrets/master_key   # keep a copy safe (below)
sudo chown 10001 secrets/master_key && sudo chmod 400 secrets/master_key
docker run -d --name mocky-mail -p 127.0.0.1:8080:8080 \
  -v mocky-mail-data:/data \
  -v "$PWD/secrets/master_key:/run/secrets/master_key:ro" \
  -e MOCKY_SERVER_MASTER_KEY_FILE=/run/secrets/master_key \
  -e MOCKY_SERVER_PUBLIC_URL=https://mail.example.com \
  -e MOCKY_SERVER_TRUSTED_PROXIES=172.17.0.1 \
  mocky-mail-server
docker exec mocky-mail /app/mocky-mail-server invite you@example.com
```

Here a proxy on the host reaches the container through Docker's port
mapping, so connections come from the bridge's gateway (`172.17.0.1`; check
with `docker network inspect bridge`).

Open the invitation link it prints. `packaging/server/docker-compose.yml`
is a fuller example (read-only container, no capabilities, the master key
as a Docker secret, Traefik labels).

The image is two build stages (Node 24 builds the interface with
`npm run build:web`, Rust 1.95 builds the server) and a `debian:bookworm-slim`
image running as the unprivileged user `mocky` (uid 10001), with `/data` as
its volume and port 8080.

## Without Docker

```bash
cargo build --release -p mocky-mail-server
cd apps/desktop && npm ci && npm run build:web && cd ../..
export MOCKY_SERVER_MASTER_KEY="$(target/release/mocky-mail-server generate-master-key)"
MOCKY_SERVER_WEB_DIR=apps/desktop/dist-web target/release/mocky-mail-server
```

For working on the interface, `npm run dev:web` (port 1421) passes `/api`
and `/oauth` to a server on port 8080; set
`MOCKY_SERVER_PUBLIC_URL=http://localhost:1421` on that server so the
origin checks accept the dev page.

## Commands

| Command | What it does |
| --- | --- |
| `mocky-mail-server [serve] [--config FILE]` | Run the server. |
| `mocky-mail-server invite EMAIL [--days N]` | Make a one-time invitation link for that address (7 days). |
| `mocky-mail-server reset-totp EMAIL` | Turn off two-step sign-in for someone who lost their phone and recovery codes; ends their sessions. |
| `mocky-mail-server generate-master-key` | Print a new random master key. |

`invite` and `reset-totp` work on the same data folder as the running
server (run them in the container, or with the same settings).

## Settings

Environment variables; a TOML file given with `--config` can set the same
things (lower-case names without the `MOCKY_SERVER_` prefix, for example
`public_url = "https://mail.example.com"`, `google_client_id = "…"`).
Environment variables win.

| Variable | Default | Meaning |
| --- | --- | --- |
| `MOCKY_SERVER_MASTER_KEY` | (required) | 32 random bytes, base64. The server refuses to start without it (or the file below). |
| `MOCKY_SERVER_MASTER_KEY_FILE` | | Read the key from a file instead: a Docker or Kubernetes secret. Preferred, since environment variables show in `docker inspect` and process listings. |
| `MOCKY_SERVER_PUBLIC_URL` | `http://localhost:8080` | The address people open. Origins are checked against it; the OAuth redirect address is made from it. Use https in production. |
| `MOCKY_SERVER_BIND` | `0.0.0.0:8080` | Where to listen. |
| `MOCKY_SERVER_DATA` | `data` | Users' folders (everyone's mail) and, by default, the server's database. |
| `MOCKY_SERVER_DB` | `<data>/server.db` | The server's own database (users, sessions, invitations). Put it on another volume to keep sign-in working if users' mail fills `/data`. |
| `MOCKY_SERVER_WEB_DIR` | `web` | The web build (`apps/desktop/dist-web`). |
| `MOCKY_SERVER_REGISTRATION` | `invite` | `open` (anyone who can reach it), `invite` (with a link from `invite`), or `closed`. |
| `MOCKY_SERVER_MAX_USERS` | `100` | Registration stops at this many accounts. |
| `MOCKY_SERVER_SESSION_HOURS` | `168` | Longest a sign-in lasts. |
| `MOCKY_SERVER_SESSION_IDLE_MINUTES` | `480` | A sign-in unused this long ends. |
| `MOCKY_SERVER_STOP_AFTER_HOURS` | `72` | A user's sync and sending stop after this long with nobody signed in using them; they start again at the next sign-in. |
| `MOCKY_SERVER_MAX_UPLOAD_MB` | `100` | Largest upload (attachments, imports); the desktop's attachment limit. |
| `MOCKY_SERVER_HSTS` | on for https | Send `Strict-Transport-Security`. |
| `MOCKY_SERVER_TRUSTED_PROXIES` | (none) | The reverse proxy's addresses or networks (`10.0.1.0/24, 172.18.0.5`). `X-Forwarded-For` is believed only on connections from them (see [Reverse proxy](#reverse-proxy-and-tls)). With none, every client is the address that connected. |
| `MOCKY_SERVER_PROXY_HOPS` | `1` | How many proxies in a row may be in front (a CDN before Traefik: `2`, with the CDN's networks in the list above). |
| `MOCKY_SERVER_ALLOW_PRIVATE_HOSTS` | (none) | Mail servers people may add on private or local networks: `true` for all, or networks and host names (`10.8.0.0/16, mail.internal, *.corp.example`). By default only public internet addresses are reached (see [Connections from the server](#connections-from-the-server)). |
| `MOCKY_SERVER_BLOCKED_NETWORKS` | (none) | Networks never connected to, even public ones, on top of the rules above. |
| `MOCKY_SERVER_USER_QUOTA_MB` | `5120` | Space each user may use here (mail, uploads, downloads waiting). `0`: no limit. |
| `MOCKY_SERVER_MAX_ACCOUNTS_PER_USER` | `20` | Mail accounts one user may add. |
| `MOCKY_SERVER_MAX_SESSIONS_PER_USER` | `10` | Sign-ins (browsers) one user may have; a new one ends the least recently used. Half sign-ins waiting for the two-step code count separately (five at most) and never end a full one. |
| `MOCKY_SERVER_MAX_SOCKETS_PER_USER` | `5` | Open tabs (event connections) one user may have. |
| `MOCKY_SERVER_MAX_UPLOADS_PER_SESSION` | `2` | Uploads one browser may send at once. |
| `MOCKY_SERVER_MAX_UPLOADS_IN_FLIGHT_MB` | `1024` | Upload data being received at once, everyone together; past it uploads are refused (503) until others finish. |
| `MOCKY_SERVER_MAX_RUNNING_USERS` | `50` | Users whose mail (sync, sending, a database and two threads each) runs at once. A user who needs theirs started takes the place of the least recently used one with no tab open and nothing done for a minute; if there is none, they are asked to try again shortly (503). |
| `MOCKY_MAIL_GOOGLE_CLIENT_ID`, `MOCKY_MAIL_GOOGLE_CLIENT_SECRET` | | Google sign-in (a **web** client). |
| `MOCKY_MAIL_MS_CLIENT_ID`, `MOCKY_MAIL_MS_CLIENT_SECRET` | | Microsoft sign-in (a **web** platform redirect). |

In the TOML file, list settings may be strings or arrays
(`allow_private_hosts = ["10.8.0.0/16", "mail.internal"]`,
`trusted_proxies = "10.0.1.0/24"`), and `allow_private_hosts = true`
works too.

`MOCKY_SERVER_TRUST_PROXY` from earlier versions is gone: a server that has
it set to true refuses to start and says to set
`MOCKY_SERVER_TRUSTED_PROXIES` instead.

The desktop build's OAuth client ids are never used by the server, even if
they were set when it was compiled: the server uses only what these
variables give.

## Back up the master key

Every user's saved sign-ins (mail account passwords, Google and Microsoft
refresh tokens, the key that protects their imported S/MIME and OpenPGP
keys, their TOTP secret) are encrypted with a per-user key, and those keys
are encrypted with the master key. **Lose the master key and none of that
can be read again**: people keep their server accounts but must add every
mail account again. Keep a copy somewhere other than the server (a password
manager or a sealed envelope), and don't store it in the same backup as
`/data`: together they decrypt everything.

There is no key rotation yet; changing `MOCKY_SERVER_MASTER_KEY` makes
existing users' mail fail to open (logged as "data key doesn't open").

## Back up the data

`/data/server.db` (users, sessions, invitations; SQLite in WAL mode; or
wherever `MOCKY_SERVER_DB` puts it) and `/data/users/<user-id>/` (each
user's mail database `mail/mail.db`, the encrypted `secrets.json`,
temporary uploads and downloads). Mail itself is also on the mail servers;
what only this server holds is local contacts, calendars and tasks, rules,
settings and the outbox. Stop the container (or use `sqlite3 .backup`) for
a consistent copy.

## Disk space

Put `/data` on a volume of its own with room to grow: up to
`MOCKY_SERVER_MAX_USERS` × `MOCKY_SERVER_USER_QUOTA_MB`, plus headroom for
SQLite's write-ahead logs. A user's uploads stop at their quota and a save
or export that would pass it isn't offered, but mail synced from their
servers keeps arriving (it is checked only at those points), so watch the
volume. If it can fill up, give `MOCKY_SERVER_DB` a path on a different
volume, so sign-in keeps working.

## Connections from the server

People type the addresses of their mail servers (IMAP, SMTP, ManageSieve,
CalDAV and CardDAV, Exchange) and the server connects to them, as do
Autodiscover, the security key directory (WKD) and Google and Microsoft.
Without a limit that would let anyone with an account reach what the server
itself can: services on the server, the cloud provider's metadata address
(169.254.169.254), the private network behind it.

So the server connects only to public internet addresses. Refused: this
machine (127.0.0.0/8, ::1), unspecified (0.0.0.0, ::), private networks
(10/8, 172.16/12, 192.168/16, fc00::/7), link-local (169.254/16, fe80::/10),
carrier-grade NAT (100.64/10), multicast, broadcast and reserved ranges,
documentation and benchmarking ranges, and IPv4 addresses written as IPv6
(`::ffff:10.0.0.1`, NAT64). A name is looked up once and the connection
made to the address that was checked, so a name can't point somewhere
public when checked and somewhere private when used; certificates are still
checked against the name. HTTP clients don't use a proxy from the
environment (`HTTPS_PROXY`), since a proxy would look names up itself.

If people here use a mail server on your own network, allow it:

```bash
MOCKY_SERVER_ALLOW_PRIVATE_HOSTS="10.8.0.0/16, mail.internal"   # these only
MOCKY_SERVER_ALLOW_PRIVATE_HOSTS=true                           # everything (trusted users only)
```

A refused or failed connection shows the person only "Couldn't connect to
that server."; the server's log has the reason (host, port, TLS or the
policy), so the server can't be used to map what it can reach. Elsewhere
(sync status, for example) a name that doesn't exist and a name that
points somewhere refused read the same, "couldn't connect to <host>", so
nobody can tell which internal names exist. The desktop
and Android apps have no such limit: they connect wherever their user asks,
home and office servers included.

## Google and Microsoft sign-in

The desktop app signs in through a port on the computer; the server sends
the browser to the provider and back to `<public URL>/oauth/callback`. You
need web clients registered for that address:

- **Google** (Google Cloud console › APIs & Services › Credentials): an
  OAuth client of type *Web application*, with the authorised redirect URI
  `https://mail.example.com/oauth/callback`. Enable the Gmail API scope
  `https://mail.google.com/` on the consent screen, and for calendar,
  contacts and tasks the same scopes as in [oauth-setup.md](oauth-setup.md).
  Set `MOCKY_MAIL_GOOGLE_CLIENT_ID` and `MOCKY_MAIL_GOOGLE_CLIENT_SECRET`.
- **Microsoft** (Entra admin centre › App registrations): add a *Web*
  platform with the redirect URI `https://mail.example.com/oauth/callback`
  and a client secret; API permissions `IMAP.AccessAsUser.All`, `SMTP.Send`,
  `offline_access`, `openid`, `email`, and for calendar and contacts the
  Graph permissions in [oauth-setup.md](oauth-setup.md). Set
  `MOCKY_MAIL_MS_CLIENT_ID` and `MOCKY_MAIL_MS_CLIENT_SECRET`.

The redirect URI must match `MOCKY_SERVER_PUBLIC_URL` exactly (scheme,
host, port). When signing in, the interface opens a small window; pop-ups
must be allowed for the site.

## Reverse proxy and TLS

Run it behind a proxy that ends TLS (Traefik, Caddy, nginx; Coolify uses
Traefik). The proxy must:

- pass WebSocket upgrades on `/api/events`;
- add the client's address to `X-Forwarded-For` (all of these do);
- allow request bodies of at least `MOCKY_SERVER_MAX_UPLOAD_MB` plus 1 MB;
- not cache `/api/` (the server sends `Cache-Control: no-store`).

**Which client address counts.** Rate limits need each person's address.
The server believes `X-Forwarded-For` only on a connection that comes from
an address in `MOCKY_SERVER_TRUSTED_PROXIES`, and then takes the right-most
entry that isn't a trusted proxy (at most `MOCKY_SERVER_PROXY_HOPS` entries
back): the one your proxy added, not one a client wrote in front of it.
From anywhere else the header is ignored. With nothing listed, everyone
behind the proxy appears as the proxy, so they share one per-address limit
(per-account limits still apply separately).

For Traefik or Coolify in Docker, list the network the proxy and the server
share:

```bash
docker network inspect coolify --format '{{range .IPAM.Config}}{{.Subnet}}{{end}}'
# 10.0.1.0/24
MOCKY_SERVER_TRUSTED_PROXIES=10.0.1.0/24
```

With a CDN in front (Cloudflare and then Traefik), also list the CDN's
published networks and set `MOCKY_SERVER_PROXY_HOPS=2`.

**Keep the server on a network of its own with the proxy.** Every address
in `MOCKY_SERVER_TRUSTED_PROXIES` is believed when it says who the client
is, so any other container on that network could claim to be anyone and
dodge the per-address limits. Give the server and the proxy a dedicated
Docker network (in Coolify, a network for this application that only the
proxy joins), or list just the proxy's own address instead of the subnet.

**Coolify**: add the repository as a Dockerfile application with
`packaging/server/Dockerfile`, port 8080, a persistent volume on `/data`,
the variables above (the master key as a secret file:
`MOCKY_SERVER_MASTER_KEY_FILE`, or Coolify's secret variable), the proxy
network in `MOCKY_SERVER_TRUSTED_PROXIES`, and your domain; Coolify's
Traefik terminates TLS and passes WebSockets by default. Health check path
`/healthz`.

**What ends up in logs.** The server writes no request log. Invitation
links carry their code after `#`, which browsers never send, so it isn't in
any proxy's access log either. Download links (`/api/download/<token>`) do
appear in a proxy's log, but each works once, for ten minutes, and only
with the session cookie of the browser that made it.

Session cookies are `Secure`; browsers accept them on `http://localhost`
for testing, but anything else must be https.

## Security model, briefly

- Server accounts: Argon2id password hashes (19 MiB, 2 passes), at least
  10 characters; optional TOTP (RFC 6238) with 10 single-use recovery codes.
  Turning TOTP on or off needs the password.
- Sign-in is rate limited per account, whatever the address (5 tries, then
  30 seconds doubling to at most 15 minutes, so a stranger can't lock the
  owner out for long), and per client address across accounts (20 tries,
  then up to an hour). Attempts count from when they start, so many sent at
  once don't all get checked. Password hashing runs at most twice the
  processor count at once; beyond that sign-ins are refused ("Too many
  sign-in attempts, try again shortly.") rather than queued. Unknown
  addresses are checked against a dummy hash of the same cost.
- Sessions: a random 256-bit id in an `HttpOnly; Secure; SameSite=Strict`
  cookie (`__Host-` prefixed on https), stored only as a SHA-256 hash, with
  an absolute lifetime and an idle timeout. A new id at every sign-in, after
  the TOTP step and on password change (which ends every other session).
- CSRF: every request that changes something carries the session's token in
  `X-CSRF-Token`; requests whose `Origin` isn't the public URL's are refused;
  commands accept only JSON. The event WebSocket checks the `Origin` and the
  cookie.
- Google and Microsoft sign-in finishes only in the browser that started
  it: `/oauth/start` gives that window a cookie of its own
  (`__Host-mocky_oauth`, SameSite=Lax, five minutes) and the callback needs
  it, with the session that started the sign-in still signed in.
- Every answer carries a strict Content-Security-Policy (the desktop app's,
  with the server's own WebSocket), `X-Content-Type-Options: nosniff`,
  `Referrer-Policy: no-referrer`, a restrictive `Permissions-Policy`,
  `X-Frame-Options: SAMEORIGIN`, and HSTS on https.
- Each user's mail runs in its own mail-app instance with its own database,
  folder and secrets; the browser can run only an allowlist of commands
  (`apps/server/src/allowlist.rs`), and none that read a path on the server.
  Connections go only to public addresses unless allowed
  ([above](#connections-from-the-server)).
- Downloads are one-time, 10-minute tokens usable only by the session that
  made them, sent as `application/octet-stream` attachments.
- Quotas per user (space, mail accounts, sign-ins, tabs, uploads) and for
  the server (uploads being received, users running at once): see
  [Settings](#settings).

## Limits and differences from the desktop app

- No tray, start at login, updates or automation (the command line and MCP
  server): those belong to a computer.
- Pop-out compose and "open in new window" open browser tabs.
- File pickers are the browser's; saves are downloads; "Open" on an
  attachment downloads it.
- Notifications: the browser shows one for new mail only if notifications
  are already allowed for the site.
- A user's sync stops after `MOCKY_SERVER_STOP_AFTER_HOURS` without use and
  after a server restart, until they sign in again; messages waiting in
  their Outbox wait too.
- Uploads are limited to `MOCKY_SERVER_MAX_UPLOAD_MB` (an Outlook `.pst`
  larger than that can't be imported here).
- Mail servers on private or local networks (a home server, an office
  server reached over a VPN) work only where the operator allows them
  (`MOCKY_SERVER_ALLOW_PRIVATE_HOSTS`).
- With more people than `MOCKY_SERVER_MAX_RUNNING_USERS` active, the sync
  of someone with no tab open may stop until they come back.
- One server process; there is no clustering.
