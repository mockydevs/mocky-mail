// Types for the interface/backend contract in docs/ipc.md. Keep this file in
// step with that document; field names and tags must match exactly.

export const APP_ERROR_KINDS = [
  'auth',
  'connect',
  'tls',
  'config',
  'not_found',
  'invalid',
  'too_large',
  'storage',
  'keyring',
  'internal',
] as const;
export type AppErrorKind = (typeof APP_ERROR_KINDS)[number];

export interface AppError {
  kind: AppErrorKind;
  /** Safe to show; never contains passwords or tokens. */
  message: string;
  /**
   * Microsoft 365 sign-in refused because the organisation lets only an
   * administrator approve new apps: the page an administrator opens to
   * approve Mocky Mail for everyone there (no personal data in it).
   */
  adminConsentUrl?: string;
}

export type Security = 'tls' | 'starttls';
export interface ServerConfig {
  host: string;
  port: number;
  security: Security;
}
export type AuthKind = 'password' | 'google' | 'microsoft' | 'exchange';

export interface Account {
  id: string;
  email: string;
  displayName: string;
  auth: AuthKind;
  /** Unix seconds. */
  createdAt: number;
  /** Hex colour assigned by the backend from a fixed palette. */
  color: string;
  imap: ServerConfig;
  smtp: ServerConfig;
  sizeLimitBytes: number | null;
  /** `imap`: IMAP and SMTP (with CalDAV/CardDAV, Google or Microsoft Graph for calendars); `ews`: Exchange Web Services for mail, calendar and contacts. */
  protocol?: 'imap' | 'ews';
  /** Place in the sidebar; accounts are listed by it, lowest first. */
  sortOrder: number;
  /** Months of mail kept in full on this device; older mail keeps its headers and preview. null: all. */
  syncMonths: number | null;
}

export type FolderRole = 'inbox' | 'sent' | 'drafts' | 'archive' | 'junk' | 'trash' | 'all' | 'flagged' | 'other';

export interface Folder {
  id: string;
  accountId: string;
  name: string;
  path: string;
  role: FolderRole;
  unread: number;
  total: number;
  /** Hierarchy separator: nest folders by splitting `path` on it. */
  delimiter: string | null;
  /** Listed under Favourites at the top of the sidebar. */
  favorite: boolean;
}

export interface Mailbox {
  name: string | null;
  address: string;
}

export interface MessageListItem {
  id: string;
  accountId: string;
  folderId: string;
  from: Mailbox | null;
  to: Mailbox[];
  subject: string;
  preview: string;
  /** Unix seconds. */
  date: number | null;
  unread: boolean;
  flagged: boolean;
  answered: boolean;
  hasAttachments: boolean;
  /** Kept at the top of its folder. */
  pinned: boolean;
  /** From the Importance / X-Priority headers, or set here. */
  importance: Importance;
  /** Category names (see `Category`), in the order they were added. */
  categories: string[];
  /** Flagged with a due date: Unix seconds; a reminder comes then. */
  flagDue: number | null;
  /** Size of the whole message in bytes. */
  size: number;
  /** Signed (S/MIME or OpenPGP), whatever the result of checking it. */
  signed?: boolean;
  /** Encrypted (S/MIME or OpenPGP). */
  encrypted?: boolean;
  /** Messages in this conversation shown by the list (1, or missing, when not grouped). */
  threadCount?: number;
  /** Their ids, newest first, when grouped. Actions on the row apply to all of them. */
  threadIds?: string[];
}

/** How the in-app preview shows an attachment. */
export type PreviewKind = 'image' | 'pdf' | 'text';

export interface AttachmentMeta {
  index: number;
  fileName: string;
  mimeType: string;
  size: number;
  /** Null: no in-app preview; open it in another app or save it. */
  preview: PreviewKind | null;
}

export type MessageDetail = MessageListItem & {
  cc: Mailbox[];
  /** Only a draft still has its Bcc. */
  bcc?: Mailbox[];
  replyTo: Mailbox[];
  /** Already sanitized. Render only in <iframe sandbox="allow-popups">; the backend routes link popups to the system browser. */
  html: string | null;
  text: string | null;
  blockedRemoteImages: number;
  /** Pictures load because the sender (or their domain) is in the trusted list. */
  imagesTrusted?: boolean;
  /** The digital signature on the message and what checking it found; null when unsigned. */
  signature?: SignatureCheck | null;
  /** The message was encrypted: `decrypted` (shown here), or `locked` with why (no key, PIN refused…). */
  encryption?: { kind: SecurityKind; state: 'decrypted' | 'locked'; detail: string | null } | null;
  /** The sender asked for a read receipt. `answered`: one was sent or declined here already. */
  readReceipt?: { requestedBy: string; answered: boolean } | null;
  attachments: AttachmentMeta[];
  messageIdHeader: string | null;
  /** In-Reply-To of this message (for continuing a saved reply draft). */
  inReplyTo: string | null;
  references: string[];
  /** A meeting invitation, cancellation or answer in the message. */
  invitation?: InvitationView | null;
};

/** Automatic replies (out of office), kept on the mail server. */
export interface Vacation {
  enabled: boolean;
  subject: string;
  message: string;
  /** First day, `YYYY-MM-DD`; null from now. */
  start: string | null;
  /** Last day, `YYYY-MM-DD`; null until switched off. */
  end: string | null;
  /** Days before the same sender gets the reply again. */
  days: number;
  /** Microsoft accounts: a different reply for people outside your organisation (null: same as `message`). */
  externalMessage?: string | null;
  /** Microsoft accounts: who outside your organisation gets a reply. */
  externalAudience?: 'none' | 'contacts' | 'all';
}

/** An account's automatic replies. */
export interface OutOfOffice {
  accountId: string;
  /** The server can send automatic replies for this account. */
  available: boolean;
  /** Why not, in plain words. */
  message: string | null;
  /** Replies are on at the server now. */
  active: boolean;
  settings: Vacation;
}

/** Your answer to an invitation. */
export type Answer = 'accepted' | 'tentative' | 'declined';

/** A meeting invitation in an email, with what your calendar knows of it. */
export interface InvitationView {
  /** `REQUEST` (invitation or update), `CANCEL`, `REPLY` (someone's answer), `PUBLISH`. */
  method: string;
  /** The event; `id`/`calendarId` are not set (it may not be in a calendar). */
  event: Omit<CalendarEvent, 'id' | 'calendarId' | 'accountId' | 'color'>;
  sequence: number;
  /** Your answer as listed in the invitation. */
  myStatus: string | null;
  /** For a `REPLY`: who answered, with their answer in `status`. */
  replier: EventPerson | null;
  /** The same event in your calendar. */
  calendarEventId: string | null;
  /** Your answer as saved in your calendar. */
  savedStatus: string | null;
  /** For a `REPLY`: your calendar doesn't show this answer yet. */
  replyPending: boolean;
  /** The account has a calendar to save to. */
  hasCalendar: boolean;
}

