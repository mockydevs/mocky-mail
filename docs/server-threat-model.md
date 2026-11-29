# Threat model: Mocky Mail in the browser

This covers `mocky-mail-server` (`apps/server`) and the web build of the
interface. The desktop and Android apps keep everything on the device; the
browser version moves mail, and the means to reach it, onto a server, which
changes who can get at it.

## Assets

1. **Mail and what goes with it**: each user's local copy of their messages,
   contacts, calendars, tasks, rules, drafts and outbox (`users/<id>/mail`).
2. **Mail account credentials**: IMAP/SMTP and Exchange passwords, Google
   and Microsoft refresh tokens, the vault key protecting imported S/MIME
   and OpenPGP private keys. These reach far beyond this server.
3. **Server accounts and sessions**: passwords (hashed), TOTP secrets,
   recovery codes, session ids, CSRF tokens.
4. **The master key**, which unlocks (2) and the TOTP secrets.

## Attackers

- **The internet**: anyone who can reach the server, guessing passwords,
  scanning for bugs, or luring a signed-in user to a hostile page (CSRF,
  clickjacking) or a hostile email (XSS through mail content).
- **Other users** of the same server: signed in legitimately, trying to read
  or change someone else's mail, events, uploads or downloads.
- **The operator**: whoever runs the server or its host, and anyone who
  steals its disks or backups.
- **A network attacker** between the browser and the server, or the server
  and mail providers.

## Mitigations implemented

**Against the internet**

- Argon2id password hashing. An address with no account is checked against
  a dummy hash made at start-up with the same parameters, so the answer
  takes as long as for a real account; the message is the same for both.
- Rate limits per account (whatever the address: 5 free tries, then 30
  seconds doubling to at most 15 minutes) and per client address across
  accounts (20 free tries, doubling to an hour). An attempt is counted when
  it starts, before its password is checked: attempts under way use up the
  free tries, so a burst sent at once gets at most the free tries and the
  one that locks checked, then one at a time. Registration is rate limited
  per address; registration is `invite` by default, invitations
  single-use, bound to one address, expiring, stored hashed.
- Password hashing is bounded: at most twice the processor count at once;
  a sign-in that can't get a turn within two seconds is answered 429
  rather than queued, so a flood can't pile up memory and threads. The
  turn is held by the hashing itself, so a client that disconnects
  mid-check doesn't free it while Argon2 keeps running, and an attempt
  given up that way counts as a failure.
- The client address for those limits comes from `X-Forwarded-For` only on
  connections from `MOCKY_SERVER_TRUSTED_PROXIES` (none by default), taking
  the right-most entry that isn't a trusted proxy; IPv6 clients count by
  /64.
- Optional TOTP with replay protection (each time step once) and single-use
  hashed recovery codes; the password step gives only a 5-minute half
  session that can run nothing. Turning TOTP on or off needs the password.
- Sessions: 256-bit random ids, stored hashed, `HttpOnly; Secure;
  SameSite=Strict` (and `__Host-` on https), absolute and idle expiry,
  rotation on sign-in, on the TOTP step and on password change; at most
  `MOCKY_SERVER_MAX_SESSIONS_PER_USER` per user (the least recently used
  ends). Half sessions (password right, code to come) are capped on
  their own (five), so the password alone can't push out the owner's
  sessions.
- CSRF: per-session token in `X-CSRF-Token` for every change, compared in
  constant time; `Origin` checked on every change and on the WebSocket;
  commands accept only `application/json`.
- Clickjacking: `frame-ancestors 'self'` and `X-Frame-Options: SAMEORIGIN`.
- XSS: the interface's existing defences (HTML mail cleaned in Rust, shown
  in a sandboxed iframe with its own CSP, no `dangerouslySetInnerHTML`), plus
  a strict page CSP (`script-src 'self'`, `object-src 'none'`,
  `base-uri 'none'`, `form-action 'none'`), `nosniff`, `no-referrer`. The
  server's own small pages (the sign-in window) HTML-escape what they show.
- An allowlist of commands; anything that reads a server path
  (`read_message_file`, `import_message_file`, `import_opened_file`), touches
  process-wide state (`take_mailto`, `take_opened_files`), the automation
  channel, updates or host windows is refused, with a test that every new
  command is classified.
