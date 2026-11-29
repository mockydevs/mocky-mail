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
docker run --rm mocky-mail-server generate-master-key   # keep this safe (below)
docker run -d --name mocky-mail -p 127.0.0.1:8080:8080 \
  -v mocky-mail-data:/data \
  -e MOCKY_SERVER_MASTER_KEY='…' \
  -e MOCKY_SERVER_PUBLIC_URL=https://mail.example.com \
  -e MOCKY_SERVER_TRUST_PROXY=true \
  mocky-mail-server
docker exec mocky-mail /app/mocky-mail-server invite you@example.com
```

Open the invitation link it prints. `packaging/server/docker-compose.yml`
is a fuller example (read-only container, no capabilities, Traefik labels).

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
| `MOCKY_SERVER_MASTER_KEY` | (required) | 32 random bytes, base64. The server refuses to start without it. |
| `MOCKY_SERVER_MASTER_KEY_FILE` | | Read the key from a file instead (Docker or Kubernetes secrets). |
| `MOCKY_SERVER_PUBLIC_URL` | `http://localhost:8080` | The address people open. Origins are checked against it; the OAuth redirect address is made from it. Use https in production. |
| `MOCKY_SERVER_BIND` | `0.0.0.0:8080` | Where to listen. |
| `MOCKY_SERVER_DATA` | `data` | Users, sessions and everyone's mail. |
| `MOCKY_SERVER_WEB_DIR` | `web` | The web build (`apps/desktop/dist-web`). |
| `MOCKY_SERVER_REGISTRATION` | `invite` | `open` (anyone who can reach it), `invite` (with a link from `invite`), or `closed`. |
| `MOCKY_SERVER_MAX_USERS` | `100` | Registration stops at this many accounts. |
| `MOCKY_SERVER_SESSION_HOURS` | `168` | Longest a sign-in lasts. |
| `MOCKY_SERVER_SESSION_IDLE_MINUTES` | `480` | A sign-in unused this long ends. |
| `MOCKY_SERVER_STOP_AFTER_HOURS` | `72` | A user's sync and sending stop after this long with nobody signed in using them; they start again at the next sign-in. |
| `MOCKY_SERVER_MAX_UPLOAD_MB` | `100` | Largest upload (attachments, imports); the desktop's attachment limit. |
| `MOCKY_SERVER_HSTS` | on for https | Send `Strict-Transport-Security`. |
| `MOCKY_SERVER_TRUST_PROXY` | `false` | Take the client's address from the last `X-Forwarded-For` entry (for rate limits). Turn on only behind a proxy that sets it. |
| `MOCKY_MAIL_GOOGLE_CLIENT_ID`, `MOCKY_MAIL_GOOGLE_CLIENT_SECRET` | | Google sign-in (a **web** client). |
| `MOCKY_MAIL_MS_CLIENT_ID`, `MOCKY_MAIL_MS_CLIENT_SECRET` | | Microsoft sign-in (a **web** platform redirect). |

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

`/data/server.db` (users, sessions, invitations; SQLite in WAL mode) and
`/data/users/<user-id>/` (each user's mail database `mail/mail.db`, the
encrypted `secrets.json`, temporary uploads and downloads). Mail itself is
also on the mail servers; what only this server holds is local contacts,
calendars and tasks, rules, settings and the outbox. Stop the container (or
use `sqlite3 .backup`) for a consistent copy.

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
- set `X-Forwarded-For` (then set `MOCKY_SERVER_TRUST_PROXY=true`), and not
  let clients' own `X-Forwarded-For` through unchanged as the last entry;
- allow request bodies of at least `MOCKY_SERVER_MAX_UPLOAD_MB` plus 1 MB;
- not cache `/api/` (the server sends `Cache-Control: no-store`).

**Coolify**: add the repository as a Dockerfile application with
`packaging/server/Dockerfile`, port 8080, a persistent volume on `/data`,
the variables above (the master key as a secret), and your domain; Coolify's
Traefik terminates TLS and passes WebSockets by default. Health check path
`/healthz`.

Session cookies are `Secure`; browsers accept them on `http://localhost`
for testing, but anything else must be https.

## Security model, briefly

- Server accounts: Argon2id password hashes (19 MiB, 2 passes), at least
  10 characters; optional TOTP (RFC 6238) with 10 single-use recovery codes.
- Sign-in is rate limited per account (5 tries) and per client address (20
  tries), then locked out for 30 seconds, doubling to an hour.
- Sessions: a random 256-bit id in an `HttpOnly; Secure; SameSite=Strict`
  cookie (`__Host-` prefixed on https), stored only as a SHA-256 hash, with
  an absolute lifetime and an idle timeout. A new id at every sign-in, after
  the TOTP step and on password change (which ends every other session).
- CSRF: every request that changes something carries the session's token in
  `X-CSRF-Token`; requests whose `Origin` isn't the public URL's are refused;
  commands accept only JSON. The event WebSocket checks the `Origin` and the
  cookie.
- Every answer carries a strict Content-Security-Policy (the desktop app's,
  with the server's own WebSocket), `X-Content-Type-Options: nosniff`,
  `Referrer-Policy: no-referrer`, a restrictive `Permissions-Policy`,
  `X-Frame-Options: SAMEORIGIN`, and HSTS on https.
- Each user's mail runs in its own mail-app instance with its own database,
  folder and secrets; the browser can run only an allowlist of commands
  (`apps/server/src/allowlist.rs`), and none that read a path on the server.
- Downloads are one-time, 10-minute tokens usable only by the user's own
  session, sent as `application/octet-stream` attachments.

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
- One server process; there is no clustering.