export type ReadFilter = 'all' | 'unread' | 'flagged' | 'attachments' | 'toMe' | 'pinned';

/** How the list is ordered. Pinned messages come first in folder views either way. */
export type ListSort = 'date' | 'from' | 'subject' | 'size';

export type Importance = 'low' | 'normal' | 'high';

export type SearchScope = 'folder' | 'subfolders' | 'account' | 'all';

/** One piece of a parsed search, for showing the query back as chips. */
export interface SearchTerm {
  /** `text` for plain words and phrases; otherwise the operator without its colon. */
  field: 'text' | 'from' | 'to' | 'cc' | 'subject' | 'body' | 'has' | 'is' | 'category' | 'before' | 'after' | 'in' | 'larger' | 'smaller';
  value: string;
  negated: boolean;
  /** Joined to the next term by OR (absent otherwise). */
  orWithNext?: boolean;
}

/** The result of parsing a search box query. */
export interface ParsedSearch {
  terms: SearchTerm[];
  /** Plain-language problems, e.g. "after: needs a date like 2026-10-01". */
  errors: string[];
}

/** What a rule looks at. */
export type RuleConditionKind =
  | 'from' | 'to' | 'cc' | 'toOrCc' | 'subject' | 'body' | 'subjectOrBody' | 'header'
  | 'hasAttachment' | 'importance' | 'sizeOver' | 'sizeUnder' | 'category' | 'toMe' | 'onlyToMe';

export interface RuleCondition {
  kind: RuleConditionKind;
  /**
   * Words or addresses for the text kinds (several, comma-separated: any of
   * them matches; case-insensitive "contains"); a header name and words as
   * `Name: words` for `header`; `high`/`normal`/`low` for `importance`;
   * kilobytes for the size kinds; the category name for `category`. Unused
   * for `hasAttachment`, `toMe`, `onlyToMe`.
   */
  value: string;
}

export type RuleActionKind =
  | 'move' | 'copy' | 'categorize' | 'flag' | 'clearFlag' | 'clearCategories'
  | 'markRead' | 'setImportance' | 'delete' | 'notify' | 'pin';

export interface RuleAction {
  kind: RuleActionKind;
  /** For move/copy. A folder of the rule's account (rules for all accounts can only use `role`). */
  folderId?: string | null;
  /** For move/copy in a rule for all accounts: the folder with this role in each account. */
  role?: FolderRole | null;
  /** For categorize. */
  category?: string | null;
  /** For setImportance. */
  importance?: Importance | null;
}

export interface Rule {
  id: string;
  name: string;
  enabled: boolean;
  /** null: every account. */
  accountId: string | null;
  /** `all`: every condition must match; `any`: one is enough. No conditions: every message. */
  match: 'all' | 'any';
  conditions: RuleCondition[];
  /** The rule skips a message that matches any of these. */
  exceptions: RuleCondition[];
  actions: RuleAction[];
  /** Later rules don't run on a message this rule matched. */
  stopProcessing: boolean;
  /** Also write it to the mail server (Sieve), so it runs when this device is off. */
  keepOnServer: boolean;
  /** Read only. `local`: runs here only; `server`: also on the server; `unsupported`: the server can't run it (says why in `serverNote`). */
  serverStatus: 'local' | 'server' | 'unsupported';
  serverNote: string | null;
  /** Lower runs first. */
  order: number;
}

export type RuleInput = Omit<Rule, 'id' | 'serverStatus' | 'serverNote' | 'order'> & { id: string | null };

export interface RuleRunResult {
  /** Messages looked at. */
  checked: number;
  /** Messages at least one rule matched. */
  matched: number;
}

/** A sender whose remote pictures always load. */
/** Check Names: what the recipients typed in a field resolve to. */
export interface RecipientCheck {
  /** Recognised addresses, with names from your contacts filled in. */
  resolved: Mailbox[];
  /** A name that matches more than one contact: pick one. */
  ambiguous: { input: string; candidates: Mailbox[] }[];
  /** Neither an address nor a known contact. */
  invalid: string[];
}

export type SecurityKind = 'smime' | 'openpgp';

/** What checking a message's digital signature found. */
export interface SignatureCheck {
  kind: SecurityKind;
  /**
   * `verified`: valid, and the signer is trusted (a certificate from a trusted
   * authority for S/MIME; a key you trust for OpenPGP). `unverifiedSigner`:
   * the signature is valid but who made it isn't proven. `changed`: the
   * message was changed after signing. `unknown`: it couldn't be checked
   * (missing key, unsupported algorithm, revoked or expired certificate…).
   */
  result: 'verified' | 'unverifiedSigner' | 'changed' | 'unknown';
  /** Who signed, as far as the signature says. */
  signer: { name: string | null; address: string | null; fingerprint: string | null; issuer: string | null } | null;
  /** The signer's address doesn't match the From address. */
  fromMismatch: boolean;
  /** Plain-language explanation of the result. */
  detail: string;
  /** When it was signed (Unix seconds), if the signature says. */
  signedAt: number | null;
}

/** A certificate or key on this device, yours or someone else's. */
export interface SecurityKey {
  id: string;
  kind: SecurityKind;
  /** The name on it. */
  owner: string;
  addresses: string[];
  fingerprint: string;
  /** Unix seconds; null: doesn't expire. */
  expires: number | null;
  canSign: boolean;
  canEncrypt: boolean;
  /** Has the private part (it is yours). */
  isOwn: boolean;
  /** Where it lives: the system store, a hardware token, gpg-agent, or Mocky Mail's own store. */
  source: 'windows' | 'keychain' | 'pkcs11' | 'gpg' | 'android' | 'mocky';
  /** For other people's keys: you've said it really is theirs. */
  trusted: boolean;
}

/** Whether a message to these recipients can be encrypted. */
export interface EncryptionCheck {
  kind: SecurityKind;
  /** Each recipient, and whether their key or certificate is known. */
  recipients: { address: string; canEncrypt: boolean }[];
  /** The account has a key of this kind to sign and to encrypt to itself. */
  ownKey: boolean;
}

/** What an import brought in. */
export interface ImportReport {
  /** Items that came in (messages, events, contacts…). */
  imported: number;
  /** Items left out (duplicates, unreadable, too large). */
  skipped: number;
  /** Plain-language notes on what was left out and why (at most 50). */
  problems: string[];
  /** For a .pst file: how many of each kind came in. */
  counts?: { messages: number; contacts: number; events: number; tasks: number; notes: number };
  /** Where imported mail went (a folder created for it), if any. */
  folderId?: string | null;
}