- Server-side request forgery: users name the hosts the server connects to
  (IMAP, SMTP, ManageSieve, CalDAV/CardDAV, Exchange and Autodiscover with
  its plain-HTTP probe, WKD, Google and Graph links). Every such connection
  goes through one policy in `mail-sync` (`net.rs`): loopback, unspecified,
  private, link-local (with 169.254.169.254), CGNAT, ULA, multicast,
  broadcast, reserved, documentation and benchmarking addresses, and IPv4
  written as IPv6 (mapped, NAT64), are refused unless the operator allows
  them (`MOCKY_SERVER_ALLOW_PRIVATE_HOSTS`). A name is resolved once and the
  vetted address connected to, so DNS rebinding can't swap one in; HTTP
  clients resolve through the same filter, check IP literals before each
  request and each redirect, and ignore proxies from the environment. Users
  see one message for any failed connection ("Couldn't connect to that
  server."); the reason goes to the server's log, so the server isn't a
  port scanner with readable answers.
- Uploads are size-limited, named safely, kept per user and per session and
  removed after a day (for every user, running or not); downloads are
  served as `application/octet-stream` with `Content-Disposition:
  attachment` and `nosniff`.
- OAuth: PKCE (S256) and a 256-bit `state`; `/oauth/start` gives the window
  it sends to the provider a cookie of its own (`__Host-mocky_oauth`, 256
  bits, `HttpOnly; Secure; SameSite=Lax`, five minutes), and the callback
  hands the code over only with that cookie (compared in constant time) and
  while the session that started the sign-in is signed in. A `state` alone
  isn't enough, so a sign-in someone else started can't be finished in your
  browser to give them your mailbox. The code goes only to the command
  waiting in that session and is exchanged on the server; sign-ins expire
  after 5 minutes and are used once.
- Denial of service by a signed-in user is bounded by quotas: disk space
  (`MOCKY_SERVER_USER_QUOTA_MB`, checked on uploads and on saves and
  exports), mail accounts, sign-ins, event sockets, uploads at once per
  session and upload bytes in flight for everyone, and how many users' mail
  runs at once (the least recently used idle one is stopped to make room).
  Limits are checked and counted in one step (the user limit inside the
  insert, sockets and uploads with atomic counters or a lock), so requests
  sent at once can't pass them together.
- Secrets stay out of logs: the server writes no request log; invitation
  codes travel in the link's fragment, which browsers don't send; download
  tokens work once, for ten minutes, and only for the session that made
  them. The master key can come from a file (`MOCKY_SERVER_MASTER_KEY_FILE`,
  a Docker secret in the compose example) rather than the environment.

**Against other users**

- One mail-app instance per user: own database, own folder
  (`users/<random id>/`), own secret store, own event channel, own runtime.
- Every request's user comes from its session; command arguments can't name
  another user. Account, message and contact ids are random 128-bit values
  in the user's own database.
- Upload queues are per user and per session; download tokens are checked
  against the session that made them (another session's token looks like
  none).
- Events go only to the user's own WebSocket subscribers.
- Tests cover each of these (`apps/server/tests/web.rs`).

**Against the operator and stolen disks or backups**

- Mail credentials and TOTP secrets are encrypted (AES-256-GCM) with a
  per-user data key, bound to the user id and the entry's name; data keys
  are wrapped with the master key, bound to the user id. A copy of `/data`
  without the master key reveals no credentials.
- Session ids, invitation and recovery codes are stored as SHA-256 hashes;
  passwords as Argon2id.

**Against a network attacker**

- HSTS on https; Secure cookies; mail-app's own TLS rules for IMAP, SMTP,
  EWS and the providers (as on the desktop).

## Residual risks

- **The operator can read everything while it is in use.** The server holds
  the master key and decrypts a user's data key whenever their mail runs
  (from sign-in until `MOCKY_SERVER_STOP_AFTER_HOURS` after last use). Whoever
  controls the process or its memory can read mail and use the stored
  credentials. Mail stored locally (`mail.db`) is **not** encrypted at rest
  by the server; use disk encryption. This is a hosted service: users must
  trust the operator as they trust a webmail provider.
- **The master key decrypts all stored secrets.** With `/data` and the key
  together (for example a backup holding both, or the environment of the
  container), every user's mail credentials are exposed. Keep them apart:
  give the key as a file (`MOCKY_SERVER_MASTER_KEY_FILE`, a Docker secret)
  rather than an environment variable, and back it up separately.
- Mail is as private as the mail servers it syncs with; the server adds a
  copy.
- An XSS bug in the interface would act as the signed-in user (the CSP and
  the sandboxed mail frame make this hard, not impossible).
- `img-src https:` is kept as on the desktop so remote images can be shown
  when the user allows them; such images are fetched by the browser, not
  the server, and then reach third parties.
- Rate limits are in memory: they reset when the server restarts. Per
  address they are only as good as the trusted-proxy list: list too wide a
  network and clients behind it can name their own address (every
  container on a trusted Docker network counts as a proxy, so keep the
  server on a dedicated network with only the proxy); list none
  behind a proxy and everyone shares the proxy's limit (the per-account
  limit still holds separately). Someone guessing at one account can keep
  it locked for 15 minutes at a time; the owner gets in between lockouts or
  once the guesser stops.
- Registration in `open` mode reveals whether an address already has an
  account (the answer says so).
- The connection policy is checked where Mocky Mail connects, not by the
  network: a mail-app path that opened a socket some other way would
  bypass it (none does today; new network code must use `mail_sync::net`).
  An operator who sets `MOCKY_SERVER_ALLOW_PRIVATE_HOSTS=true` turns it off
  for everyone. Sync status shown for an account already added can still
  carry a connection error's detail for that account's own server.
  Firewalling the container's egress (no route to the metadata address or
  the private network) is a good second layer.
- Denial of service: quotas bound what one user can take, but mail synced
  into a user's database isn't stopped at their disk quota (only uploads,
  saves and exports are checked), the quotas are per user (many accounts
  can still add up, within `MOCKY_SERVER_MAX_USERS`), and one process with
  in-memory state limits how many active users it serves.
- Base images are pinned to exact versions, not digests (a digest can only
  be looked up where the build runs; pin them there).
- Dependencies (axum, tower-http, rusqlite, argon2, ring, qrcode) are trusted;
  CI runs `cargo audit` and `npm audit`.

## Not done

- No encryption of mail at rest by the server (only credentials).
- No master key rotation, no per-user keys derived from the user's password
  (which would stop background sync while signed out).
- No WebAuthn/passkeys, no email verification or password reset by email
  (the operator resets two-step sign-in with `reset-totp`).
- No admin web interface, audit log of sign-ins, or account deletion from
  the browser (an operator removes `users/<id>` and the row).
- No clustering or shared rate limits across processes.
- No Content-Security-Policy reporting; no Subresource Integrity (all
  scripts are same-origin).
- No sandboxing of each user's mail-app beyond the process (they share one
  process and its permissions).
