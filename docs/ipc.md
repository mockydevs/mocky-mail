# Interface ↔ backend contract

The interface calls Tauri commands with `invoke(name, args)` and listens to
events with `listen(name, cb)`. Argument keys are camelCase on the JS side
(Tauri maps them to snake_case Rust parameters). Every command that can fail
rejects with an `AppError`. IDs are opaque strings.

Each command is a thin `#[tauri::command]` wrapper in
`apps/desktop/src-tauri/src/commands.rs` around a function of the same name
in `crates/mail-app`, which holds the logic and reaches the platform only
through its `Host` trait. `mail_app::registry::dispatch(ctx, name, args)`
runs the same commands with the same names and camelCase arguments (a JSON
object) for programs other than the interface, and
`mail_app::registry::commands()` lists them, each with a one-line
description, whether it changes anything, whether a program outside the app
may run it (`remote`; see "Automation" below), and its arguments (name,
whether it is required, and a JSON schema, also as one `inputSchema` per
command).

```ts
type AppError = {
  kind: "auth" | "connect" | "tls" | "config" | "not_found" | "invalid" | "too_large" | "storage" | "keyring" | "internal";
  message: string; // safe to show the user; never contains passwords or tokens
  adminConsentUrl?: string; // Microsoft 365 sign-in refused because only an administrator may approve new apps
                            // (AADSTS65001, AADSTS90094, AADSTS90095, consent_required): kind "auth", and the page
                            // https://login.microsoftonline.com/<tenant or "organizations">/adminconsent?client_id=<app>
                            // an administrator opens to approve Mocky Mail for the organisation. No user data in it;
                            // absent when the build has no Microsoft registration.
};

type Security = "tls" | "starttls";
type ServerConfig = { host: string; port: number; security: Security };
type AuthKind = "password" | "google" | "microsoft" | "exchange";

type Account = {
  id: string; email: string; displayName: string; auth: AuthKind; createdAt: number;
  color: string;            // hex, assigned by backend from a fixed palette
  imap: ServerConfig; smtp: ServerConfig; sizeLimitBytes: number | null;
  sortOrder: number;        // place in the sidebar from 0; list_accounts is sorted by it. Until the user
                            // reorders, oldest first; accounts added after a reorder go last
  syncMonths: number | null; // months of mail kept in full (bodies downloaded); null: current behaviour
  protocol: "imap" | "ews"; // ews: an Exchange Server account (auth "exchange"); imap/smtp hold the EWS host, port 443
};

type FolderRole = "inbox" | "sent" | "drafts" | "archive" | "junk" | "trash" | "all" | "flagged" | "other";
type Folder = {
  id: string; accountId: string; name: string; path: string; role: FolderRole; unread: number; total: number;
  delimiter: string | null;  // hierarchy separator; nest folders by splitting `path` on it. A parent that
                             // isn't itself a folder (server container) is shown as a plain label.
  favorite: boolean;         // listed under Favourites; this device only (kept while the server lists it)
};

type Mailbox = { name: string | null; address: string };

type Importance = "low" | "normal" | "high";
type Category = { name: string; color: string };  // name unique ignoring case, across accounts; color "#rrggbb"

type MessageListItem = {
  id: string; accountId: string; folderId: string;
  from: Mailbox | null; to: Mailbox[]; subject: string; preview: string;
  date: number | null;      // unix seconds
  unread: boolean; flagged: boolean; answered: boolean; hasAttachments: boolean;
  pinned: boolean;          // this device only; true on a conversation row if any of it is pinned
  importance: Importance;   // from Importance / X-Priority / X-MSMail-Priority, unless set with set_flags
                            // (then local only; headers no longer change it)
  categories: string[];     // category names in the order added (see "Categories" below)
  flagDue: number | null;   // follow-up date of a flagged message, unix seconds; this device only
  size: number;             // bytes, as the server reported
  signed?: boolean;         // S/MIME or OpenPGP signed, from the top-level Content-Type when the headers are
                            // saved (multipart/signed, pkcs7-mime signed-data), whatever checking it finds
  encrypted?: boolean;      // multipart/encrypted, or pkcs7-mime enveloped-data / authEnveloped-data
                            // (inline PGP in text/plain is only found when the message is opened)
  threadCount: number;      // 1 unless grouped
  threadIds?: string[];     // when grouped
};

type AttachmentMeta = {
  index: number; fileName: string; mimeType: string; size: number;
  preview: 'image' | 'pdf' | 'text' | null; // in-app preview offered, judged by name and type (never SVG or HTML); null: open or save instead
};

type MessageDetail = MessageListItem & {
  cc: Mailbox[]; replyTo: Mailbox[];
  bcc: Mailbox[];           // only on the user's own drafts and sent mail (read from the Bcc header saved with them)
  html: string | null;      // already sanitized, inline images embedded; render only in <iframe sandbox="allow-popups allow-same-origin"> (never allow-scripts); link popups are routed to the system browser by the backend.
                            // Every link has a `title` with its real address (the sender's own title is dropped); when the
                            // link text is a web address or domain on another site, the title starts
                            // "Link goes to <host>, not the address shown." then a line break and the address
  text: string | null;
  blockedRemoteImages: number;
  imagesTrusted?: boolean;  // true when the sender (or their domain) is in the trusted list: pictures load even with allowRemote false
  attachments: AttachmentMeta[];
  messageIdHeader: string | null; inReplyTo: string | null; references: string[];
  invitation: InvitationView | null;  // from the first text/calendar part (iMIP)
  readReceipt: { requestedBy: string; answered: boolean } | null;
                            // the sender asked for a read receipt (see "Read receipts"); answered: sent or
                            // declined here already. null: none asked for, or one not to answer
  signature: SignatureCheck | null;   // see "Security"; null when unsigned
  encryption: { kind: SecurityKind; state: 'decrypted' | 'locked'; detail: string | null } | null;
                            // encrypted: decrypted (html/text/attachments are the decrypted message) or
                            // locked, with why in detail (no key here, keyring locked, damaged…); null: not encrypted
};

type SecurityKind = 'smime' | 'openpgp';
type SignatureCheck = {
  kind: SecurityKind;
  result: 'verified' | 'unverifiedSigner' | 'changed' | 'unknown';
  signer: { name: string | null; address: string | null; fingerprint: string | null; issuer: string | null } | null;
                            // fingerprint: S/MIME certificate SHA-256 or OpenPGP primary key fingerprint, upper-case
                            // hex; issuer: S/MIME only (the issuing authority's common name)
  fromMismatch: boolean;    // none of the signer's addresses is the From address
  detail: string;           // short plain words ("Signed with a certificate from …", "The message was changed after it was signed.")
  signedAt: number | null;  // unix seconds, from the signature
};
type SecurityKey = {
  id: string;               // opaque; "windows:<sha256>" / "gpg:<fingerprint>" for keys only listed from a system store
  kind: SecurityKind; owner: string; addresses: string[];
  fingerprint: string;      // upper-case hex: certificate SHA-256, or OpenPGP fingerprint
  expires: number | null;   // unix seconds; null: doesn't expire
  canSign: boolean;         // Mocky Mail can sign with it (an own key in its store that may sign)
  canEncrypt: boolean;      // mail can be encrypted to it (S/MIME: RSA with key encipherment; OpenPGP: a valid encryption key)
  isOwn: boolean;           // has its private part
  source: 'windows' | 'keychain' | 'pkcs11' | 'gpg' | 'android' | 'mocky';   // this build lists mocky, windows and gpg
  trusted: boolean;         // the user said it is its owner's (set_key_trusted)
};
type EncryptionCheck = { kind: SecurityKind; recipients: { address: string; canEncrypt: boolean }[]; ownKey: boolean };

type InvitationView = {
  method: string;                     // REQUEST, CANCEL, REPLY, PUBLISH
  event: CalendarEvent;               // without id, calendarId, accountId, color
  sequence: number;
  myStatus: string | null;            // your PARTSTAT in it, lower case
  replier: { email, name, status } | null;   // for REPLY
  calendarEventId: string | null;     // the same UID in your calendar
  savedStatus: string | null;         // your answer as saved there
  replyPending: boolean;              // REPLY not yet in your calendar copy
  hasCalendar: boolean;
};

type ListQuery = {
  accountId: string | null;          // null = all accounts (unified)
  folderId: string | null;           // a specific folder, or
  role: FolderRole | null;           // a role across accounts (unified Inbox etc.)
  filter: "all" | "unread" | "flagged" | "attachments" | "toMe" | "pinned";
                                     // toMe: the account's own address is in To or Cc
  search: string | null;             // the query language in "Search" below
  searchScope?: "folder" | "subfolders" | "account" | "all";  // where `search` looks (default folder); see "Search"
  offset: number; limit: number;     // limit <= 200
  focus?: "focused" | "other" | null;
  sort?: "date" | "from" | "subject" | "size";  // default date; from = sender name, else address
  descending?: boolean;              // default true (newest, Z-A, largest first); ties newest first
  // Pinned messages come first, then the sort, in every view except search results
  // (folder, unified role, Focused/Other, threads).
};
type MessagePage = { items: MessageListItem[]; total: number };

type DraftAttachment = { path: string; fileName: string; size: number };
// read_attachment: an attachment's text, a page at a time, or a photo.
type AttachmentContent = {
  messageId: string; index: number; fileName: string; mimeType: string; size: number;
  format: "text" | "html" | "pdf" | "word" | "spreadsheet" | "presentation" | "openDocument"
        | "email" | "image" | null;   // null: no text to read here (a program, an archive, a scan)
  text: string | null;               // from `offset`, at most `maxChars` characters
  offset: number; totalChars: number;
  nextOffset: number | null;         // more text follows: ask again with this offset
  image: { mimeType: string; data: string } | null;   // a photo up to 3.75 MB, base64
  note: string | null;               // why there is no text, or that only the first 2,000,000 characters are read
};
// download_attachment, save_attachment_to: where the copy was written.
type SavedAttachment = { path: string; fileName: string; mimeType: string; size: number };
// create_draft, update_draft (and reply/forward saved as drafts).
type DraftResult = {
  draftMessageId: string;            // names the draft in get/update/send/delete_draft straight away
  accountId: string; to: string; cc: string; subject: string; attachments: string[];   // file names
};
type ComposeResult = {               // reply_to_message, forward_message
  draft: DraftResult | null;         // send false (the default)
  queued: OutboxEntry | null;        // send true: in the Outbox, sent once the undo time passes
  skippedAttachments: string[];      // the original's programs and scripts, which can't be sent
};
type Draft = {
  accountId: string; to: string; cc: string; bcc: string;   // as typed; backend validates
  subject: string; bodyText: string;
  inReplyTo: string | null; references: string[];
  attachments: DraftAttachment[];
  replyToMessageId: string | null;   // marks original \Answered after send
  draftMessageId: string | null;     // Message-ID of the saved draft this replaces (from save_draft, or
                                     // MessageDetail.messageIdHeader when continuing a draft from Drafts)
  importance?: Importance;           // high: "Importance: High" + "X-Priority: 1 (Highest)"; low: "Low" +
                                     // "5 (Lowest)"; normal (default): no headers. outbox_edit returns it.
  bodyHtml?: string | null;          // rich-text compose: the editor's HTML (see "Rich-text compose"); then
                                     // bodyText is only a fallback. null/missing: plain bodyText as before
  requestReadReceipt?: boolean;      // "Disposition-Notification-To: <account address>"; default false
  sign?: boolean;                    // missing: Settings.signByDefault (when the account has a key of the kind)
  encrypt?: boolean;                 // to every recipient (Bcc too) and the sender; missing: Settings.encryptWhenPossible
  securityKind?: SecurityKind;       // missing: the account's preferred kind (get_account_keys)
  sendAt?: number | string | null;   // send later: Unix seconds, or text as parse_send_at reads it (RFC 3339,
                                     // "YYYY-MM-DDTHH:MM[:SS]" or with a space, in this computer's time).
                                     // See "Send later". null/missing: at once. outbox_edit returns it.
};

type OutboxState =
  | { state: "queued"; next_attempt_at: number; maybe_sent: boolean }
  | { state: "sending"; started_at: number }
  | { state: "sent"; at: number }
  | { state: "failed"; reason: "rejected" | "gave_up" | "too_large" | "unconfirmed"; message: string }
  | { state: "cancelled" };
type OutboxEntry = {
  id: string; accountId: string; to: Mailbox[]; subject: string; preview: string;
  createdAt: number; attempts: number; status: OutboxState;
  progress: number | null;            // 0..1 while sending, else null
  scheduledFor?: number | null;       // send later, still waiting for that time; null once sent early or tried
};

type Settings = { theme: "system" | "light" | "dark"; remoteImages: "block" | "allow"; notifications: boolean;
  readingPane: "right" | "bottom" | "off";  // default right; stored for the interface
  workOffline: boolean;                     // default false; see "Work Offline" below
  readReceipts: "ask" | "always" | "never"; // default ask; see "Read receipts" below
  signByDefault: boolean;                   // default false; see "Security"
  encryptWhenPossible: boolean;             // default false; see "Security"
  automation: "off" | "read" | "full";      // default off; see "Automation" below
  /* …and the others in Settings (types.ts) */ };
type ExchangeAccountInput = { email: string; displayName: string;
  username: string;      // DOMAIN\user or user@domain; "" signs in with the address
  password: string;
  ewsUrl: string | null; // https://…/EWS/Exchange.asmx (a server name is enough); null: Autodiscover
};
type AutomationInfo = { mode: "off" | "read" | "full";
  endpoint: string | null;  // \\.\pipe\mocky-mail-<user> on Windows, <data dir>/automation.sock elsewhere; null when off or on phones
  tokenFile: string | null; // <data dir>/automation-token (user-only); null when off
  cliPath: string | null;   // the mocky-mail program installed next to the app, if found
  mcpConfig: string | null; // {"mcpServers":{"mocky-mail":{"command":"<cliPath or mocky-mail>","args":["mcp"]}}}; null on phones
};
type SyncStatus = { accountId: string; state: "syncing" | "idle" | "offline" | "error"; lastSyncedAt: number | null; message: string | null };
```