/** A long import or export under way (mail://import-progress). */
export interface ImportProgress {
  /** What is being done, e.g. "Reading Inbox" or "Uploading messages". */
  phase: string;
  done: number;
  /** 0 while unknown. */
  total: number;
}

/** A file the app was asked to open (double-clicked, "Open with", or shared to it on Android). */
export interface OpenedFile {
  kind: 'eml' | 'ics' | 'vcf';
  path: string;
  name: string;
}

/** How the command line and MCP server connect to the running app. */
export interface AutomationInfo {
  /** Settings.automation. */
  mode: 'off' | 'read' | 'full';
  /** The local channel tools connect to (a named pipe on Windows, a socket elsewhere); null when off. */
  endpoint: string | null;
  /** The file holding the secret tools present, readable only by you. */
  tokenFile: string | null;
  /** The command-line program, if installed with the app. */
  cliPath: string | null;
  /** An MCP client configuration (JSON) to paste into Claude Desktop or another MCP client. */
  mcpConfig: string | null;
}

export interface ImageSender {
  /** An address, or a domain when `wholeDomain`. */
  sender: string;
  wholeDomain: boolean;
}

/** A colour category. Names are unique (case-insensitive) across all accounts. */
export interface Category {
  name: string;
  /** Hex colour, `#rrggbb`. */
  color: string;
}

export interface ListQuery {
  /** null = all accounts (unified). */
  accountId: string | null;
  folderId: string | null;
  role: FolderRole | null;
  filter: ReadFilter;
  search: string | null;
  offset: number;
  /** At most 200. */
  limit: number;
  /** Focused Inbox: only this half of inbox folders (other folders ignore it). */
  focus?: Focus | null;
  /** Default `date`. */
  sort?: ListSort;
  /** Default true: newest, Z–A, largest first. */
  descending?: boolean;
  /**
   * Where `search` looks. Default `folder`: the open view only. `subfolders`
   * adds the folders below it, `account` the whole account, `all` every
   * account. `search` takes the query language in docs/ipc.md ("Search").
   */
  searchScope?: SearchScope;
}

/** What a mailto: link asks to fill in a new message with. */
export interface Mailto {
  to: string;
  cc: string;
  bcc: string;
  subject: string;
  body: string;
}

/** Focused Inbox halves: people, and newsletters and notifications. */
export type Focus = 'focused' | 'other';

export interface MessagePage {
  items: MessageListItem[];
  total: number;
}

export interface DraftAttachment {
  path: string;
  fileName: string;
  size: number;
}

/** A newer version of the app. `install`: the app can update itself; `download`: open `page`. */
export interface UpdateInfo {
  version: string;
  notes: string;
  how: 'install' | 'download';
  page: string;
}

/** A saved contact. `accountId` null: kept on this device only. */
export interface Contact {
  id: string;
  accountId: string | null;
  uid: string;
  name: string;
  emails: string[];
  phones: string[];
  organization: string;
  title: string;
  notes: string;
  /** Shown first in People and in recipient suggestions. */
  favorite: boolean;
  /** Category names (the same categories as mail). */
  categories: string[];
  /** A small picture as a `data:` URL, or null. */
  photo: string | null;
  /** `changed` or `deleted`: waiting to be sent to the server. */
  state: 'synced' | 'changed' | 'deleted';
}

/** A named group of contacts (a contact list). Typing its name in a recipient field adds everyone in it. */
export interface ContactGroup {
  id: string;
  /** null: kept on this device only. */
  accountId: string | null;
  name: string;
  memberIds: string[];
}

/** A contact as typed in the editor. */
export interface ContactInput {
  id?: string;
  accountId: string | null;
  name: string;
  emails: string[];
  phones: string[];
  organization: string;
  title: string;
  notes: string;
  favorite?: boolean;
  categories?: string[];
  /** A `data:` URL; null removes it; missing leaves it as it is. */
  photo?: string | null;
}

/** Whether an account's contacts sync with its server. */
export interface AddressBookStatus {
  accountId: string;
  state: 'synced' | 'unavailable' | 'error';
  message: string | null;
  /** A Gmail or Microsoft account that can be connected with connectCalendarAndContacts. */
  connectable?: boolean;
}

/** A calendar on an account's mail server. */
export interface CalendarInfo {
  id: string;
  accountId: string;
  name: string;
  /** `#RRGGBB` or `#RRGGBBAA` from the server, if it has one. */
  color: string | null;
  /** Shown in the calendar views (a choice kept on this device). */
  visible: boolean;
  /** Events can be added and changed. */
  writable: boolean;
  provider: 'caldav' | 'google' | 'microsoft';
}

/** A custom repeat rule (RRULE), for the repeat dialog. */
export interface RepeatRule {
  freq: 'daily' | 'weekly' | 'monthly' | 'yearly';
  /** Every N days/weeks/months/years. */
  interval: number;
  /** Weekdays for weekly, or with `setPos` for "second Tuesday": `MO`…`SU`. */
  byDay: string[];
  /** Day of the month for monthly/yearly by date. */
  monthDay: number | null;
  /** Month (1–12) for yearly. */
  month: number | null;
  /** 1–4 or -1 (last), with one `byDay`: "the second Tuesday". */
  setPos: number | null;
  /** End after this many times, or */
  count: number | null;
  /** end on this day (Unix seconds), or neither: forever. */
  until: number | null;
}

/** How an event shows you in free/busy. */
export type ShowAs = 'busy' | 'free' | 'tentative' | 'away';

/** How an event repeats. `custom`: a rule the editor can't show (kept as it is). */
export type Repeat = 'none' | 'daily' | 'weekly' | 'monthly' | 'yearly' | 'custom';

/** Someone on an event. */
export interface EventPerson {
  email: string;
  name: string | null;
  /** `accepted`, `declined`, `tentative`, `needs-action`. */
  status: string | null;
}

/** One occurrence of an event: a single event, or one date of a series. */
export interface CalendarEvent {
  /** The stored event (a whole series shares it). */
  id: string;
  calendarId: string;
  accountId: string;
  color: string | null;
  uid: string;
  /** One date of a series: its original start, which names it. */
  recurrenceId: number | null;
  title: string;
  location: string;
  notes: string;
  /** Unix seconds. All-day: midnight UTC of the first day. */
  start: number;
  /** Unix seconds, exclusive. All-day: midnight UTC after the last day. */
  end: number;
  allDay: boolean;
  repeat: Repeat;
  recurring: boolean;
  organizer: EventPerson | null;
  attendees: EventPerson[];
  tentative: boolean;
  /** Reminders, minutes before the start (0: at the start). */
  reminders: number[];
  showAs: ShowAs;
  /** Others with access to the calendar see only "busy". */
  private: boolean;
  /** The full rule, for the repeat dialog; null when not repeating. */
  repeatRule: RepeatRule | null;
  /** You organise it (you can change it and invite people). */
  isOrganizer: boolean;
}

