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

- Argon2id password hashing; a dummy hash is checked for unknown addresses so
  timing doesn't reveal which exist; the same message for both.
- Rate limits per account and per client address with doubling lockouts;
  registration rate limited per address; registration `invite` by default,
  invitations single-use, bound to one address, expiring, stored hashed.
- Optional TOTP with replay protection (each time step once) and single-use
  hashed recovery codes; the password step gives only a 5-minute half
  session that can run nothing.
- Sessions: 256-bit random ids, stored hashed, `HttpOnly; Secure;
  SameSite=Strict` (and `__Host-` on https), absolute and idle expiry,
  rotation on sign-in, on the TOTP step and on password change.
- CSRF: per-session token in `X-CSRF-Token` for every change, compared in
  constant time; `Origin` checked on every change and on the WebSocket;
  commands accept only `application/json`.
- Clickjacking: `frame-ancestors 'self'` and `X-Frame-Options: SAMEORIGIN`.
- XSS: the interface's existing defences (HTML mail cleaned in Rust, shown
  in a sandboxed iframe with its own CSP, no `dangerouslySetInnerHTML`), plus
  a strict page CSP (`script-src 'self'`, `object-src 'none'`,
  `base-uri 'none'`, `form-action 'none'`), `nosniff`, `no-referrer`.
- An allowlist of commands; anything that reads a server path
  (`read_message_file`, `import_message_file`, `import_opened_file`), touches
  process-wide state (`take_mailto`, `take_opened_files`), the automation
  channel, updates or host windows is refused, with a test that every new
  command is classified.
- Uploads are size-limited, named safely, kept per user and per session and
  removed after a day; downloads are served as `application/octet-stream`
  with `Content-Disposition: attachment` and `nosniff`.
- OAuth: PKCE (S256) and a 256-bit `state`; the code is delivered only to the
  command waiting in the session that started the sign-in, and exchanged on
  the server; sign-ins expire after 5 minutes and are used once.

**Against other users**

- One mail-app instance per user: own database, own folder
  (`users/<random id>/`), own secret store, own event channel, own runtime.
- Every request's user comes from its session; command arguments can't name
  another user. Account, message and contact ids are random 128-bit values
  in the user's own database.
- Upload queues are per user and per session; download tokens are checked
  against the session's user (another user's token looks like none).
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
  container), every user's mail credentials are exposed. Keep them apart.
- Mail is as private as the mail servers it syncs with; the server adds a
  copy.
- An XSS bug in the interface would act as the signed-in user (the CSP and
  the sandboxed mail frame make this hard, not impossible).
- `img-src https:` is kept as on the desktop so remote images can be shown
  when the user allows them; such images then reach third parties.
- Rate limits are in memory: they reset when the server restarts, and per
  address they are only as good as the proxy's `X-Forwarded-For`.
- Registration in `open` mode reveals whether an address already has an
  account (the answer says so).
- The OAuth callback isn't tied to the browser's cookie (a SameSite=Strict
  cookie isn't sent on the provider's redirect back); it is tied to the
  unguessable `state`, and a code delivered for an attacker's own sign-in
  only ever lands in the attacker's session.
- Denial of service: per-user runtimes (two threads each) and in-memory
  state limit how many active users one process serves; there is no
  per-user quota on disk use beyond the upload size limit.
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