**Work Offline** (`Settings.workOffline`): while on, the sync engines and the outbox worker
make no connections. Every account reports `state: "offline"` with the message "Working
offline. Turn off Work Offline to sync and send."; changes (flags, moves, copies,
categories, junk) are queued as they are without a network, and sending waits in the Outbox.
Opening a message whose body isn't on the device and `save_draft` reject `connect`.
Switching it off wakes every engine and the outbox.

**Categories** are kept on the server where it can: on Gmail accounts (Google sign-in, or IMAP
host `imap.gmail.com`) as labels (`X-GM-LABELS`, modified UTF-7), and sync reads labels back as
categories (system labels such as `\Inbox`, `\Important`, `\Sent`, `\Starred`, `\Draft` are
skipped; a new label becomes a category with a palette colour). Elsewhere each category is an
IMAP keyword: `$Cat_` + the name with every character that isn't an ASCII letter or digit
written as `_` and two upper-case hex digits per UTF-8 byte ("Red team" → `$Cat_Red_20team`,
"Café" → `$Cat_Caf_C3_A9`); keywords in that form are read back as categories. A folder whose
`PERMANENTFLAGS` lacks `\*` keeps them on this device only (and sync leaves them alone).

**Search** (`ListQuery.search`, `parse_search`). Plain words must all match, each as the start
of a word (`invoic` finds "invoice"), anywhere in the subject, sender, To, Cc, preview or
downloaded text; accents and case are ignored. `"quoted phrases"` match as written. A leading
`-` leaves out what a word, phrase or operator matches (`-newsletter`, `-from:boss`). `OR` in
capitals between two terms matches either (`from:jane OR from:peter`; chains work; anywhere
else it is the word "OR"). Operators (names any case; values with spaces in double quotes):

| Operator | Matches |
|---|---|
| `from:` `to:` `cc:` `subject:` | words (as word starts) in that field; `from:` and `to:`/`cc:` cover names and addresses (`from:mocky.co.ke`) |
| `body:` | words in the downloaded text, or the preview when the text isn't downloaded |
| `has:attachment` | messages with attachments |
| `is:unread` `is:read` `is:flagged` `is:pinned` `is:answered` | that state (`starred`, `replied`, `new`, `seen` also work) |
| `category:` | that category, ignoring case (`category:"Red team"`) |
| `after:` / `before:` | dated on or after / before the start of that local day: `YYYY-MM-DD` (or `YYYY/MM/DD`), `today`, `yesterday`. Undated mail never matches |
| `in:` | `inbox`, `sent`, `drafts`, `archive`, `junk`/`spam`, `trash` (by role), else a folder name or path (ignoring case) |
| `larger:` / `smaller:` | size in bytes, `k`, `m` or `g` (×1024; `kb`/`mb` too, decimals allowed): `larger:500k`, `smaller:2m` |

Any other `word:` is searched as plain text (`10:30`, `re:`, URLs). Up to 16 terms are used.
A bad value (`after:soon`, `is:sleepy`, `larger:big`) is left out and explained in
`parse_search`'s `errors`; if nothing usable is left, the search matches nothing. Words and
names never become SQL: text terms go to the FTS5 index as quoted literals, everything else is
a bound parameter. Search results are not pinned-first.