/** An event from the editor. `repeat: 'keep'` leaves a series' rule alone. */
export interface EventInput {
  id?: string;
  calendarId: string;
  title: string;
  location: string;
  notes: string;
  allDay: boolean;
  start: number;
  end: number;
  repeat: Exclude<Repeat, 'custom'> | 'keep';
  /** The device's time zone, such as `Africa/Nairobi`. */
  timeZone: string;
  /** Reminders, minutes before; null leaves an edited event's reminders as they are. */
  reminders: number[] | null;
  /** Used instead of `repeat` when set (a custom rule from the repeat dialog). */
  repeatRule?: RepeatRule | null;
  showAs?: ShowAs;
  private?: boolean;
  /** Invite these people (addresses). Missing: leave the attendees as they are. */
  attendees?: string[];
  /** Send invitations, updates or cancellations to the attendees. */
  notifyAttendees?: boolean;
  /** Editing one date of a series: its `recurrenceId`, with `scope`. */
  occurrence?: number | null;
  /** `this`: only that date; `all`: the whole series (default). */
  scope?: 'this' | 'all';
}

/** When people are busy, for Find a Time. */
export interface FreeBusy {
  email: string;
  /** Busy periods (Unix seconds). `unknown`: their calendar couldn't be read. */
  busy: { start: number; end: number; showAs: ShowAs }[];
  unknown: boolean;
}

/** A reminder that is due (event, task or flagged message). */
export interface DueReminder {
  /** Stable while it is due; for dismiss/snooze. */
  key: string;
  kind: 'event' | 'task' | 'flag';
  title: string;
  /** When the event starts or the task/flag is due (Unix seconds). */
  at: number;
  location: string | null;
  eventId: string | null;
  recurrenceId: number | null;
  taskId: string | null;
  messageId: string | null;
}

/** A to-do list on an account (CalDAV VTODO, Google Tasks, Microsoft To Do) or on this device. */
export interface TaskList {
  id: string;
  accountId: string | null;
  name: string;
  provider: 'device' | 'caldav' | 'google' | 'microsoft';
}

export interface Task {
  id: string;
  listId: string;
  title: string;
  notes: string;
  /** Unix seconds (a day: midnight UTC). */
  due: number | null;
  /** Remind at (Unix seconds). */
  reminder: number | null;
  importance: Importance;
  completed: boolean;
  completedAt: number | null;
  /** The flagged message it came from. */
  messageId: string | null;
  categories: string[];
  state: 'synced' | 'changed' | 'deleted';
}

export type TaskInput = Omit<Task, 'id' | 'completedAt' | 'state'> & { id: string | null };

/** Whether an account's calendars sync with its server. */
export interface CalendarStatus {
  accountId: string;
  state: 'synced' | 'unavailable' | 'error';
  message: string | null;
  /** A Gmail or Microsoft account that can be connected with connectCalendarAndContacts. */
  connectable?: boolean;
}

/** A picture under the signature (PNG, JPEG or GIF), sent inside the message. */
export interface SignatureImage {
  mimeType: string;
  /** Base64. */
  data: string;
  /** Width shown in messages, px. */
  width: number;
  naturalWidth: number;
  naturalHeight: number;
}

/** An email signature: cleaned HTML, the plain text compose shows, and an optional picture. */
export interface Signature {
  html: string;
  text: string;
  image?: SignatureImage;
}

/** One of an account's signatures. */
export type NamedSignature = Signature & { id: string; name: string };

/**
 * Words the user sends again and again, kept once (one list for every
 * account). The words may hold placeholders such as {first_name}, which
 * renderSavedReply fills in.
 */
export interface SavedReply {
  id: string;
  name: string;
  /** Used when the message has no subject yet. */
  subject: string | null;
  /** Cleaned like incoming mail. */
  html: string;
  text: string;
  /** Last changed, Unix seconds. */
  updatedAt: number;
}

/** A saved reply with its placeholders filled in. */
export interface RenderedReply {
  subject: string | null;
  html: string;
  text: string;
}

/** Who a saved reply is for: what is typed in To, or the message being answered. */
export interface SavedReplyTarget {
  accountId?: string | null;
  to?: string | null;
  messageId?: string | null;
}

/** A model in-app AI may use. */
export interface AiModel {
  /** Sent to Anthropic, e.g. claude-opus-5-5. */
  id: string;
  name: string;
  /** One line on when to pick it. */
  detail: string;
}

/** In-app AI (Settings › AI). Never holds the key itself. */
export interface AiSettings {
  /** On, with a key stored. */
  enabled: boolean;
  /** One of `models`. */
  model: string;
  hasKey: boolean;
  models: AiModel[];
}

/** What an AI button gives back. Show `text` as text, never as HTML. */
export interface AiText {
  text: string;
  /** The same as simple, escaped HTML (paragraphs), for drafts. */
  html: string;
  /** The model that wrote it. */
  model: string;
  /** It stopped at the length limit. */
  truncated: boolean;
  /** Earlier messages of a long conversation that weren't sent. */
  leftOut: number;
}

/** Languages AI translates into. */
export type AiLanguage = 'en' | 'sw';

/** How risky a message looks to Check for scams. */
export type AiRisk = 'low' | 'medium' | 'high';

/**
 * What Check for scams gives back. Every string is plain text: `found` is
 * what the app's own checks saw on the device, the rest is the AI's.
 */
export interface AiCheck {
  /** The AI's verdict, raised when the device's findings ask for it. */
  risk: AiRisk;
  /** `none`, `phishing`, `scam`, `impersonation`, `malware`, `spam` or `other`. */
  kind: string;
  /** One or two sentences. */
  summary: string;
  /** What the AI noticed. */
  reasons: string[];
  /** What the AI suggests doing. */
  advice: string[];
  /** What Mocky Mail's own checks found. */
  found: string[];
  /** The device's findings raised the AI's verdict. */
  raised: boolean;
  /** The model that answered. */
  model: string;
}

/** Something a message asks its reader to do, found by AI. */
export interface AiTaskIdea {
  /** A short instruction. */
  title: string;
  /** The detail they'll need, or empty. */
  notes: string;
  /** The deadline (`YYYY-MM-DD`), when the message gives one. */
  due: string | null;
}