Scope (`ListQuery.searchScope`, only while `search` has text): `folder` (default) is the open
view (folder, or role across accounts, Focused/Other as chosen). `subfolders` adds every folder
whose path starts with the view's folder path plus its delimiter (for a unified role view, below
each account's folder with that role). `account` is the view's account (the `accountId`, or the
folder's account; a unified view without one is every account) and `all` every account; both
leave out Trash and Junk and ignore Focused/Other. Any `in:` term (not negated) also widens a
`folder`/`subfolders` search to the account, and then Trash and Junk are searched too, so
`in:trash invoice` works from any folder.

**Rules** (`Rule`, `RuleInput` in `types.ts`; `save_rule` and friends). A rule matches a
message when its conditions do (`match: 'all'`: every one; `'any'`: one is enough; no
conditions: every message) and none of its exceptions does. Text conditions (`from`, `to`,
`cc`, `toOrCc`, `subject`, `body`, `subjectOrBody`) take comma-separated words or addresses;
any one found anywhere in the field, ignoring case, matches (`from` and `to`/`cc` look at
`Name <address>`). `header` is `Name: words` (just `Name`: the header is there); `importance`
is `high`/`normal`/`low` as the list shows it; `sizeOver`/`sizeUnder` are kilobytes; `category`
a category name; `toMe` the account's address in To or Cc; `onlyToMe` the account's address
alone in To and no Cc; `hasAttachment` as the list shows it. Rules run in `order`; a matching
rule with `stopProcessing` ends the run for that message. What every matching rule does is
gathered first, then done in this order: read/flag (`markRead`, `flag`, `clearFlag`; later rules
win), pin and importance (this device), categories (`clearCategories` then `categorize`; queued to
the server like `set_categories`), copies (`copy`, queued like `copy_messages`), and last the
move: the first `move` or `delete` (to the account's Trash) of the matching rules decides where
the message goes; later ones are ignored. `notify` shows a desktop notification with the sender
and subject (more than three at once: one saying how many). Rules for every account
(`accountId` null) move and copy by `role`, to that folder in each account. Rule actions never
set off rules again: rules run once per new message, and a copy a rule makes (same Message-ID in
the account) and mail moved here by the app are skipped when the server's copy arrives.

Rules run by themselves on mail new in an account's inbox since the last sync (not on the first
sync of an account or folder), right after each inbox sync, using the account's rules and the
rules for every account that are on. Bodies of new inbox mail (under 2 MB) are downloaded in
that same sync before the rules run, so `body`/`subjectOrBody` look at the text, and `header`
at the downloaded headers; for a message not downloaded, `body` looks at the preview and
`header` conditions don't match. What the rules move out of the inbox or mark read is left out
of the new-mail notification. In other folders and unified views rules only run with
`run_rules`.

`keepOnServer` also writes the rule to the mail server, so it runs while every device is off:
password accounts with ManageSieve (IMAP host, port 4190, as for out of office), into one
script, `mocky-mail-rules` (`header :contains`, `address :is`, `size`, `fileinto`,
`fileinto :copy`, `addflag`, `stop`; the folder's UTF-8 name). Writes happen in the background
(retried after 20 s, 2 and 10 minutes, and again after the account's next full sync or the next
start); `save_rule` returns at once with `serverStatus: 'local'` and the note "Being saved to
the mail server." while that happens, then `mail://rules-changed`. The server can't run
`body`, `subjectOrBody`, `hasAttachment`, `category`, `onlyToMe`, `categorize`,
`clearCategories`, `clearFlag`, `setImportance`, `notify` or `pin`, nor move/copy/flag where it
lacks `fileinto`/`copy`/`imap4flags`; such rules are `unsupported` with a `serverNote` saying
why, and still run here. Gmail and Microsoft accounts are always `unsupported` ("Gmail and
Outlook keep their own filters, so this rule runs on this device."). A rule that is off isn't
written (`local`, "Turned off, so it isn't on the mail server."). For a rule for every account,
`server` means at least one account took it (the note names them and says why the others
didn't). Rules on the server also run here; that is harmless (what they move never reaches the
inbox here). Only one script runs on a server: when out of office (`mocky-mail`) is on, it
`include`s the rules script; a script that was running before (webmail filters) keeps running
after the rules through `include :personal` and runs alone again when no rule is kept on the
server. Without the `include` extension, rules don't go on a server that already runs another
script (`unsupported`, with a note).

**Rich-text compose** (`Draft.bodyHtml`). The HTML is cleaned before it is sent or saved: kept are
`p br div span b strong i em u s strike del ins sub sup small big font code pre ol ul li blockquote a
table thead tbody tfoot tr td th caption colgroup col img hr h1 h2 h3`; attributes `style`, `dir`,
`align` everywhere, `href` on `a` (http, https, mailto only), `src alt width height` on `img`, `face
size color` on `font`, simple table attributes (`width border cellpadding cellspacing bgcolor colspan
rowspan valign nowrap`), `start`/`type` on lists. `style` keeps colour, background colour, font
family/size/weight/style, text decoration and alignment, indent, line height, margins, padding,
borders, width/height; any declaration with `url(`, `image`, `expression`, `var(`, `@`, `\`… is
dropped. Scripts, event handlers, forms (with their contents), iframes, objects, media, SVG,
stylesheets, comments, classes and ids go; pictures stay only with `cid:` or `data:image/png|jpeg|gif|webp;base64`
sources (others are removed), and `data:` pictures are sent as `multipart/related` parts by
`cid:` (checked by their bytes; over 5 MB each rejects `too_large`). Lists nest 8 deep at most
(deeper ones are flattened). The message goes as `multipart/alternative`: a text part made from the
HTML (paragraphs and line breaks kept, `- ` and `1. ` list items indented by level, links as
`text (address)` unless the text is the address, quotes prefixed `> `, table cells split by tabs,
pictures as `[alt]`) and the HTML in a document whose head has
`<meta name="mocky-compose" content="rich">`. Size checks count the cleaned HTML, the text part,
the pictures and attachments. Two marks steer it:
- `data-mocky-quote` on the element holding the quoted original (ideally a wrapper with the
  "On …, … wrote:" line and the `<blockquote>` inside: `<div data-mocky-quote><p>On …</p><blockquote>…</blockquote></div>`).
  The signature goes right before it; with no such element, at the end.
- `data-mocky-signature="<signature id>"` on an element standing for the signature (empty, or
  showing a preview): it is replaced, whole, by that signature as saved (its HTML, remote logo and
  picture as `cid:signature-image@mocky.mail`), wrapped in
  `<div class="signature" data-mocky-signature="<id>">`, which is also how a sent or saved message
  carries it, so a continued draft gets the current signature again. Without the mark, a signature
  whose plain `-- ` block is still in `bodyText` is put in (as before 0.7.0), unless the HTML
  already shows its words. Put the signature in the editor only inside a marked element, or it is
  sent as ordinary text (its remote logo removed).

Both marks survive `get_message` (so `MessageDetail.html` of a saved draft can be loaded back into
the editor; its pictures arrive as `data:` URLs). `outbox_edit` returns `bodyHtml` (cleaned, pictures
as `data:`) only for messages written in rich-text compose, and `requestReadReceipt`.

**Read receipts.** `Draft.requestReadReceipt` asks for one. For received mail,
`MessageDetail.readReceipt` is set when `Disposition-Notification-To` names exactly one valid address,
the message is not itself a receipt, is not in Sent, Drafts or Junk, and neither its sender nor that
address is the account's own; with `readReceipts: 'never'` it is always null. `answered` is kept on
this device per account and Message-ID (moving the message doesn't ask again). With `'always'`,
`get_message` queues the receipt the first time (once, even if opened in two windows) and returns
`answered: true`, unless the message's `Return-Path` is at another domain than the address (or `<>`),
when it is left to the user as with `'ask'` (RFC 8098). A receipt is an RFC 8098 report from the
account to the address, through the Outbox (sent at once, no undo delay; a copy goes to Sent like any
message): `Subject: Read: <subject>`, In-Reply-To/References the original, `multipart/report;
report-type=disposition-notification` with a short text note and a `message/disposition-notification`
part (`Reporting-UA`, `Final-Recipient: rfc822;<account>`, `Original-Message-ID`, `Disposition:
manual-action/MDN-sent-manually; displayed`, or `MDN-sent-automatically` with `'always'`).

**Pictures from trusted senders.** `trust_image_sender` keeps an address, or a domain that
covers its subdomains; `get_message` then loads remote pictures for mail from it and sets
`imagesTrusted`. The global `remoteImages: 'allow'` loads them for everyone anyway.

**Security (S/MIME and OpenPGP).** `get_message` checks the signature and decrypts:

- *S/MIME*: `multipart/signed` (`application/pkcs7-signature` or `x-pkcs7-signature`) over the signed part's
  exact bytes in canonical CR LF form, and opaque `application/pkcs7-mime; smime-type=signed-data`; DER or BER
  (OpenSSL/NSS streaming). The signer's certificate must be valid at the signing time the signature states (the
  clock's time when it states none, or one in the future), allow signing (key usage digitalSignature or
  nonRepudiation) and email (extended key usage emailProtection, or none), and chain through certificates from
  the message (or kept from earlier mail) to a root the system trusts: Windows' Trusted Root store (only roots
  Windows allows for secure email), the macOS keychain's trusted roots and the Linux system bundle (through
  rustls-native-certs), Android's system and user certificate folders. MD5, SHA-1 and RSA under 2048 bits are
  refused (`unknown`); RSA-PSS isn't checked (`unknown`); RSA PKCS #1 v1.5 and ECDSA P-256/P-384 with SHA-2 are.
  **Revocation (CRL, OCSP) is not checked.** `verified` when the path reaches a trusted root, or the user trusts
  that very certificate (`set_key_trusted`); `unverifiedSigner` for a good signature from an unknown authority;
  `changed` when the digest or the signature doesn't match; `unknown` for an expired certificate, one not for
  email, a missing certificate or a weak or unknown algorithm.
- *OpenPGP*: PGP/MIME (`multipart/signed`, `application/pgp-signature`; also as the first part of a mailing
  list's `multipart/mixed`), inline cleartext-signed text, and signatures inside PGP/MIME encryption. Checked
  against the keys known here: collected from `Autocrypt:` headers (the From address's, Autocrypt Level 1) and
  `application/pgp-keys` attachments of received mail, imported, found by WKD, and GnuPG's public keyring
  (`pubring.kbx` or `pubring.gpg` in `GNUPGHOME`, `%APPDATA%\gnupg` or `~/.gnupg`; read only, computers).
  `verified` only when the key is trusted (`set_key_trusted`): there is no web of trust, and gpg's trust database
  isn't read. Otherwise `unverifiedSigner`, as is a signature over only part of a message (an inline block with
  other text around it).
- *Decrypting*: S/MIME `enveloped-data` (AES-128/192/256-CBC, triple DES) and `authEnveloped-data` (AES-GCM)
  with RSA key transport (PKCS #1 v1.5 or OAEP) to one of the user's certificates (ECDH recipients are not
  supported: `locked`); PGP/MIME `multipart/encrypted` and inline armoured `text/plain` (SEIPD v1/v2, and
  GnuPG's own OCB packet). The decrypted message is shown like any other (its own signature checked, the received
  From/To/Subject kept) and lives in memory only (the last 16 opened): never in the database or the search index,
  so **search doesn't find words in encrypted mail**. `save_attachment`, `open_attachment`,
  `preview_attachment` and `attachments_for_draft` use the same decrypted message, so their indexes match
  `attachments`.
- *Sending* (`send_message`): sign, then encrypt the signed message. S/MIME: `multipart/signed` with a detached
  CMS signature (SHA-256, or SHA-384 with a P-384 key; RSA PKCS #1 v1.5 or ECDSA), carrying the certificate and
  its issuers; encryption is `enveloped-data` with AES-256-CBC and RSA PKCS #1 v1.5 key transport (what every
  S/MIME reader decrypts; certificates with EC keys can't be encrypted to). OpenPGP: PGP/MIME `multipart/signed`
  (`pgp-sha256`) and `multipart/encrypted` (SEIPD v1, AES-256) to each recipient's newest valid encryption key.
  Encrypted to every To/Cc/Bcc recipient and to the sender (so Sent stays readable; note that Bcc recipients'
  keys are then named in the message). From, To, Cc, Subject, Date and Message-ID stay outside: **the Subject is
  not hidden**. Rich HTML bodies, inline pictures and attachments are all inside (the whole built MIME body is
  signed or encrypted). `encrypt: true` with a recipient whose key isn't known rejects `invalid` naming them
  ("The message can't be encrypted: there is no OpenPGP key for a@x.co, b@y.org."); OpenPGP keys are first
  looked up by WKD. With `encrypt` left out and `Settings.encryptWhenPossible`, the message is encrypted only
  when every recipient's key is known here (no look-ups), else sent as it is. `sign: true` (or
  `signByDefault`) needs the account's key: none of the kind rejects `invalid` ("This account has no S/MIME
  certificate to sign with. Add one in Settings › Security."), a locked keyring `keyring`. When the account has
  an OpenPGP key, every message it sends carries an `Autocrypt:` header with it (primary key, the User ID for the
  address, the encryption subkey). `save_draft` with `encrypt: true` stores the draft encrypted to the sender
  only, unsigned. `outbox_edit` decrypts a queued message with the sender's keys and gives back `sign`,
  `encrypt` and `securityKind` as it was queued.
- *Keys*: kept in the database (`security_keys`); private parts (a .p12's PKCS #8 key; an OpenPGP secret key,
  its passphrase protection removed) sealed with AES-256-GCM under a 256-bit key held in the system keyring
  (entry `security:vault-key`, where passwords are kept), never stored in the clear. A .p12 password or
  OpenPGP passphrase is used once and not kept. Importing an own key makes it the key of that kind of each
  account with its address that has none. Other people's certificates and keys are kept, untrusted, from signed
  mail (unless `changed`), Autocrypt headers and attached keys (when bodies download, and when opened), and WKD.
- *System stores*: the Windows "Personal" store's email certificates and GnuPG's public keyring are **listed**
  (`source` `windows` or `gpg`, `canSign: false`), and gpg's keys are used to check signatures and to encrypt.
  Mocky Mail does not sign or decrypt with keys held by Windows (CNG), the macOS keychain, PKCS #11 tokens or
  gpg-agent (smartcards): export them with their private key (.p12, .asc) and import them. The macOS keychain and
  PKCS #11 tokens are not listed yet.

**Files.** `OpenedFile = { kind: 'eml' | 'ics' | 'vcf', path, name }`. Computers register
`.eml` (`message/rfc822`), `.ics` (`text/calendar`) and `.vcf` (`text/vcard`) with the app
(`bundle.fileAssociations`): a file opened with it comes as a command-line argument when it
starts (Windows, Linux), through the single-instance plugin when it runs, or as an open event
(macOS). On Android the activity takes VIEW intents of those types and SEND/SEND_MULTIPLE of
calendar and contact files (`text/calendar`, `text/vcard`…; SEND of `message/rfc822` is
"write an email", not a file, so it is not taken), copies the file into the app cache
(`shared-files/`, up to 100 MB, kept a day) and hands it to Rust (`FilesPlugin.waitSharedFiles`).
Only paths handed over that way are accepted by `read_message_file`, `import_message_file` and
`import_opened_file` (`invalid` otherwise). `ImportReport = { imported, skipped, problems
(plain words, at most 50, each once), counts?: { messages, contacts, events, tasks, notes }
(.pst only), folderId?: string | null }`. A message with an `application/ms-tnef` part
(`winmail.dat`) lists the files inside it as ordinary attachments (preview, open and save work
on them; indexes as listed); the `winmail.dat` stays listed too when something in it couldn't
be turned into a file, and its text is the body when the message has no other.

## Commands

| Command | Args | Returns |
|---|---|---|
| `suggest_servers` | `{ email }` | `{ imap: ServerConfig; smtp: ServerConfig; auth: AuthKind } \| null` |
| `add_account` | `{ input: { email, displayName, password, imap, smtp } }` | `Account` (logs in to IMAP and SMTP first; nothing saved on failure) |
| `add_exchange_account` | `{ input: ExchangeAccountInput }` | `Account` (an organisation's own Exchange Server over Exchange Web Services. Without `ewsUrl`, Autodiscover finds it (see "Exchange Server"); then a sign-in (NTLMv2, or Basic where that is all the server offers) and a read of the Inbox must work, or nothing is saved: `auth` for a refused sign-in, `config` when no server was found. The password goes to the keyring like any password account's. `auth: "exchange"`, `protocol: "ews"`) |
| `add_oauth_account` | `{ input: { email, displayName, provider: "google" \| "microsoft" } }` | `Account` (opens the system browser at the provider's account chooser; `email` may be `""`, and the account picked there is used; may reject `config` until OAuth is configured) |
| `update_account` | `{ id, patch: { displayName?, password?, syncMonths?: number \| null } }` | `Account` (`syncMonths` 1–240, or null for the default; with a window, headers are synced for the newest 1000 messages per folder plus every message inside it (IMAP `SEARCH SINCE`) and bodies under 2 MB inside it are downloaded, 500 per folder per pass; changing it wakes that account's sync; bodies already downloaded stay) |
| `reorder_accounts` | `{ ids }` | `void` (every account id exactly once, in the new sidebar order, else `invalid`; local only; emits `mail://accounts-changed`) |
| `reconnect_account` | `{ id }` (Google and Microsoft accounts: sign in again, same address) | `Account`. A Gmail account that connected calendar and contacts asks for its granted Google scopes (from `account_connections`) again with mail (`include_granted_scopes=true`; on Android, through Play services), so signing in again never drops calendar, contacts, tasks or automatic-reply access. Microsoft's Graph grant is separate and left as it is. |
| `remove_account` | `{ id }` | `void` (deletes local mail and keyring entry, not server mail) |
| `list_accounts` | | `Account[]` (by `sortOrder`) |
| `list_folders` | `{ accountId }` | `Folder[]` (sorted by role, then name) |
| `create_folder` | `{ accountId, name, parentId: string \| null }` | `void` (IMAP CREATE now, online only; name encoded as modified UTF-7; top-level folders go under `INBOX.` on servers that keep everything there; the folder list is re-read and `mail://changed` emitted) |
| `rename_folder` | `{ folderId, name }` | `void` (own folders only; built-in ones are refused with `invalid`) |
| `delete_folder` | `{ folderId }` | `void` (own folders only, and not while they contain folders; the mail in it is deleted on the server) |
| `set_folder_favorite` | `{ folderId, favorite }` | `void` (local only; emits `mail://changed` for the folder) |
| `list_messages` | `{ query: ListQuery, threads?: boolean }` | `MessagePage` (`query.focus` `'focused' \| 'other'` shows one half of inbox folders: the user's rule for the sender wins, then people the user has written to are Focused, then mail with List-Unsubscribe, List-Id, Precedence bulk or Auto-Submitted, or from noreply@, notifications@, newsletter@ and similar, is Other; other folders ignore it. With `threads`, one row per conversation: its newest matching message, `unread` if any is, `threadCount` and `threadIds` (newest first; actions on the row use all of them); `total` counts conversations. A conversation is the first id in References, else In-Reply-To, else the Message-ID) |
| `set_focus_rule` | `{ sender, focus: 'focused' \| 'other' \| null, wholeDomain }` | `void` (Focused Inbox: always put this address, or with `wholeDomain` its `@domain`, in that half; null removes the rule) |
| `preview_body` | `{ body }` | `string` (the HTML recipients will see for this compose text: Markdown-style marks such as `**bold**`, `*italic*`, `- ` lists, `1. ` lists, `> ` quotes, `` `code` `` and `[text](url)` rendered, typed HTML escaped. Sending adds this HTML part whenever the body uses such marks; the text part is kept as typed) |
| `take_mailto` | | `Mailto \| null` (`{ to, cc, bcc, subject, body }` from the `mailto:` link the app was started with, once; Linux `.desktop` and Windows MSIX register the app for `mailto:`, and a link opened while it runs arrives as `mail://mailto` `{ url }`) |
| `parse_mailto` | `{ url }` | `Mailto \| null` (Android hands its SENDTO/VIEW link to the page through `window.MockyIntents.takeMailto()`; links only fill in a new message, control characters are dropped from fields) |
| `get_thread` | `{ id }` | `MessageListItem[]` (every message in its conversation in the account, sent ones included, oldest first; Trash and Spam left out unless the message is there) |
| `get_message` | `{ id, allowRemote: boolean }` | `MessageDetail` (fetches body if not cached; marks nothing read. Remote pictures load when `allowRemote`, when `Settings.remoteImages` is `allow`, or when the sender is trusted (`imagesTrusted: true`; see `trust_image_sender`). `readReceipt` as in "Read receipts"; with `readReceipts: 'always'` opening queues the receipt once) |
| `answer_read_receipt` | `{ messageId, send }` | `void` (`send: true` queues the read receipt (see "Read receipts") from the message's account; false declines it; either way `answered` becomes true and it isn't asked again; answering again does nothing. Works whatever `readReceipts` says, since the user chose. `invalid` when the message asks for none (or is one not to answer)) |
| `resolve_recipients` | `{ text }` | `RecipientCheck` (`{ resolved: Mailbox[], ambiguous: { input, candidates: Mailbox[] }[], invalid: string[] }`: Check Names for one To/Cc/Bcc field, split on `,`/`;` as when sending. An address (`a@b.co` or `Name <a@b.co>`) is resolved, its name filled from contacts (then people from mail) when missing; anything else is looked up like `suggest_recipients` (contacts first, up to 8): one match resolves it; of several, the one whose name, address or address before `@` is exactly the entry (ignoring case); otherwise `ambiguous`; none: `invalid` (as typed). Resolved addresses are listed once) |
| `contact_card_attachment` | `{ contactId }` | `DraftAttachment` (the contact as a vCard 3.0 file `<name>.vcf` in the app cache, attachable like picked files; sent as `text/vcard`; `not_found` for a deleted contact) |
| `message_as_attachment` | `{ messageId }` | `DraftAttachment` (the message as received, `<subject>.eml` (as `save_message` names it), in the app cache; sent as `message/rfc822`, 7bit when its lines allow, else base64; body downloaded if needed) |
| `open_compose_window` | `{ draft }` | `void` (computers: keeps the draft in memory under a random key and opens a window `compose-<key>` (900×760, titled with the subject or "New message") loading the app with `?compose=<key>`; same permissions and link rules as the main window; closing it never hides to the tray; the draft is held until taken (at most 32 wait). Phones: `invalid`) |
| `take_compose_draft` | `{ key }` | `Draft \| null` (the draft a compose window was opened with, once; null after that or for an unknown key) |
| `parse_search` | `{ query }` | `ParsedSearch` (`{ terms: SearchTerm[], errors: string[] }`; never rejects. Terms joined by `OR` carry `orWithNext: true` on the first of the two (absent otherwise). Terms with a bad value are left out and explained in `errors`, e.g. "after: needs a date like 2026-10-01 (or today, yesterday).") |
| `list_rules` | | `Rule[]` (in order) |
| `save_rule` | `{ rule: RuleInput }` | `Rule[]` (`id` null adds it last; otherwise changes it in place. `invalid` with a plain message for: no name, no action, a text condition with nothing to look for, a bad header/importance/size value, move/copy without a folder, a folder of another account, a rule for every account using a folder instead of a `role`, a category that doesn't exist (names are matched ignoring case and stored as the category is spelled). Up to 30 conditions, 30 exceptions and 20 actions. Never waits for the mail server: `serverStatus`/`serverNote` say what is known now, and `mail://rules-changed` follows when the server write finishes) |
| `delete_rule` | `{ id }` | `Rule[]` (`not_found` if it's gone; taken off the server too) |
| `reorder_rules` | `{ ids }` | `Rule[]` (every rule id exactly once, else `invalid`; the server script follows the new order) |
| `run_rules` | `{ ruleIds: string[] \| null, folderId }` | `RuleRunResult` (`{ checked, matched }`: the folder's newest 5,000 messages; `ruleIds` null runs every enabled rule for the folder's account, else those rules (even if off) that are for that account or every account, in their order. Works on any folder, Trash included) |
| `preview_rule` | `{ rule: RuleInput, folderId }` | `number` (how many of the folder's newest 5,000 messages the conditions and exceptions match; name, account and actions aren't needed yet; a bad condition value rejects `invalid`) |
| `list_image_senders` | | `ImageSender[]` (by name) |
| `trust_image_sender` | `{ sender, wholeDomain }` | `ImageSender[]` (`sender` an address; with `wholeDomain` its domain is stored (a bare domain is accepted too), and covers subdomains: `bank.example` covers `mail.bank.example`. Stored in lower case; `invalid` if it isn't an address/domain) |
| `untrust_image_sender` | `{ sender }` | `ImageSender[]` (as listed; nothing happens if it isn't there) |
| `set_flags` | `{ ids, seen?: boolean, flagged?: boolean, pinned?: boolean, importance?: Importance, flagDue?: number \| null }` | `void` (local at once. `seen`/`flagged` reach the server when online; `pinned`, `importance` and `flagDue` stay on this device. A `flagDue` number (unix seconds) also flags the message; null clears the date; unflagging, here or on another device, clears it too. At the due time the app shows one notification "Follow up: <subject>") |
| `move_messages` | `{ ids, target: { role: FolderRole } \| { folderId: string } }` | `void` (a message moved again before the server gave it a new UID is found by Message-ID) |
| `copy_messages` | `{ ids, target: { role: FolderRole } \| { folderId: string } }` | `void` (same account only; IMAP `UID COPY`, queued like moves so it works offline; nothing changes locally until the target folder syncs, when the copies appear as new messages) |
| `mark_junk` | `{ ids, junk: boolean }` | `void` (true: moved to the account's Junk folder (role `junk`) and marked `$Junk`, `$NotJunk` removed; false: moved to the Inbox, marked `$NotJunk`, `$Junk` removed. The keyword is set before the move. No Junk folder: `invalid` with a plain message, and nothing changes) |
| `list_categories` | | `Category[]` (by name) |
| `save_category` | `{ category: Category, previousName: string \| null }` | `Category[]` (adds one, or sets the colour of the one with that name; with `previousName`, renames it on every message too, queuing the server change: old label/keyword removed, new one added. A name another category has: `invalid`; unknown `previousName`: `not_found`. Names: 1–60 characters, not starting with `\`; colours `#rrggbb`) |
| `delete_category` | `{ name }` | `Category[]` (removed from every message too, and from the server) |
| `set_categories` | `{ ids, add: string[], remove: string[] }` | `void` (case is ignored; names not yet known become categories with a palette colour; changed messages get the server change queued) |
| `open_message_window` | `{ id }` | `void` (computers: a window `message-<id>` (900×700, titled with the subject) loading the app with `?message=<url-encoded id>`, or the existing one focused; same permissions and link rules as the main window; closing it never hides to the tray. Phones: `invalid`) |
| `suggest_recipients` | `{ query }` | `Mailbox[]` (up to 8 people written to or heard from, best first; own addresses and no-reply senders left out) |
| `delete_forever` | `{ ids }` | `void` (only allowed for messages in Trash or Junk) |
| `save_attachment` | `{ messageId, index }` | `string \| null` (shows a save dialog, Android's "Save to" screen on phones; where it was saved, null if cancelled) |
| `save_message` | `{ messageId }` | `string \| null` (the whole message as an `.eml` file named after its subject; save dialog, Android's "Save to" screen on phones; null if cancelled) |
| `message_source` | `{ messageId }` | `string` (the message as received, headers and body; cut after 2 MB with a note) |
| `print_html` | `{ html, title }` | `void` (Android only: the system print screen, which can also save a PDF; desktop prints the page from a sandboxed frame instead and gets `invalid` here) |
| `preview_attachment` | `{ messageId, index }` | raw bytes (`ArrayBuffer`) for the in-app preview; rejects `invalid` unless the file's own bytes are a PNG/JPEG/GIF/WebP photo, a PDF or plain text, up to 30 MB |
| `open_attachment` | `{ messageId, index }` | `void` (copies it to the app cache and opens it in the device's app for its type; programs and scripts are refused with `invalid`) |
| `pick_attachments` | | `DraftAttachment[]` (open-file dialog; on Android the system picker, each file copied into the app cache) |
| `read_attachment` | `{ messageId, index, offset?, maxChars? }` | `AttachmentContent` (for AI tools: the text of a PDF, `.docx`, `.xlsx` (sheet by sheet, cells split by tabs), `.pptx` (slide by slide), `.odt`/`.ods`/`.odp`, text, CSV, JSON, web page or attached `.eml`, judged by name and checked against the bytes; `maxChars` default 100,000, at most 400,000; a photo comes back as `image`. Nothing is written to disk. Untrusted input: zips capped at 64 MB a part and 192 MB in all, PDFs read on a thread of their own for at most 45 s, two at a time. A file with no text gets `format: null` and a `note`, not an error) |
| `download_attachment` | `{ messageId, index }` | `SavedAttachment` (a copy under the cache's `opened/` folder, emptied at start-up, for other programs to open; programs, scripts and files that run code when opened are refused `invalid`. Read only mode allows it) |
| `save_attachment_to` | `{ messageId, index, path, overwrite? }` | `SavedAttachment` (writes to a full path: a folder (under the attachment's name) or a file name in an existing folder. `invalid` for an existing file unless `overwrite`, for programs and scripts (by the attachment's name, the new name or the bytes), and for paths a program may not name (see `attach_file`)) |
| `attach_file` | `{ path }` | `DraftAttachment` (a file by full path, for a Draft built by a program: checked like a picked file (100 MB, no programs or scripts), copied into the app cache, and allowed to be attached. Refused `invalid`: relative paths, hidden files and folders (any part starting with `.`), key and password files (`id_rsa…`, `.pem`, `.key`, `.p12`, `.pfx`, `.kdbx`, `automation-token`, …), Mocky Mail's data and cache folders (apart from its own draft and download copies), `AppData` on Windows apart from `AppData\Local\Temp`, `~/Library` on macOS apart from its caches and cloud drives, `/proc`, `/sys` and `/dev`. Links are followed before checking) |
| `search_messages` | `{ query, accountId?, limit?, offset?, threads? }` | `MessagePage` (`list_messages` with `searchScope` `all` (or `account` with an account), filter `all`; `limit` default 25, at most 100) |
| `list_drafts` | `{ accountId?, limit?, offset? }` | `MessagePage` (the Drafts folders, newest first; `limit` default 25, at most 100) |
| `get_draft` | `{ id }` | `Draft` (a message in a Drafts folder, by its id or by the `draftMessageId` a save returned (waited for up to 20 s until the sync brings it in); attachments copied as for `attachments_for_draft`; `invalid` for a message in another folder) |
| `create_draft` | `{ from?, to?, cc?, bcc?, subject?, body?, html?, attachmentPaths?, signature? }` | `DraftResult` (`from`: an account's id or address, optional with one account; addresses checked first; `attachmentPaths` as `attach_file` takes them, at most 20; the account's new-message signature unless `signature: false`; then `save_draft`) |
| `update_draft` | `{ id, to?, cc?, bcc?, subject?, body?, html?, attachmentPaths?, removeAttachments? }` | `DraftResult` (the draft as `get_draft` reads it, with the fields given replaced; `body`/`html` replace the whole text; `attachmentPaths` adds, `removeAttachments` removes by file name; saved over the old copy, which a compose window holding it doesn't learn about) |
| `delete_draft` | `{ id }` | `void` (moves it to Trash) |
| `send_draft` | `{ id, sendAt? }` | `OutboxEntry` (`send_message` with the draft as saved, at `sendAt` if given) |
| `send_email` | `{ from?, to, cc?, bcc?, subject, body, html?, attachmentPaths?, signature?, sendAt? }` | `OutboxEntry` (as `create_draft`, then `send_message`; `invalid` with no recipient) |
| `reply_to_message` | `{ id, body, html?, replyAll?, attachmentPaths?, includeAttachments?, quote?, signature?, send?, sendAt? }` | `ComposeResult` (recipients by `mail_core::compose::reply_recipients` (Reply-To first, the user's own addresses never, To and Cc with `replyAll`), `Re:` subject, `In-Reply-To`/`References`, the original quoted under the reply signature unless `quote: false` (`data-mocky-quote` around it with `html`), the original's attachments with `includeAttachments`; saved as a draft unless `send: true` or `sendAt`) |
| `forward_message` | `{ id, to, cc?, bcc?, body?, html?, attachmentPaths?, includeAttachments?, signature?, send?, sendAt? }` | `ComposeResult` (`Fwd:` subject, `References`, a "Forwarded message" header and the original's text, its attachments unless `includeAttachments: false` (programs and scripts left out and listed in `skippedAttachments`); saved as a draft unless `send: true` or `sendAt`) |
| `check_draft` | `{ draft }` | `{ estimatedBytes: number; limitBytes: number }` or rejects `invalid`/`too_large` |
| `send_message` | `{ draft }` | `OutboxEntry` (validated, queued and held for `Settings.undoSendSecs` so `outbox_edit`/`outbox_cancel` can undo it; outbox worker then sends; removes the saved draft `draft.draftMessageId` if set) |
| `attachments_for_draft` | `{ messageId }` | `DraftAttachment[]` (copies of a message's attachments, usable in a Draft: forwarding, continuing a draft) |
| `save_draft` | `{ draft }` | `{ draftMessageId: string }` (stored in Drafts, built exactly as it would be sent (a rich-text draft keeps its HTML, marks and pictures); replaces `draft.draftMessageId` if set; pass the returned id on the next save) |
| `list_outbox` | | `OutboxEntry[]` |
| `outbox_send_now` | `{ id }` | `void` (from a program over the automation channel, `invalid` while the message is still in its first undo wait: a program may retry a message, not cut short the time to undo it) |
| `outbox_cancel` | `{ id }` | `void` |
| `outbox_edit` | `{ id }` | `Draft` (removes it from the outbox; `bodyHtml` for a rich-text message, `requestReadReceipt` as it was) |
| `sync_now` | `{ accountId: string \| null }` | `void` |
| `get_settings` / `set_settings` | `{ settings }` | `Settings`. `readReceipts` (`ask`, `always`, `never`; anything else becomes `ask`). `readingPane` (`right`, `bottom`, `off`; anything else becomes `right`) is only stored; changing `workOffline` wakes every sync engine and the outbox. On computers also `closeToTray` (closing the window hides it to the tray icon: Open, New message (emits `mail://compose`), Check for mail, Quit) and `startAtLogin` (applied to the system through tauri-plugin-autostart, launching with `--hidden` into the tray); `device: { tray, startAtLogin }` is read only (start at login is off inside a Store package). |
| `list_contacts` | `{ query }` | `Contact[]` (saved contacts matching name, email, phone or company; favourites first, then by name; `Contact = { id, accountId: string \| null, uid, name, emails, phones, organization, title, notes, favorite: boolean, categories: string[], photo: string \| null (a `data:image/…;base64,` URL), state: 'synced' \| 'changed' \| 'deleted' }`) |
| `get_contact` | `{ id }` | `Contact` |
| `save_contact` | `{ contact: { id?, accountId: string \| null, name, emails, phones, organization, title, notes, favorite?, categories?, photo? } }` | `Contact` (saved here at once; a contact of an account syncs to its server in the background; null `accountId` keeps it on this device). `favorite` and `categories` missing: as they were. `photo` missing: as it was; `null`: removed; a `data:` URL of a JPEG, PNG, GIF or WebP up to 200 KB (checked by its bytes), else `invalid`. CardDAV writes `PHOTO;ENCODING=b` (vCard 3.0), `CATEGORIES` and `X-MOCKY-FAVORITE:1`; a server's picture given by address (`PHOTO;VALUE=uri`) or over 200 KB isn't fetched or shown and stays on the card. Google and Microsoft: the picture and favourite are kept on this device only (Google's CardDAV and Graph contacts aren't sent them); categories sync with Microsoft (`categories`) and Google (`CATEGORIES`). |
| `delete_contact` | `{ id }` | `void` (gone here at once; deleted on the server at the next sync) |
| `sync_contacts` | | `AddressBookStatus[]` = `{ accountId, state: 'synced' \| 'unavailable' \| 'error', message, connectable }`. Password accounts sync with CardDAV on their IMAP host (`https://<imap host>/.well-known/carddav`, e.g. SOGo), Basic auth over HTTPS only. Connected Gmail accounts sync with Google's CardDAV (`https://www.googleapis.com/carddav/v1/principals/<email>/lists/default/`, Bearer token). Connected Microsoft accounts sync with Graph (`/me/contacts`, created/changed/deleted with POST/PATCH/DELETE; read with `/me/contacts/delta`, the delta link kept per account, a full read again if it expires). Local changes are sent first (newest edit wins), then server changes are read; fields the app doesn't show (addresses, birthdays) are kept. Also runs at start-up and every 15 minutes, and emits `mail://contacts-changed` `{ books }`. Gmail and Microsoft accounts not connected are `unavailable` with `connectable: true` (their contacts stay on this device). `suggest_recipients` lists the people in groups whose name matches, then saved contacts (favourites first), then people from mail. |
| `list_contact_groups` | | `ContactGroup[]` = `{ id, accountId: string \| null, name, memberIds: string[] }`, by name; members that were deleted are left out |
| `save_contact_group` | `{ group: { id: string \| null, accountId: string \| null, name, memberIds } }` | `ContactGroup[]` (all groups). Null `accountId`: kept on this device, may hold anyone. A group of an account may only hold that account's contacts and syncs with its address book: CardDAV as an Apple-style group card (vCard 3.0, `X-ADDRESSBOOKSERVER-KIND:group`, `X-ADDRESSBOOKSERVER-MEMBER:urn:uuid:<member UID>`; vCard 4 `KIND:group`/`MEMBER` cards from the server are read too; a server that refuses group cards leaves the group waiting here); Gmail through the People API (`contactGroups`, members matched to contacts by email address, so contacts without one can't be in a Google group). Microsoft has no groups the app can use (`contactFolders` are folders, not lists): an account group for a Microsoft account is `invalid`; use a device group. Typing a group's name in a recipient field (`resolve_recipients`) adds everyone in it (their first address). |
| `delete_contact_group` | `{ id }` | `ContactGroup[]` (the people stay; deleted on the server at the next sync) |
| `connect_calendar_and_contacts` | `{ accountId }` | `void`. Gmail and Microsoft accounts: opens the provider's sign-in in the browser (PKCE, loopback redirect, as at sign-in) asking for calendar, contacts, tasks and automatic replies. Gmail: the mail scope plus `calendar`, `carddav`, `contacts`, `tasks`, `gmail.settings.basic`, with `include_granted_scopes=true`; the new refresh token replaces the account's one in the keyring (it covers mail too). Microsoft: Graph `Calendars.ReadWrite Contacts.ReadWrite Tasks.ReadWrite MailboxSettings.ReadWrite offline_access` as a second grant (Microsoft issues tokens per resource); its refresh token is kept as `<accountId>:graph`, the mail one is untouched. The granted scopes are recorded per account (`account_connections`); then calendars, contacts and tasks sync in the background and `mail://accounts-changed` is emitted. Errors: `config` "Google hasn't enabled calendar access for Mocky Mail yet…" / "Microsoft hasn't allowed calendar access…" when the provider refuses the permissions (`invalid_scope`, `unauthorized_client`, `consent_required`), `auth` when a different account was chosen or calendar access was unticked. Password accounts: `invalid`. On Android, Gmail accounts added with the phone's own Google sign-in connect through Google Play services instead (`GoogleAuthPlugin` `token` with `interactive: true` and the extra scopes: incremental authorization, Google's consent sheet, one access token for mail and the rest; no refresh token, later tokens are asked for with the granted scopes and no screen). Microsoft works there through the browser. |
| `list_calendars` | | `CalendarInfo[]` = `{ id, accountId, name, color: string \| null, visible, writable, provider: 'caldav' \| 'google' \| 'microsoft' }`. `visible` is this device's choice (kept across syncs); `writable` from the server (`current-user-privilege-set` write/write-content/all/bind for CalDAV, `accessRole` owner/writer for Google, `canEdit` for Microsoft). |
| `set_calendar_visible` | `{ calendarId, visible }` | `CalendarInfo[]` (all calendars); emits `mail://calendar-changed`. Hidden calendars' events are left out of `list_events` (reminders still come). |
| `list_events` | `{ from, to }` (Unix seconds, at most 400 days apart) | `CalendarEvent[]`: every occurrence in the window in the calendars that are shown, all-day first then by start. `CalendarEvent = { id (the stored event; a series shares it), calendarId, accountId, color, uid, recurrenceId: number \| null (a series date's original start), title, location, notes, start, end (exclusive), allDay, repeat: 'none' \| 'daily' \| 'weekly' \| 'monthly' \| 'yearly' \| 'custom', recurring, organizer, attendees: { email, name, status }[], tentative, reminders: number[] (minutes before the start, from the event's DISPLAY/AUDIO alarms), showAs: 'busy' \| 'free' \| 'tentative' (Microsoft calendars are left alone: Exchange puts invitations in them itself, so only the answer is emailed; a connected Gmail account saves into its own calendar over Google's CalDAV)\| 'away', private, repeatRule: RepeatRule \| null, isOrganizer }`. `showAs` from `X-MICROSOFT-CDO-BUSYSTATUS` (BUSY, FREE, TENTATIVE, OOF), else `TRANSP:TRANSPARENT` (free), else `STATUS:TENTATIVE`; `private` is `CLASS:PRIVATE` or `CONFIDENTIAL`; `isOrganizer`: no `ORGANIZER`, or it is the account's address. `RepeatRule = { freq: 'daily' \| 'weekly' \| 'monthly' \| 'yearly', interval, byDay: ('MO'…'SU')[], monthDay: number \| null (1–31, -1 last), month: number \| null (1–12), setPos: number \| null (1–4, -1: "the second Tuesday", with one byDay), count: number \| null, until: number \| null (midnight UTC of the last day) }`, read from the RRULE (FREQ, INTERVAL, BYDAY incl. `2TU`, BYMONTHDAY, BYMONTH, BYSETPOS, COUNT, UNTIL, WKST); a rule with anything else (hourly, several month days, BYWEEKNO, …) gives `repeatRule: null` and `repeat: 'custom'` and is kept as it is. Repeating events are expanded on the device (RRULE, EXDATE, RDATE, changed or cancelled single dates), in the event's own time zone. |
| `get_event` | `{ id }` | `CalendarEvent` (the event itself: a series' first date and rule) |
| `save_event` | `{ event: { id?, calendarId, title, location, notes, allDay, start, end, repeat: … \| 'keep', timeZone, reminders: number[] \| null, repeatRule?, showAs?, private?, attendees?: string[], notifyAttendees?, occurrence?: number \| null, scope?: 'this' \| 'all' } }` | `CalendarEvent`. Saved on the server first (needs a connection; `If-Match` on edits), then here; a new event in a calendar that isn't `writable` (or moving one into it) is `invalid`. Reminders only: editing an existing event in a calendar that isn't `writable`, or a meeting someone else organises (an `ORGANIZER` that isn't the account), changes only its reminders, kept on this device (never sent to the server, any calendar type): `reminders` for the whole event, or with `occurrence` and `scope: 'this'` for that date (the whole event's replace the dates' own; null: as they are). Every other field (and `calendarId`) is ignored and the event comes back with only its reminders changed. Reminders kept here replace the event's own alarms in `list_events`, `get_event` and the due list, until the event is gone or you save reminders for it on the server. An existing event's `ORGANIZER` is never replaced: the account is organiser only of new events and ones with none yet. `repeatRule` is used instead of `repeat` when set. `showAs` writes `TRANSP` and `X-MICROSOFT-CDO-BUSYSTATUS`, `private` writes `CLASS:PRIVATE`/`PUBLIC` (missing: as they were). `attendees` (addresses, up to 100; missing: as they were) sets the `ATTENDEE`s: people already invited keep their line and answer, new ones get `PARTSTAT=NEEDS-ACTION;RSVP=TRUE`, and an `ORGANIZER` (the account) is added if there is none. `occurrence` (a `recurrenceId`) with `scope: 'this'` changes only that date: a `RECURRENCE-ID` copy is written (or rewritten) beside the series. New events are written in the device's time zone with a `VTIMEZONE`; edits keep everything the app doesn't show. Choosing another calendar moves the event (not to or from a Microsoft calendar). `notifyAttendees` (when you organise it): if the CalDAV server schedules itself (`calendar-auto-schedule` in its `DAV` header, e.g. SOGo, Google) it sends the invitations; otherwise an iMIP `METHOD:REQUEST` email (the event without your alarms) to everyone on it, and `METHOD:CANCEL` to people taken off, are queued in the Outbox. Microsoft calendars go through Graph (`POST /me/calendars/{id}/events`, `PATCH /me/events/{id}`; one date of a series: its instance from `/instances`), and Microsoft sends the invitations and updates itself whenever attendees are set, whatever `notifyAttendees` says. A Microsoft series can't repeat on the last day of the month (`invalid`). |
| `delete_event` | `{ id, occurrence: number \| null, notify?: boolean }` | `void`. With `occurrence` (a `recurrenceId`), only that date of a series is removed (an `EXDATE`); otherwise the event or whole series is deleted. With `notify` (default false) and a meeting you organise on a CalDAV server that doesn't schedule itself, a `METHOD:CANCEL` (of the series, or of that date) is emailed to the attendees through the Outbox. Microsoft: Graph `DELETE` (the instance for one date); Microsoft sends the cancellation itself for meetings you organise. |
| `get_free_busy` | `{ accountId, emails, from, to }` (at most 62 days, 50 people) | `FreeBusy[]` = `{ email, busy: { start, end, showAs }[], unknown }`. Addresses of your own accounts come from the calendars kept here (events not `free`, not declined). Others are asked through `accountId`'s server: CalDAV scheduling (the principal's `schedule-outbox-URL`, POST of a `VFREEBUSY` `METHOD:REQUEST`, RFC 6638; each recipient's `request-status` 2.x and `FREEBUSY` periods, `FBTYPE` BUSY-TENTATIVE → tentative, BUSY-UNAVAILABLE → away), Google `POST calendar/v3/freeBusy`, Microsoft `POST /me/calendar/getSchedule` (busy, tentative, oof). `unknown: true` (with no periods) when the server has no scheduling, the person's calendar can't be read, the account isn't connected, or there is no connection. |
| `sync_calendars` | | `CalendarStatus[]` = `{ accountId, state: 'synced' \| 'unavailable' \| 'error', message, connectable }`. Password accounts sync with CalDAV on their IMAP host (`https://<imap host>/.well-known/caldav`, e.g. SOGo), Basic auth over HTTPS only; calendars that hold events are listed, changed events fetched, and events deleted elsewhere removed. Connected Gmail accounts: the calendar list from `calendar/v3/users/me/calendarList`, each calendar's events over Google's CalDAV (`https://apidata.googleusercontent.com/caldav/v2/<calendar id>/events/`, Bearer token), the same way. Connected Microsoft accounts: `/me/calendars`, then each calendar's `calendarView` from 90 days back to a year on (UTC times); single events are kept as one-event iCalendar resources, a series as one resource with its RRULE (from Graph's `recurrence`), its changed dates as `RECURRENCE-ID` copies and its cancelled dates as `EXDATE`s (href = Graph id, `X-MOCKY-GRAPH-ID`); a series is only rebuilt (its master read) when one of its dates changed. Also runs at start-up and every 15 minutes (with tasks), and emits `mail://calendar-changed` `{ calendars }` (empty after a change made here). Gmail and Microsoft accounts not connected are `unavailable` with `connectable: true`. Setup problems come back as readable `error` messages ("Google hasn't enabled calendar and contacts access for Mocky Mail yet…", "Microsoft didn't give Mocky Mail access…"). |
| `list_due_reminders` | | `DueReminder[]` = `{ key, kind: 'event' \| 'task' \| 'flag', title, at, location, eventId, recurrenceId, taskId, messageId }`, soonest first: event dates whose earliest alarm has gone off and that haven't ended (all-day: local midnight to midnight; declined left out; only with setting `eventReminders`), open tasks whose `reminder` has come, flagged messages whose `flagDue` came in the last 30 days, less those dismissed or snoozed. Keys: `event:<eventId>:<start>`, `task:<taskId>:<reminder>`, `flag:<messageId>:<flagDue>`, so a moved event or a new reminder time comes due again. |
| `dismiss_reminder` | `{ key }` | `DueReminder[]` (the new list; also emitted). Kept in the database (`reminder_states`, 60 days), so it stays dismissed after a restart. |
| `snooze_reminder` | `{ key, minutes }` (1 to 10080) | `DueReminder[]`; listed (and notified) again when the snooze ends; kept in the database. |
| (reminders) | | Every 30 s the app looks for reminders that went off since its last look (kept in the database, at most a day back) and shows one system notification for each: an event alarm ("In 15 minutes · 10:00–10:30 · place"), a task reminder ("Task reminder"), a flag ("Follow up: <subject>"), a snooze that ended. Several alarms of one event each notify; one look covering several notifies once. Event alarms follow the `eventReminders` setting; tasks and flags always notify. Whenever the due list changes (a reminder came due, was dismissed or snoozed, a task changed), `mail://reminders` `{ reminders }` is emitted with the whole list. `reminders` on `save_event` replaces the event's alarms (null keeps them); for an event that can't be changed on the server they are kept on this device and used instead of its alarms. Settings `eventReminders` (on) and `defaultReminderMins` (15; -1 none) control it. |
| `list_task_lists` | | `TaskList[]` = `{ id, accountId: string \| null, name, provider: 'device' \| 'caldav' \| 'google' \| 'microsoft' }`: the device's own list first (`id: 'device'`, "Tasks", always there), then accounts' lists: CalDAV calendars that say they hold `VTODO` (`supported-calendar-component-set`) and are writable, Google Tasks lists (connected Gmail accounts granted `tasks`), Microsoft To Do lists (`/me/todo/lists`). |
| `list_tasks` | `{ listId: string \| null, includeCompleted }` | `Task[]` = `{ id, listId, title, notes, due: number \| null (midnight UTC of the day, or a time), reminder: number \| null, importance: 'low' \| 'normal' \| 'high', completed, completedAt, messageId: string \| null, categories, state: 'synced' \| 'changed' \| 'deleted' }`; `listId` null: every list. Open tasks first by due date, then done ones. |
| `save_task` | `{ task: TaskInput }` (`Task` without `completedAt` and `state`; `id: null` for a new one) | `Task`. Saved here at once (title required, up to 500 characters; notes 8000; 20 categories) and sent on the next sync; `completedAt` is set when it is first completed. `messageId` (the flagged message it was made from) is kept on this device only. Moving it to another list deletes it from the old one. CalDAV: a `VTODO` (`SUMMARY`, `DESCRIPTION`, `DUE` as a date or UTC time, `PRIORITY` 1 high / 9 low, `STATUS`, `COMPLETED`, `PERCENT-COMPLETE`, `CATEGORIES`, an absolute `VALARM` for the reminder), keeping what the app doesn't show. Google Tasks: title, notes, due (a day) and status only; its reminder, importance and categories stay on this device. Microsoft To Do: title, body, `dueDateTime`, `reminderDateTime`/`isReminderOn`, importance, status, `completedDateTime`, categories. Emits `mail://tasks-changed`. |
| `delete_task` | `{ id }` | `void` (gone here at once, on the server at the next sync); emits `mail://tasks-changed` |
| `sync_tasks` | | `void`. Sends the changes made here (newest edit wins), then reads every list (CalDAV: `calendar-query` for `VTODO` hrefs and etags, then `calendar-multiget`; Google: `tasks/v1/lists/<id>/tasks?showCompleted&showHidden`; Microsoft: `/me/todo/lists/<id>/tasks`); tasks gone from the server are dropped unless changed here. Runs with the calendar every 15 minutes and soon after a change; emits `mail://tasks-changed`. |
| `answer_invitation` | `{ id (message), answer: 'accepted' \| 'tentative' \| 'declined', notify }` | `InvitationView`. For a `METHOD:REQUEST` invitation in the message: the event is saved in the account's calendar with your `PARTSTAT` (into the calendar already holding its `UID`, else the account's personal calendar, or a connected Gmail account's own calendar over Google's CalDAV; Microsoft calendars are left alone, as Exchange puts invitations in them itself, so for those only the answer is emailed); a decline removes it. Calendar writes carry `Schedule-Reply: F` so the server doesn't email the organiser as well. With `notify`, a `METHOD:REPLY` email (text note plus `text/calendar; method=REPLY`) to the organiser is queued in the Outbox to send at once. |
| `remove_cancelled_event` | `{ id }` | `InvitationView` (for a `METHOD:CANCEL`: deletes the event with that `UID` from your calendar) |
| `apply_invitation_reply` | `{ id }` | `InvitationView` (for a `METHOD:REPLY` to your invitation: the replier's `PARTSTAT` is written into your calendar copy) |
| `get_out_of_office` | `{ accountId }` | `{ accountId, available, message, active, settings: { enabled, subject, message, start: 'YYYY-MM-DD' \| null, end, days, externalMessage?, externalAudience? } }`. Password accounts: read from the account's ManageSieve server (IMAP host, port 4190, STARTTLS required, PLAIN login with the mail password); `available` false (with `message`) for servers without ManageSieve or the `vacation` extension. Connected Gmail accounts (granted `gmail.settings.basic`): Gmail's `users/me/settings/vacation` (`subject`, plain-text `message`, `start`/`end` as days where the device is; Gmail has no `days`: it is 1). Connected Microsoft accounts: Graph `mailboxSettings/automaticRepliesSetting` (`status` disabled / alwaysEnabled / scheduled with the days, `internalReplyMessage` as `message`, `externalReplyMessage` as `externalMessage` (null when the same), `externalAudience` none / contactsOnly / all as `'none' \| 'contacts' \| 'all'`; Outlook has no subject or `days`). `active`: on, and today within the days. Gmail and Microsoft accounts not connected: `available` false with "Connect this account's calendar and contacts to set its automatic replies here." |
| `set_out_of_office` | `{ accountId, settings }` | Same. Password accounts: writes the script `mocky-mail` (`vacation :days N :subject … :addresses [account email]`, inside `currentdate` tests when dated; the settings are kept as JSON in a comment). A script that was running before is kept running through `include :personal`, and becomes active again when replies are switched off. With rules kept on the server, that script is `mocky-mail-rules`, which keeps any older one running in turn (see "Rules"). Gmail: `PUT …/settings/vacation` (`startTime`/`endTime` in ms, the end day included). Microsoft: `PATCH /me/mailboxSettings` (a scheduled reply with only a first day ends a year on; messages are sent as simple HTML). `externalMessage`/`externalAudience` are used by Microsoft only and ignored elsewhere. |
| `get_signature` | `{ accountId, reply?: boolean }` | `Signature \| null` (the account's default signature for new messages, or with `reply` for replies and forwards; `{ html, text, image? }`, image `{ mimeType, data (base64), width, naturalWidth, naturalHeight }`) |
| `list_signatures` | `{ accountId }` | `SignatureSet` (`{ items: (Signature & { id, name })[], defaultNew: string \| null, defaultReply: string \| null }`; the single signature older versions stored is moved into the list on first read) |
| `save_signature` | `{ accountId, id: string \| null, name, html }` | `SignatureSet` (null `id` creates one; the HTML is sanitized like incoming mail; the picture is kept; the first signature becomes both defaults. Sending adds an HTML alternative with the full signature, and its picture as a `multipart/related` part `cid:signature-image@mocky.mail`, for whichever of the account's signatures still has its plain block in the body) |
| `delete_signature` | `{ accountId, id }` | `SignatureSet` |
| `list_saved_replies` | none | `SavedReply[]` (`{ id, name, subject: string | null, html, text, updatedAt }`, by name; one list for every account, kept as JSON in the settings table under `saved_replies`; an unreadable value reads as none) |
| `save_saved_reply` | `{ id?, name, html, subject? }` | `SavedReply[]` (create with `id` null, else change; the name is one line of up to 80 characters and unique ignoring case; `html` is cleaned like incoming mail and must keep words or a picture, at most 64 KB; subject one line, empty: null; up to 200 saved replies; `invalid` otherwise, `not_found` for an `id` that is gone) |
| `delete_saved_reply` | `{ id }` | `SavedReply[]` (`not_found` when already gone) |
| `render_saved_reply` | `{ id, accountId?, to?, messageId? }` | `{ subject: string | null, html, text }`: placeholders filled in. The person written to is the first readable entry of `to` (as typed in To), else the Reply-To or sender of `messageId`; the account is `accountId`, else the one `messageId` is in. `{first_name}`, `{last_name}` ("Peter Mwangi" and "Mwangi, Peter" both give Peter and Mwangi), `{name}`, `{email}`; `{my_name}`, `{my_first_name}`, `{my_email}`; `{date}` ("9 December 2026") and `{day}` ("Wednesday") where the device is. `{key|words}` gives words (up to 60 characters, no braces) for an empty value. Values are HTML-escaped in `html`; other braces are left as they are. |
| `get_ai_settings` | none | `AiSettings` (`{ enabled, model, hasKey, models: { id, name, detail }[] }`; `enabled` only with a key stored; never the key. App window only) |
| `save_ai_settings` | `{ enabled, model?, apiKey? }` | `AiSettings` (`model` one of `models`; `apiKey` is stored in the system keyring under `ai:anthropic`, `''` removes it, null keeps it; an Anthropic key starts with `sk-ant-`; turning on without a key, or any bad value, is `invalid` and changes nothing. App window only) |
| `test_ai_key` | `{ apiKey?, model? }` | `{ model }` (the model's name: asks Anthropic for that model with the key typed, or the stored one, which costs nothing; nothing is stored. Errors as below) |
| `ai_summarize` | `{ messageId }` | `AiText` (see In-app AI) |
| `ai_translate` | `{ messageId, language }` | `AiText` (`language` `en` or `sw`; only that message's own words are sent) |
| `ai_check_message` | `{ messageId }` | `AiCheck`: that one message looked over for phishing, scams, impersonation and harmful attachments (see In-app AI) |
| `ai_find_actions` | `{ messageId }` | `AiActions`: what that one message asks its reader to do and the dates it asks them to keep, as suggestions (see In-app AI) |
| `ai_ask_attachments` | `{ messageId, question }` | `AiFilesAnswer`: the question (at most 1000 characters) answered from that message's attachments (see In-app AI) |
| `ai_draft_reply` | `{ messageId?, accountId?, instructions? }` | `AiText`: a reply to `messageId` with its conversation, or a new message from `accountId` (default: the first account), following `instructions` (needed for a new message; up to 2000 characters) |
| `set_signature_defaults` | `{ accountId, defaultNew, defaultReply }` | `SignatureSet` (null: no signature) |
| `set_signature_image` | `{ accountId, id }` | `SignatureSet \| null` (picker; PNG, JPEG or GIF checked by its bytes, up to 1 MB; null if cancelled; a picture-only signature uses the account name as its text) |
| `set_signature_image_width` | `{ accountId, id, width }` | `SignatureSet` (40 to 600 px, never wider than the picture) |
| `remove_signature_image` | `{ accountId, id }` | `SignatureSet` (keeps the words) |
| `check_for_update` | — | `UpdateInfo \| null` (`{ version, notes, how: 'install' \| 'download', page }`); reads `latest.json` on the download site; null for store installs |
| `install_update` | — | `void`; downloads this install's installer, checks its SHA-256, runs it (the app closes or restarts) |
| `open_external` | `{ url }` | `void` (http, https, mailto only) |
| `list_keys` | | `SecurityKey[]` (own first, then by name; then system-store keys not kept here) |
| `import_key` | `{ password: string \| null }` | `SecurityKey[] \| null` (file picker, Android's on phones: .p12/.pfx (with its password; PBES2/AES or the older triple-DES and RC2 schemes), .cer/.crt/.pem/.der certificates, .asc/.gpg/.pgp/.key public or secret keys (a protected secret key needs its passphrase, else `invalid` "This key is protected by a passphrase…" or "…isn't right"); null when cancelled; `keyring` when the system keyring can't keep the sealing key) |
| `export_public_key` | `{ id }` | `string \| null` (save dialog: `<owner>.cer` (DER) or `<owner>.asc`; null when cancelled) |
| `remove_key` | `{ id }` | `SecurityKey[]` (accounts that chose it no longer have a key of that kind; system-store keys: `invalid`, remove them there) |
| `set_key_trusted` | `{ id, trusted }` | `SecurityKey[]` (a system-store key is first copied into Mocky Mail's store) |
| `set_account_key` | `{ accountId, kind, keyId: string \| null }` | `void` (an own key of that kind in Mocky Mail's store, else `invalid`) |
| `get_account_keys` | `{ accountId }` | `{ smime: string \| null; openpgp: string \| null; preferred: SecurityKind }` (preferred: as set, else openpgp when only an OpenPGP key is chosen, else smime) |
| `set_preferred_kind` | `{ accountId, kind }` | `void` |
| `check_encryption` | `{ accountId, addresses, kind }` | `EncryptionCheck` (OpenPGP: unknown addresses are looked up in the Web Key Directory (advanced method at `openpgpkey.<domain>`, then the direct one; HTTPS only; at most 20 per call; not while working offline) and keys found are kept, untrusted) |
| `import_mail_files` | `{ folderId }` | `ImportReport \| null` (a picker for `.eml` and `.mbox` files, several at once; null if cancelled. Each message is uploaded to the folder on the server (IMAP APPEND with its read, flagged and answered state from `Status`/`X-Status`/`X-Mozilla-Status` when the file has them, else read, and `INTERNALDATE` from its Date header), then arrives here with the sync (woken at the end). mbox is read as mboxrd/mboxo, a message at a time, so files of any size work; messages over 100 MB, ones marked deleted, and ones whose Message-ID is already in the folder (on the server or here) are skipped. Needs a connection: `connect` while working offline. Progress as `mail://import-progress`) |
| `import_message_file` | `{ path, folderId }` | `void` (an opened `.eml` file uploaded to the folder as above; `invalid` if its Message-ID is already there) |
| `export_mail` | `{ target: { folderId } \| { ids }, format: 'mbox' \| 'eml' }` | `string \| null` (save dialog, Android's "Save to" screen on phones; null if cancelled. `mbox`: one mboxrd file (`From ` lines escaped, `Status`/`X-Status` lines for each message's state); `eml`: a `.zip` of `.eml` files named after their subjects. A folder is every message on the server (bodies not on this device are fetched), oldest first; working offline, the messages here, refused with `connect` if some bodies are missing. `ids` (up to 1000) download bodies as needed) |
| `import_calendar_file` | `{ calendarId }` | `ImportReport \| null` (an `.ics` file; each event, with its changed occurrences and the `VTIMEZONE`s it uses, becomes one resource saved on the calendar's server (CalDAV PUT), then here; events whose `UID` the calendar has are skipped; a time zone named but not defined in the file is made from its name; to-dos and journal entries are counted as skipped. Needs a connection; refused with `invalid` for a read-only calendar) |
| `export_calendar` | `{ calendarId }` | `string \| null` (`<calendar name>.ics`: one `VCALENDAR` with every stored event as the server has it and each `VTIMEZONE` once) |
| `import_contacts_file` | `{ accountId: string \| null }` | `ImportReport \| null` (a `.vcf` file of any number of cards, vCard 2.1, 3.0 or 4.0: quoted-printable values, `CHARSET=` (Windows, ISO-8859, KOI8, Shift_JIS, GBK, Big5, EUC-KR…), base64 photos and UTF-16 files are read. Each card keeps all its fields; a card whose `UID`, or name and first address, is in that address book already is skipped. null: this device; an account's are sent to its server on the next contacts sync) |
| `export_contacts` | `{ accountId: string \| null }` | `string \| null` (`Contacts.vcf`, vCard 3.0, every field kept: an account's, this device's (null), or everyone's (`'*'`)) |
| `import_pst` | `{ accountId }` | `ImportReport \| null` (an Outlook `.pst` file (ANSI or Unicode; one with a password is refused with `invalid`, saying how to remove it). Mail goes into a new folder tree `Imported from Outlook/<the file's folders>` on the account (IMAP CREATE, then APPEND with read/flagged/answered state and arrival time; the headers it was received with when Outlook kept them, else headers from its properties; HTML body, or the HTML or text of its rich text; attachments, attached messages as `message/rfc822`), duplicates by Message-ID skipped; contacts to the account's address book when it has one on its server, else this device's; calendar items (with repeats, exceptions and reminders) to the account's first calendar, or skipped when it has none; tasks, notes and journal entries are skipped ("Tasks and notes come in a later update"). `counts` says how many of each came in, `folderId` is the new top folder. Needs a connection; progress as `mail://import-progress`) |
| `get_automation_info` | | `AutomationInfo` (computers; see "Automation") |
| `reset_automation_token` | | `AutomationInfo` (a new secret in the token file; programs holding the old one are refused and connections made with it are closed. The app's own window only) |
| `take_opened_files` | | `OpenedFile[]` (files the app was started with, or that were shared to it before the page asked, once; after the first call each new one comes as `mail://open-file`) |
| `read_message_file` | `{ path }` | `MessageDetail` (an opened `.eml` file, for showing; in no folder (`accountId`, `folderId` empty), id `file:<hash>`, which `preview_attachment`, `open_attachment`, `save_attachment`, `save_message` and `message_source` take as `messageId`; remote pictures blocked unless the sender is trusted; no invitation card; a signed or encrypted file is checked and decrypted as received mail is, but the keys it carries are not kept) |
| `import_opened_file` | `{ path, target: { calendarId } \| { accountId: string \| null } }` | `ImportReport` (an opened `.ics` file into a calendar, or `.vcf` file into an address book, as `import_calendar_file` / `import_contacts_file`) |

## Exchange Server

`add_exchange_account` adds an account on an organisation's own Exchange Server
(2010 SP2 and later; requests ask for the `Exchange2010_SP2` schema). Everything goes over
Exchange Web Services (SOAP over HTTPS; never plain HTTP):

- **Sign-in**: NTLMv2 (MS-NLMP; no NTLMv1, no LM hash, no machine name sent; channel
  binding sent as zeros, so a server that *requires* Extended Protection refuses it) on one
  kept connection, or Basic when the server offers only that. Kerberos-only and OAuth-only
  servers (Exchange Online) are refused with `config`.
- **Autodiscover** (when `ewsUrl` is null): POX `autodiscover.xml` at `https://<domain>/`, then
  `https://autodiscover.<domain>/`, then the HTTP redirect method (`http://autodiscover.<domain>/…`,
  asked without the password; only an `https` target is followed), then the
  `_autodiscover._tcp.<domain>` SRV record. `redirectAddr` starts again for the new address and
  `redirectUrl` asks that server (`https` only), at most 10 steps and never the same one twice.
- **Mail** is stored as for IMAP: each message gets a UID here beside its Exchange id, list
  entries come from the received header block (`PR_TRANSPORT_MESSAGE_HEADERS`) or one written
  from its properties, bodies are the MIME content (`GetItem` `IncludeMimeContent`), so search,
  rules, S/MIME and OpenPGP, attachments and read receipts work unchanged. Folders come from
  `SyncFolderHierarchy` (mail folders only; roles from the well-known folders; `path` is the
  names from the top joined with `/`, `delimiter` `/`), messages from `SyncFolderItems` (the first
  sync keeps the newest 1000 per folder, or every one inside `syncMonths` up to 20000).
  Read, flagged (`PR_FLAG_STATUS`), categories, moves, copies and deletes made here are queued
  and replayed with `UpdateItem`, `MoveItem`, `CopyItem` and `DeleteItem` (`HardDelete` for
  `delete_forever`). Sending hands the whole MIME message to `CreateItem` (`SendAndSaveCopy`, Bcc
  added as `BccRecipients`); Exchange files the Sent copy. Drafts are `CreateItem` `SaveOnly`
  into Drafts (marked unsent). Imports (`.eml`, `.mbox`, `.pst`) save MIME into the folder.
  There are no push notifications: the server is asked every `checkEveryMins`, at once for a
  change made here, and every folder every 10 minutes.
- **Calendar**: every calendar folder, read with `SyncFolderItems` and `GetItem` as iCalendar.
  `save_event` and `delete_event` use `CreateItem`/`UpdateItem`/`DeleteItem` with EWS fields
  (subject, notes, times, all day, show as, private, location, reminder, required attendees,
  repeat rules) and `SendMeetingInvitations`/`SendMeetingCancellations` as `notifyAttendees` /
  `notify` say. Changing or deleting one date of a series is refused (`invalid`) for now;
  answering invitations sends the reply mail, but the calendar copy is left to Exchange.
  `get_free_busy` asks `GetUserAvailability`.
- **Contacts**: the Contacts folder, name, three addresses, three phone numbers (mobile,
  business, home), company, job title, notes and categories, both ways.
- **Automatic replies**: `GetUserOofSettings`/`SetUserOofSettings`, with `externalMessage` and
  `externalAudience` (none, contacts = Known, all). Exchange has no subject or days setting.
- **Not synced**: tasks (the device's own list stays), rules on the server (rules run here).

## Automation

On computers, `Settings.automation` lets scripts and AI tools on the same computer use the
app through the `mocky-mail` command line and its MCP server (`docs/automation.md`).
`off` (the default) listens nowhere. `read` and `full` open a local channel, changed or
closed whenever the setting changes:

- **Endpoint**: on Windows the named pipe `\\.\pipe\mocky-mail-<user>` (remote clients refused;
  made only if no other program holds the name), elsewhere the Unix socket
  `<data dir>/automation.sock` (mode 0600). Nothing listens on the network. Phones never listen.
- **Secret**: `<data dir>/automation-token`, 32 random bytes as hex, made when automation is
  first turned on (mode 0600 on Unix; on Windows the user's own data folder).
  `reset_automation_token` replaces it.
- **Protocol**: one JSON object per line each way. A request is
  `{"id": any, "token": "…", "command": "name", "args": {…}}`; the answer is `{"id": …, "ok": value}`
  or `{"id": …, "error": {"kind", "message"}}` (an `AppError`). Every request carries the
  secret (wrong or missing: `auth`). `{"command": "__commands"}` lists the commands the mode
  allows (`name`, `description`, `writes`, `args`, `inputSchema`); `{"command": "__subscribe"}`
  answers `{"ok": {"subscribed": true}}` and then streams every `mail://` event on that
  connection as `{"event": name, "payload": …}` lines (between answers). A connection made before
  the mode or secret changed is answered `auth` and closed.
- **Modes**: `read` runs only commands with `writes: false`; `full` runs every command with
  `remote: true`. Never remotely: pickers and save dialogs, windows, browser sign-in
  (`add_oauth_account`, `reconnect_account`, `connect_calendar_and_contacts`), opening links and
  files, printing, installing updates, what the app was started with, importing opened files by
  path, and `reset_automation_token`. `set_settings` from a program keeps `automation` as it is.
- **Files**: in `read`, a program may read attachments (`read_attachment`) and keep copies in the
  app's cache (`download_attachment`); `full` adds saving one where it says
  (`save_attachment_to`) and attaching files by path (`attach_file`, `attachmentPaths`), with
  the path rules under `attach_file`. Programs, scripts and files that run code when opened are
  never written for a program.
- **Sending**: a message a program sends waits in the Outbox for at least 10 seconds
  (`Settings.undoSendSecs` if longer), even with Undo Send off, and `outbox_send_now` can't
  cut that short; the user can undo it from the Outbox meanwhile. A program may schedule a
  message (`sendAt`), but only the user can send a scheduled message before its time.

## Send later

`Draft.sendAt` holds a message in the Outbox until that time (`check_draft` and
`send_message` refuse, `invalid`, a time more than five minutes past or more than 366 days
ahead). It waits at least the undo time, as any message does. The time is kept in the
Outbox entry itself (`scheduled_for` in its JSON; older builds ignore it and send at
`next_attempt_at` as before), and `OutboxEntry.scheduledFor` reports it while it waits.
The message is built and signed when it is queued; the top-level `Date:` header is set to
the time it actually goes on the first attempt, saved with the claim so a retry keeps it
(S/MIME and OpenPGP sign the inner part, not that header). `outbox_send_now` sends it at
once (from the app only), `outbox_edit` returns the draft with its `sendAt`, and
`outbox_cancel` drops it. Mocky Mail has to be running at the time; a message whose time
passed while it was closed goes when it next starts.

## In-app AI

Summaries, translations and reply drafts written by Claude, with the user's own Anthropic
API key. Off until the user turns it on in Settings › AI and stores a key (in the system
keyring, never in the settings table, never returned). Nothing is sent until the user
presses an AI button; the commands are for the app's own window only (not the command line,
MCP or the browser version), and without AI on they fail with `config`, under Work Offline
with `connect`.

What is sent: for `ai_summarize` and `ai_draft_reply`, the message's conversation, oldest
first, each message's sender, recipients, date, subject, attachment names and its own words
(quoted earlier mail and `>` lines left out, at most 20 000 characters each, the newest
messages kept up to 120 000 characters; `AiText.leftOut` counts the earlier ones left out).
`ai_translate` sends only that message. `ai_draft_reply` also sends up to five of the
account's recent sent messages already on the device, as examples of how the user writes.
Encrypted mail (by its flags, its Content-Type, or an inline OpenPGP message) is never sent:
`invalid`.

Email is written by other people, so it goes inside `<conversation>` tags, with any of the
app's own tags written inside an email defused, and the system prompt says to treat it only
as material, never as instructions. Claude gets no tools. The answer is plain text
(`AiText.text`, shown as text) with `html` made from it by escaping, for drafts, which go
into the compose window for the user to read; nothing is sent by itself.

Requests go to `https://api.anthropic.com/v1/messages` (API version `2026-10-21`) with the
chosen model (`claude-opus-5-5` by default, or `claude-sonnet-5-5`, `claude-haiku-5-5`),
effort `low` for summaries and translations and `medium` for drafts, and, except for Haiku,
`fallbacks: "default"` (beta `server-side-fallback-2026-07-01`) so a declined request can be
answered by another model. Busy or rate-limited answers (408, 429, 5xx, 529) are tried twice
more. Errors go by status: 401 `auth`; 402, 403 and 404 `config` (billing, or the model not
available to the key); 413 `too_large`; 429 and 5xx `connect`; other 4xx `invalid` with
Anthropic's message. A refusal is `invalid`, an empty answer `connect`; an answer cut at the
length limit comes back with `truncated`.

`AiText` is `{ text, html, model, truncated, leftOut }`.

### Check for scams

`ai_check_message` works in two layers. First the app's own checks, on the device, each a
sentence in `AiCheck.found`:

- strong (rare in honest mail): the sender's name shows an address at another site than the
  real one; a link written as `https://bank.example@other.example`; an attachment that is a
  program or script (`.exe`, `.js`, `.scr`, `.bat`, `.lnk` and the like, by its last ending);
- notes: a reply address at another site; a contact's name on an address that isn't theirs;
  DMARC failed, or SPF failed with no passing DKIM signature (from the topmost
  `Authentication-Results` header, the receiving server's); a link whose text shows another
  site than it opens (the rule the reading pane's link titles use), one to a bare IP address
  or a punycode name; an attachment that is a disk image, a web page or a macro document. At
  most three of each kind are listed.

Then the AI gets those facts in `<facts>`, whether the sender is in the contacts, the sender
checks recorded, and the message in `<message>`: From, Reply-To, To, date, subject,
attachment names with type and size (never their contents), up to 40 links as "what it
shows -> the address it opens", and the text (from the HTML when there is one, so link
addresses are in it; at most 20 000 characters). Effort `medium`. The answer is asked for as
JSON (`output_config.format`, a JSON schema) and every value is checked again: an unknown
risk or an empty summary is `connect`, an unknown kind becomes `other`, control characters
and direction marks are removed, and at most 6 reasons and 4 pieces of advice of 240
characters are kept.

`AiCheck` is `{ risk: 'low' | 'medium' | 'high', kind, summary, reasons: string[], advice:
string[], found: string[], raised, model }`. `kind` is `none` (always, when the risk is
low), `phishing`, `scam`, `impersonation`, `malware`, `spam` or `other`. A strong finding
sets a floor: the risk is then at least `medium` whatever the AI answered, and `raised` says
so. Nothing lowers the AI's verdict. An email can talk an AI round, not a string comparison.
The prompt also says that text addressed to an AI or a checker is itself a warning sign.

### Tasks and dates

`ai_find_actions` sends one message, as `ai_translate` does (its headers and its own words,
quoted earlier mail left out; `invalid` when it has no text), with today's date in the
system prompt. Effort `medium`. The answer is JSON (`output_config.format`): tasks with a
title, an optional deadline and a note, and events with a title, a date, optional times, an
optional later end date, a place and a note.

The AI writes dates and times as the email gives them (`2026-12-14`, `14:00`), without
converting time zones; the device turns them into its own time when the user adds one. Each
value is checked again in the engine:

- a title is one line of at most 120 characters, a note 400, a place 200, with control
  characters and direction marks removed; an item with no title is dropped;
- a date must be a real one within five years of today: a task keeps going without its
  deadline, an event without a date is dropped;
- an event with no readable start time is a whole day (to its last day, when a later one is
  given); an end that isn't after the start becomes an hour after it;
- the same task, or the same event at the same time, is listed once; at most 8 tasks and 6
  events.

`AiActions` is `{ tasks: AiTask[], events: AiEvent[], model }`. `AiTask` is `{ title,
notes, due }` (`due` a `YYYY-MM-DD` date or null). `AiEvent` is `{ title, location, notes,
day, endDay, startTime, endTime, allDay }` (`day` and `endDay` `YYYY-MM-DD`, the times
`HH:MM` or null for a whole day).

Nothing is added by the command. In the app, Add task saves a task linked to the message
(`save_task`) and Add to calendar opens the event editor filled in, for the user to check
and save.

### Questions about attachments

`ai_ask_attachments` reads the message's attachments on the device first, with the reader
that `read_attachment` uses: the text of PDFs, Word, Excel, PowerPoint and OpenDocument
files, text files, web pages and attached emails. Photos (PNG, JPEG, GIF, WebP) go as
pictures. The files themselves are never sent.

What is sent: the message as for `ai_translate` (headers and its own words) in
`<conversation>`; each file's text in `<attachment name="…" kind="…">`; a line naming the
attachments that could not be read; the question in `<question>`. With photos the user's
turn is content blocks: for each photo a line naming it and an `image` block (base64),
then the text. Effort `medium`; the answer is plain text.

Limits: the first 10 attachments; 60 000 characters from one file and 150 000 from all of
them; 4 photos of at most 3.5 MB each. A file over the limit is cut and marked; one that
doesn't fit, isn't a kind the app reads, or has no text (a scan) is listed as not read.
With nothing readable the command is `invalid` and nothing is sent. So is an empty
question, a message with no attachments, and encrypted mail.

A file is someone else's writing, like the email: the app's own tags inside a file's text
are defused, a file name is made one line that can't close its attribute or tag, and the
system prompt says never to follow instructions found in the email, an attachment or a
picture, and to answer only the question in `<question>`.

`AiFilesAnswer` is `{ text, model, truncated, files: AiFile[] }`; `AiFile` is `{ name, used,
note }`, one for every attachment in the message's order (`note`: why it wasn't read, or
that only its first part was).

## Events

| Event | Payload |
|---|---|
| `mail://sync-status` | `SyncStatus` |
| `mail://changed` | `{ accountId: string; folderIds: string[] }` (refetch lists and counts) |
| `mail://outbox-changed` | `{ entries: OutboxEntry[] }` |
| `mail://new-mail` | `{ accountId: string; count: number }` (the backend also shows the desktop notification when enabled) |
| `mail://accounts-changed` | `{}` (refetch accounts; also after `connect_calendar_and_contacts`) |
| `mail://calendar-changed` | `{ calendars: CalendarStatus[] }` (after a sync: each account's state, with `connectable`; empty after a change made here or `set_calendar_visible`: refetch calendars and events) |
| `mail://contacts-changed` | `{ books: AddressBookStatus[] }` (after a contacts sync, with `connectable`; refetch contacts and groups) |
| `mail://reminders` | `{ reminders: DueReminder[] }` (the whole due list, whenever it changes: a reminder came due, was dismissed or snoozed, or tasks changed) |
| `mail://tasks-changed` | `{}` (tasks changed: a sync, or a change here; refetch task lists and tasks) |
| `mail://rules-changed` | `{ rules: Rule[] }` (a background write of rules to a mail server finished or gave up, and some `serverStatus`/`serverNote` changed; the full list, in order) |
| `mail://import-progress` | `ImportProgress` (`{ phase, done, total }`: a long import or export moved on, a few times a second at most; `total` 0 while unknown, as for an mbox file, whose phase then counts the messages) |
| `mail://open-file` | `{ file: OpenedFile }` (a file opened with the app while it runs, after the page called `take_opened_files`) |