/** Something that happens on a date a message names, found by AI. */
export interface AiEventIdea {
  title: string;
  /** As the message writes it, or empty. */
  location: string;
  notes: string;
  /** The day it starts (`YYYY-MM-DD`), as the message gives it. */
  day: string;
  /** The day it ends: the same day unless it runs over several. */
  endDay: string;
  /** `HH:MM`; null for a whole day. */
  startTime: string | null;
  /** `HH:MM`; null for a whole day. */
  endTime: string | null;
  allDay: boolean;
}

/** What Find tasks and dates gives back: suggestions, nothing added. */
export interface AiActions {
  tasks: AiTaskIdea[];
  events: AiEventIdea[];
  /** The model that answered. */
  model: string;
}

/** One attachment, and whether an answer about the attachments could draw on it. */
export interface AiFile {
  name: string;
  /** Its text or picture was sent. */
  used: boolean;
  /** Why it wasn't read, or that only its first part was. */
  note: string | null;
}

/** An answer to a question about a message's attachments. Plain text. */
export interface AiFilesAnswer {
  text: string;
  /** The model that answered. */
  model: string;
  /** Cut at the length limit. */
  truncated: boolean;
  /** Every attachment, in the message's order. */
  files: AiFile[];
}

/** The longest question about attachments. */
export const AI_QUESTION_MAX = 1000;

/** A draft to write: a reply to `messageId`, or a new message from `accountId`. */
export interface AiDraftTarget {
  messageId?: string | null;
  accountId?: string | null;
  /** What it should say; needed for a new message. */
  instructions?: string | null;
}

/** An account's signatures, and which ones new messages and replies start with. */
export interface SignatureSet {
  items: NamedSignature[];
  defaultNew: string | null;
  defaultReply: string | null;
}

export interface Draft {
  accountId: string;
  /** As typed; the backend validates. */
  to: string;
  cc: string;
  bcc: string;
  subject: string;
  bodyText: string;
  /**
   * The message as written in the rich-text editor (HTML). When set, it is
   * what is sent (sanitized by the backend, with a plain-text part made from
   * it) and `bodyText` is only a plain-text fallback; null or missing: plain
   * `bodyText` with the old inline marks, as before 0.7.0.
   */
  bodyHtml?: string | null;
  inReplyTo: string | null;
  references: string[];
  attachments: DraftAttachment[];
  /** Marks the original \Answered after sending. */
  replyToMessageId: string | null;
  /** Sent as the Importance and X-Priority headers; default normal. */
  importance?: Importance;
  /** Ask for a read receipt (Disposition-Notification-To: the From address). */
  requestReadReceipt?: boolean;
  /** Sign the message (with the account's default key of `securityKind`). */
  sign?: boolean;
  /** Encrypt it to every recipient (and to yourself, so Sent stays readable). */
  encrypt?: boolean;
  /** S/MIME or OpenPGP; default the account's preferred kind. */
  securityKind?: SecurityKind;
  /**
   * Message-ID of the saved draft this replaces: from save_draft, or the
   * message's messageIdHeader when continuing a draft from Drafts.
   */
  draftMessageId: string | null;
  /**
   * Send later: when to send it, Unix seconds (from now to a year ahead).
   * Missing or null: send at once (after Undo Send's wait).
   */
  sendAt?: number | null;
}

export interface DraftSaved {
  draftMessageId: string;
}

/** Tags come from mail-core's serde output, hence snake_case. */
export type OutboxState =
  | { state: 'queued'; next_attempt_at: number; maybe_sent: boolean }
  | { state: 'sending'; started_at: number }
  | { state: 'sent'; at: number }
  | { state: 'failed'; reason: 'rejected' | 'gave_up' | 'too_large' | 'unconfirmed'; message: string }
  | { state: 'cancelled' };

export interface OutboxEntry {
  id: string;
  accountId: string;
  to: Mailbox[];
  subject: string;
  preview: string;
  createdAt: number;
  attempts: number;
  status: OutboxState;
  /** 0..1 while sending, else null. */
  progress: number | null;
  /**
   * Send later, still waiting for its time: that time (Unix seconds). Null
   * for a message sent at once, sent early with Send now, or being retried.
   */
  scheduledFor?: number | null;
}

export type ThemeSetting = 'system' | 'light' | 'dark';

export interface Settings {
  theme: ThemeSetting;
  remoteImages: 'block' | 'allow';
  notifications: boolean;
  /** A short chime with each new-mail notification. */
  sound: boolean;
  /** Seconds Send waits so it can be undone; 0 sends at once. */
  undoSendSecs: number;
  /** When an opened message counts as read. */
  markRead: MarkReadSetting;
  /** Group replies with the message they answer, as one conversation. */
  threads: boolean;
  /** Split the Inbox into Focused and Other. */
  focusedInbox: boolean;
  /** Minutes between checks for servers that can't announce new mail. */
  checkEveryMins: number;
  /** Seconds a message must stay open to count as read (markRead "delay"). */
  markReadDelaySecs: number;
  /** Notifications before calendar events. */
  eventReminders: boolean;
  /** Reminder for new events, minutes before; -1 for none. */
  defaultReminderMins: number;
  /** Computers: closing the window keeps the app running in the tray. */
  closeToTray: boolean;
  /** Computers: open at login, into the tray. */
  startAtLogin: boolean;
  /** Where the open message shows on computers (phones always use the full screen). */
  readingPane: 'right' | 'bottom' | 'off';
  /** Pause all syncing and sending until switched off. */
  workOffline: boolean;
  /** When a message you open asks for a read receipt. */
  readReceipts: 'ask' | 'always' | 'never';
  /**
   * Scripts and AI tools (the mocky-mail command line and its MCP server) on
   * this computer: `off`, `read` (look only), or `full` (also send, move,
   * delete and change things).
   */
  automation: 'off' | 'read' | 'full';
  /** Sign every new message when the account has a key. */
  signByDefault: boolean;
  /** Encrypt when every recipient's key is known. */
  encryptWhenPossible: boolean;
  /** Read only: what this device offers. */
  device: { tray: boolean; startAtLogin: boolean };
}

/** "open": as soon as it is opened; "delay": after a few seconds open; "manual": only with Mark as read. */
export type MarkReadSetting = 'open' | 'delay' | 'manual';

export interface SyncStatus {
  accountId: string;
  state: 'syncing' | 'idle' | 'offline' | 'error';
  lastSyncedAt: number | null;
  message: string | null;
}

export interface ServerSuggestion {
  imap: ServerConfig;
  smtp: ServerConfig;
  auth: AuthKind;
}

export interface NewAccountInput {
  email: string;
  displayName: string;
  password: string;
  imap: ServerConfig;
  smtp: ServerConfig;
}

/** An account on an organisation's own Exchange Server (Exchange Web Services). */
export interface ExchangeAccountInput {
  email: string;
  displayName: string;
  /** The Windows/Exchange sign-in name if it isn't the address (e.g. DOMAIN\\user); empty: the address. */
  username: string;
  password: string;
  /** The EWS address (https://…/EWS/Exchange.asmx); null: find it with Autodiscover. */
  ewsUrl: string | null;
}

export interface OAuthAccountInput {
  email: string;
  displayName: string;
  provider: 'google' | 'microsoft';
}

export interface AccountPatch {
  displayName?: string;
  password?: string;
  /** null: keep all mail in full. */
  syncMonths?: number | null;
}

export type MoveTarget = { role: FolderRole } | { folderId: string };

export interface FlagChange {
  seen?: boolean;
  flagged?: boolean;
  pinned?: boolean;
  importance?: Importance;
  /** Unix seconds, or null to clear the due date (a date also sets `flagged`). */
  flagDue?: number | null;
}

export interface DraftCheck {
  estimatedBytes: number;
  limitBytes: number;
}

export interface MailEvents {
  'mail://sync-status': SyncStatus;
  'mail://changed': { accountId: string; folderIds: string[] };
  'mail://outbox-changed': { entries: OutboxEntry[] };
  /** The backend also shows the desktop notification when enabled. */
  'mail://new-mail': { accountId: string; count: number };
  'mail://accounts-changed': Record<string, never>;
  /** Reminders came due (or were dismissed or snoozed elsewhere): the full due list. */
  'mail://reminders': { reminders: DueReminder[] };
  /** Tasks changed (a sync, or a change here). */
  'mail://tasks-changed': Record<string, never>;
  /** A rule's server copy was written, or writing it gave up. */
  'mail://rules-changed': { rules: Rule[] };
  /** A long import or export moved on. */
  'mail://import-progress': ImportProgress;
  /** A file was opened with the app while it runs. */
  'mail://open-file': { file: OpenedFile };
  'mail://contacts-changed': { books: AddressBookStatus[] };
  /** After a calendar sync (with each account's status) or a change made here (empty). */
  'mail://calendar-changed': { calendars: CalendarStatus[] };
  /** A mailto: link opened while the app runs (desktop). */
  'mail://mailto': { url: string };
  /** The tray icon's New message. */
  'mail://compose': Record<string, never>;
}
export type MailEventName = keyof MailEvents;

/**
 * One method per backend command. Every method rejects with an AppError on
 * failure (see toAppError for normalising unexpected rejections).
 */
export interface MailApi {
  suggestServers(email: string): Promise<ServerSuggestion | null>;
  /** People written to or heard from whose name or address starts with `query`. */
  suggestRecipients(query: string): Promise<Mailbox[]>;
  addAccount(input: NewAccountInput): Promise<Account>;
  addOAuthAccount(input: OAuthAccountInput): Promise<Account>;
  updateAccount(id: string, patch: AccountPatch): Promise<Account>;
  /** Google and Microsoft accounts: sign in again after the sign-in expired; it must be the same address. */
  reconnectAccount(id: string): Promise<Account>;
  removeAccount(id: string): Promise<void>;
  listAccounts(): Promise<Account[]>;
  listFolders(accountId: string): Promise<Folder[]>;
  /** A new folder on the server, at the top or inside `parentId`. */
  createFolder(accountId: string, name: string, parentId: string | null): Promise<void>;
  /** Rename one of the user's own folders. */
  renameFolder(folderId: string, name: string): Promise<void>;
  /** Delete one of the user's own folders and the mail in it. */
  deleteFolder(folderId: string): Promise<void>;
  /** With `threads`, one row per conversation (its newest message). */
  listMessages(query: ListQuery & { threads?: boolean }): Promise<MessagePage>;
  /** Always put mail from this sender (or anyone at its domain) in Focused or Other; null removes the rule. */
  setFocusRule(sender: string, focus: Focus | null, wholeDomain: boolean): Promise<void>;
  /** Parse a search box query without running it (for chips and help). */
  parseSearch(query: string): Promise<ParsedSearch>;
  listRules(): Promise<Rule[]>;
  /** Adds (id null) or changes a rule; returns them all, in order. */
  saveRule(rule: RuleInput): Promise<Rule[]>;
  deleteRule(id: string): Promise<Rule[]>;
  /** Every rule id, in the new order. */
  reorderRules(ids: string[]): Promise<Rule[]>;
  /** Run rules now on a folder's messages. `ruleIds` null: every enabled rule of that account. */
  runRules(ruleIds: string[] | null, folderId: string): Promise<RuleRunResult>;
  /** How many messages in a folder an unsaved rule would match (for the editor). */
  previewRule(rule: RuleInput, folderId: string): Promise<number>;
  listImageSenders(): Promise<ImageSender[]>;
  /** Always load pictures from this sender (or their whole domain). */
  trustImageSender(sender: string, wholeDomain: boolean): Promise<ImageSender[]>;
  untrustImageSender(sender: string): Promise<ImageSender[]>;
  /** Check Names for one recipient field's text. */
  resolveRecipients(text: string): Promise<RecipientCheck>;
  /** A contact as a .vcf file to attach (Insert › Contact card). */
  contactCardAttachment(contactId: string): Promise<DraftAttachment>;
  /** A message as an attached .eml file (Insert › Item). */
  messageAsAttachment(messageId: string): Promise<DraftAttachment>;
  /** Send (true) or decline (false) the read receipt a message asked for. */
  answerReadReceipt(messageId: string, send: boolean): Promise<void>;
  /** Computers: continue writing this draft in a window of its own. Phones reject `invalid`. */
  openComposeWindow(draft: Draft): Promise<void>;
  /** The draft a compose window was opened with (`?compose=<key>` in its address); null once taken. */
  takeComposeDraft(key: string): Promise<Draft | null>;
  /** Add an Exchange Server account (finds the server with Autodiscover when ewsUrl is null). */
  addExchangeAccount(input: ExchangeAccountInput): Promise<Account>;
  /** Computers: how scripts and AI tools reach the app (see Settings.automation). */
  getAutomationInfo(): Promise<AutomationInfo>;
  /** Make a new secret for the command line and MCP server; the old one stops working. */
  resetAutomationToken(): Promise<AutomationInfo>;
  /** Your keys and certificates, and the ones collected from other people. */
  listKeys(): Promise<SecurityKey[]>;
  /**
   * Pick a key or certificate file (.p12/.pfx, .cer/.pem, .asc/.gpg) and add it.
   * `password` unlocks a .p12/.pfx or a protected OpenPGP secret key; it is
   * used once and not kept. null: cancelled.
   */
  importKey(password: string | null): Promise<SecurityKey[] | null>;
  /** Save your public key or certificate to share (.cer or .asc). */
  exportPublicKey(id: string): Promise<string | null>;
  removeKey(id: string): Promise<SecurityKey[]>;
  /** Say another person's key really is theirs (OpenPGP), or stop trusting it. */
  setKeyTrusted(id: string, trusted: boolean): Promise<SecurityKey[]>;
  /** The key an account signs with and encrypts to itself with, per kind (null: none). */
  setAccountKey(accountId: string, kind: SecurityKind, keyId: string | null): Promise<void>;
  /** The account's chosen keys. */
  getAccountKeys(accountId: string): Promise<{ smime: string | null; openpgp: string | null; preferred: SecurityKind }>;
  setPreferredKind(accountId: string, kind: SecurityKind): Promise<void>;
  /** Before sending encrypted: which recipients' keys are known (looks up OpenPGP keys by WKD as well). */
  checkEncryption(accountId: string, addresses: string[], kind: SecurityKind): Promise<EncryptionCheck>;
  /** Pick .eml and .mbox files and upload their messages into a folder. null: cancelled. */
  importMailFiles(folderId: string): Promise<ImportReport | null>;
  /** Save a folder as one .mbox file, or the given messages as .eml files in a .zip (`ids` with `eml`). Returns where it was saved; null if cancelled. */
  exportMail(target: { folderId: string } | { ids: string[] }, format: 'mbox' | 'eml'): Promise<string | null>;
  /** Pick an .ics file and add its events to a calendar. */
  importCalendarFile(calendarId: string): Promise<ImportReport | null>;
  /** Save a calendar as an .ics file. */
  exportCalendar(calendarId: string): Promise<string | null>;
  /** Pick a .vcf file and add its contacts (accountId null: this device). */
  importContactsFile(accountId: string | null): Promise<ImportReport | null>;
  /** Save contacts as one .vcf file (accountId null: this device's; '*': everyone). */
  exportContacts(accountId: string | null): Promise<string | null>;
  /**
   * Pick an Outlook .pst file: its mail is uploaded into a new folder tree
   * "Imported from Outlook" on the account; contacts, calendar, tasks and notes
   * go to that account's address book, calendar and task list (or this
   * device's when it has none). Progress comes as mail://import-progress.
   */
  importPst(accountId: string): Promise<ImportReport | null>;
  /** Files the app was started with (desktop) or that were shared to it (Android), once each. */
  takeOpenedFiles(): Promise<OpenedFile[]>;
  /** An opened .eml file, read for showing (it is not added to any folder). */
  readMessageFile(path: string): Promise<MessageDetail>;
  /** Add an opened .eml file to a folder. */
  importMessageFile(path: string, folderId: string): Promise<void>;
  /** Add an opened .ics or .vcf file's items (calendarId for .ics, accountId for .vcf). */
  importOpenedFile(path: string, target: { calendarId: string } | { accountId: string | null }): Promise<ImportReport>;
  /**
   * Gmail and Microsoft accounts: sign in again in the browser asking for
   * calendar, contacts, tasks and automatic-reply access (mail access is
   * unchanged), then start syncing them.
   */
  connectCalendarAndContacts(accountId: string): Promise<void>;
  setCalendarVisible(calendarId: string, visible: boolean): Promise<CalendarInfo[]>;
  /** For Find a Time: when these people are busy (their servers permitting). */
  getFreeBusy(accountId: string, emails: string[], from: number, to: number): Promise<FreeBusy[]>;
  listDueReminders(): Promise<DueReminder[]>;
  dismissReminder(key: string): Promise<DueReminder[]>;
  snoozeReminder(key: string, minutes: number): Promise<DueReminder[]>;
  listTaskLists(): Promise<TaskList[]>;
  /** `listId` null: every list. */
  listTasks(listId: string | null, includeCompleted: boolean): Promise<Task[]>;
  saveTask(task: TaskInput): Promise<Task>;
  deleteTask(id: string): Promise<void>;
  syncTasks(): Promise<void>;
  listContactGroups(): Promise<ContactGroup[]>;
  saveContactGroup(group: Omit<ContactGroup, 'id'> & { id: string | null }): Promise<ContactGroup[]>;
  deleteContactGroup(id: string): Promise<ContactGroup[]>;
  /** The mailto: link the app was started with, once (desktop). */
  takeMailto(): Promise<Mailto | null>;
  /** Read a mailto: link (from Android, or the mail://mailto event). */
  parseMailto(url: string): Promise<Mailto | null>;
  /** The HTML recipients will see for this compose text (formatting marks rendered). */
  previewBody(body: string): Promise<string>;
  /** Every message in this message's conversation, oldest first (Trash and Spam left out). */
  getThread(id: string): Promise<MessageListItem[]>;
  getMessage(id: string, allowRemote: boolean): Promise<MessageDetail>;
  setFlags(ids: string[], change: FlagChange): Promise<void>;
  moveMessages(ids: string[], target: MoveTarget): Promise<void>;
  /** The originals stay; copies go to `target`. */
  copyMessages(ids: string[], target: MoveTarget): Promise<void>;
  /** true: to Junk, marked $Junk. false: back to the Inbox, marked $NotJunk. */
  markJunk(ids: string[], junk: boolean): Promise<void>;
  listCategories(): Promise<Category[]>;
  /** Adds or changes one; `previousName` renames it on every message. Returns them all. */
  saveCategory(category: Category, previousName: string | null): Promise<Category[]>;
  /** Removes it from every message too. Returns the rest. */
  deleteCategory(name: string): Promise<Category[]>;
  setCategories(ids: string[], add: string[], remove: string[]): Promise<void>;
  setFolderFavorite(folderId: string, favorite: boolean): Promise<void>;
  /** Every account id, in the new order. */
  reorderAccounts(ids: string[]): Promise<void>;
  /** Computers: the message in a window of its own. Phones reject `invalid`. */
  openMessageWindow(id: string): Promise<void>;
  deleteForever(ids: string[]): Promise<void>;
  /** Where it was saved, or null if the user cancelled. */
  saveAttachment(messageId: string, index: number): Promise<string | null>;
  /** Save the whole message as an .eml file; where it was saved, or null if cancelled. */
  saveMessage(messageId: string): Promise<string | null>;
  /** The message as received (headers and body), as text. */
  messageSource(messageId: string): Promise<string>;
  /** Android only: the system print screen (print or save as PDF) for a page. */
  printHtml(html: string, title: string): Promise<void>;
  /** The file's bytes for the in-app preview. Rejects with `invalid` if it isn't really a photo, PDF or text. */
  previewAttachment(messageId: string, index: number): Promise<ArrayBuffer>;
  /** Opens it in the device's app for that type (PDF reader, Word, Gallery). */
  openAttachment(messageId: string, index: number): Promise<void>;
  pickAttachments(): Promise<DraftAttachment[]>;
  checkDraft(draft: Draft): Promise<DraftCheck>;
  sendMessage(draft: Draft): Promise<OutboxEntry>;
  /** Stores the draft in Drafts, replacing `draft.draftMessageId` if set. */
  saveDraft(draft: Draft): Promise<DraftSaved>;
  /** Copies of a message's attachments, usable in a Draft (forwarding, continuing a draft). */
  attachmentsForDraft(messageId: string): Promise<DraftAttachment[]>;
  listOutbox(): Promise<OutboxEntry[]>;
  outboxSendNow(id: string): Promise<void>;
  outboxCancel(id: string): Promise<void>;
  outboxEdit(id: string): Promise<Draft>;
  syncNow(accountId: string | null): Promise<void>;
  /** A newer version this install can move to, or null. Store installs always get null. */
  checkForUpdate(): Promise<UpdateInfo | null>;
  /** Download, verify and run the update; the app closes or restarts. */
  installUpdate(): Promise<void>;
  /** Saved contacts matching the text (name, email, phone, company), by name. */
  listContacts(query: string): Promise<Contact[]>;
  getContact(id: string): Promise<Contact>;
  /** Create or update; synced with the account's address book in the background. */
  saveContact(contact: ContactInput): Promise<Contact>;
  deleteContact(id: string): Promise<void>;
  /** Sync every account's address book now. */
  syncContacts(): Promise<AddressBookStatus[]>;
  listCalendars(): Promise<CalendarInfo[]>;
  /** Occurrences between two times (Unix seconds, at most about a year apart). */
  listEvents(from: number, to: number): Promise<CalendarEvent[]>;
  /** The event itself (a series' first date and rule), for editing. */
  getEvent(id: string): Promise<CalendarEvent>;
  /** Create or change an event on the server (needs a connection). Returns the event itself. */
  saveEvent(event: EventInput): Promise<CalendarEvent>;
  /** Delete an event or whole series; with `occurrence` (a `recurrenceId`), only that date. */
  /** `notify`: send cancellations to the attendees (you organise it). Default false. */
  deleteEvent(id: string, occurrence: number | null, notify?: boolean): Promise<void>;
  /** Sync every account's calendars now. */
  syncCalendars(): Promise<CalendarStatus[]>;
  /** Answer an invitation in a message: saved in your calendar (a decline removes it); with `notify`, the organiser is emailed. */
  answerInvitation(messageId: string, answer: Answer, notify: boolean): Promise<InvitationView>;
  /** Take a cancelled event out of your calendar. */
  removeCancelledEvent(messageId: string): Promise<InvitationView>;
  /** Record someone's answer to your invitation in your calendar. */
  applyInvitationReply(messageId: string): Promise<InvitationView>;
  /** An account's automatic replies, read from its mail server. */
  getOutOfOffice(accountId: string): Promise<OutOfOffice>;
  /** Save automatic replies on the mail server (switching them on or off). */
  setOutOfOffice(accountId: string, settings: Vacation): Promise<OutOfOffice>;
  /** The signature a new message (or, with `reply`, a reply or forward) starts with. */
  getSignature(accountId: string, reply?: boolean): Promise<Signature | null>;
  listSignatures(accountId: string): Promise<SignatureSet>;
  /** Create (`id` null) or change a signature's name and words (pasted HTML or typed). Keeps its picture. */
  saveSignature(accountId: string, id: string | null, name: string, html: string): Promise<SignatureSet>;
  deleteSignature(accountId: string, id: string): Promise<SignatureSet>;
  /** Saved replies, by name. */
  listSavedReplies(): Promise<SavedReply[]>;
  /** Create (id null) or change a saved reply; the list as stored. */
  saveSavedReply(id: string | null, name: string, html: string, subject: string | null): Promise<SavedReply[]>;
  deleteSavedReply(id: string): Promise<SavedReply[]>;
  /** A saved reply with its placeholders filled in for `target`. */
  renderSavedReply(id: string, target: SavedReplyTarget): Promise<RenderedReply>;
  /** In-app AI: on or off, the model, whether a key is stored. */
  getAiSettings(): Promise<AiSettings>;
  /** Turn AI on or off, pick the model, and store a new key ('' removes it; null keeps it). */
  saveAiSettings(enabled: boolean, model: string | null, apiKey: string | null): Promise<AiSettings>;
  /** Check a key (the one typed, or the stored one) and model with Anthropic; the model's name. */
  testAiKey(apiKey: string | null, model: string | null): Promise<{ model: string }>;
  /** A short summary of a message's conversation and what it asks of the reader. */
  aiSummarize(messageId: string): Promise<AiText>;
  /** A message's text in English or Swahili. */
  aiTranslate(messageId: string, language: AiLanguage): Promise<AiText>;
  /** One message looked over for phishing, scams, impersonation and harmful attachments. */
  aiCheckMessage(messageId: string): Promise<AiCheck>;
  /** What one message asks its reader to do, and the dates it asks them to keep. */
  aiFindActions(messageId: string): Promise<AiActions>;
  /** A question answered from one message's attachments: their text and photos are sent. */
  aiAskAttachments(messageId: string, question: string): Promise<AiFilesAnswer>;
  /** A draft in the user's own voice. */
  aiDraftReply(target: AiDraftTarget): Promise<AiText>;
  setSignatureDefaults(accountId: string, defaultNew: string | null, defaultReply: string | null): Promise<SignatureSet>;
  /** Choose a picture (PNG, JPG or GIF, up to 1 MB) for a signature; null if cancelled. */
  setSignatureImage(accountId: string, id: string): Promise<SignatureSet | null>;
  /** How wide a signature's picture shows, px. */
  setSignatureImageWidth(accountId: string, id: string, width: number): Promise<SignatureSet>;
  /** Drop a signature's picture, keep its words. */
  removeSignatureImage(accountId: string, id: string): Promise<SignatureSet>;
  getSettings(): Promise<Settings>;
  setSettings(settings: Settings): Promise<Settings>;
  openExternal(url: string): Promise<void>;
  /** Subscribe to a backend event. Returns an unsubscribe function. */
  on<E extends MailEventName>(event: E, handler: (payload: MailEvents[E]) => void): () => void;
}
