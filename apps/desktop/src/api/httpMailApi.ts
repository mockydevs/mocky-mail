import { printInFrame } from '../lib/print';
import { MailError, toAppError } from './errors';
import type { Draft, MailApi, MailEventName, MailEvents } from './types';

/**
 * MailApi for the browser version: commands go to mocky-mail-server as
 * `POST /api/call/<command>` (the same names and arguments as the desktop
 * app's, docs/ipc.md), events come over one WebSocket (`/api/events`),
 * reconnected with backoff. What a desktop does with the computer is done
 * the browser's way: file pickers are `<input type=file>` uploads before
 * the command, saves come back as downloads, links and pop-out windows
 * open tabs, and printing uses the page.
 */

/** What the browser version needs from the page; replaceable in tests. */
export interface HttpMailApiOptions {
  /** The session's CSRF token, sent with every change. */
  csrf: () => string | null;
  /** The server said the sign-in ended (401, or the socket closed for it). */
  onSignedOut?: () => void;
  /** Prefix for the server's paths ('' on the same origin). */
  base?: string;
  fetch?: typeof fetch;
  WebSocket?: typeof WebSocket;
  /** The address of the event socket (from `location` by default). */
  eventsUrl?: string;
  openWindow?: (url: string, target: string, features?: string) => Window | null;
  pickFiles?: (pick: FilePick) => Promise<File[] | null>;
  download?: (url: string, fileName: string) => void;
  print?: (html: string) => Promise<void>;
  /** For tests: waits between reconnects (ms). */
  backoff?: (attempt: number) => number;
}

export interface FilePick {
  accept?: string;
  multiple: boolean;
}

/** One save the server made, for the browser to download. */
interface DownloadReady {
  token: string;
  fileName: string;
}

/** The close code the server uses when the session ended. */
export const SIGNED_OUT_CLOSE = 4001;

const PICKS = {
  any: { multiple: true },
  mail: { accept: '.eml,.mbox,.mbx,.mbs', multiple: true },
  calendar: { accept: '.ics,.ical,.ifb', multiple: false },
  contacts: { accept: '.vcf,.vcard', multiple: false },
  pst: { accept: '.pst', multiple: false },
  key: { accept: '.p12,.pfx,.cer,.crt,.pem,.der,.asc,.gpg,.pgp,.key', multiple: false },
  picture: { accept: '.png,.jpg,.jpeg,.gif', multiple: false },
} satisfies Record<string, FilePick>;

function notInBrowser(what: string): MailError {
  return new MailError('invalid', `${what} is not available in the browser.`);
}

/** The browser's own file picker; null when cancelled. */
export function browserPickFiles(pick: FilePick): Promise<File[] | null> {
  return new Promise((resolve) => {
    const input = document.createElement('input');
    input.type = 'file';
    input.multiple = pick.multiple;
    if (pick.accept) input.accept = pick.accept;
    input.hidden = true;
    let done = false;
    const finish = (files: File[] | null) => {
      if (done) return;
      done = true;
      input.remove();
      resolve(files);
    };
    input.addEventListener('change', () => {
      finish(input.files && input.files.length > 0 ? Array.from(input.files) : null);
    });
    input.addEventListener('cancel', () => {
      finish(null);
    });
    document.body.append(input);
    input.click();
  });
}

/** Save a file the browser's way. */
export function browserDownload(url: string, fileName: string): void {
  const link = document.createElement('a');
  link.href = url;
  link.download = fileName;
  link.rel = 'noopener';
  link.hidden = true;
  document.body.append(link);
  link.click();
  link.remove();
}

function defaultEventsUrl(base: string): string {
  const scheme = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
  return `${scheme}//${window.location.host}${base}/api/events`;
}

/** Waits between reconnects: 1 s doubling to 30 s, with a little jitter. */
function defaultBackoff(attempt: number): number {
  return Math.min(30_000, 1000 * 2 ** Math.min(attempt, 5)) + Math.floor(Math.random() * 500);
}

const COMPOSE_PREFIX = 'mocky-compose:';

/** A random key for handing a draft to a new tab. */
function randomKey(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

type Listener = (payload: unknown) => void;

/** The browser version's MailApi, and `dispose` to close its socket. */
export type HttpMailApi = MailApi & { dispose(): void };

export function createHttpMailApi(options: HttpMailApiOptions): HttpMailApi {
  const base = options.base ?? '';
  const doFetch = options.fetch ?? ((input, init) => fetch(input, init));
  const Socket = options.WebSocket ?? WebSocket;
  const openWindow = options.openWindow ?? ((url, target, features) => window.open(url, target, features));
  const pickFiles = options.pickFiles ?? browserPickFiles;
  const download = options.download ?? browserDownload;
  const print = options.print ?? printInFrame;
  const backoff = options.backoff ?? defaultBackoff;

  const headers = (json: boolean): Record<string, string> => {
    const out: Record<string, string> = {};
    if (json) out['Content-Type'] = 'application/json';
    const token = options.csrf();
    if (token) out['X-CSRF-Token'] = token;
    return out;
  };

  /** A failed answer as an AppError (401: the sign-in ended). */
  async function failure(response: Response): Promise<MailError> {
    let body: unknown = null;
    try {
      body = await response.json();
    } catch {
      // Not JSON (a proxy's error page): a generic message below.
    }
    if (response.status === 401) {
      options.onSignedOut?.();
      return new MailError('auth', 'Your sign-in has ended. Sign in again.');
    }
    const error = (body as { error?: unknown } | null)?.error;
    if (error) return toAppError(error);
    if (response.status === 502 || response.status === 503 || response.status === 504) {
      return new MailError('connect', 'Mocky Mail’s server can’t be reached. Check your connection and try again.');
    }
    return toAppError(null);
  }

  async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
    let response: Response;
    try {
      response = await doFetch(`${base}/api/call/${command}`, {
        method: 'POST',
        credentials: 'same-origin',
        headers: headers(true),
        body: JSON.stringify(args ?? {}),
      });
    } catch {
      throw new MailError('connect', 'Mocky Mail’s server can’t be reached. Check your connection and try again.');
    }
    if (!response.ok) throw await failure(response);
    const body = (await response.json()) as { ok: T; downloads?: DownloadReady[] };
    for (const ready of body.downloads ?? []) {
      download(`${base}/api/download/${encodeURIComponent(ready.token)}`, ready.fileName);
    }
    return body.ok;
  }

  /** Send the chosen files for the next picker (none: it is cancelled). */
  async function upload(files: readonly File[]): Promise<void> {
    const form = new FormData();
    for (const file of files) form.append('file', file, file.name);
    let response: Response;
    try {
      response = await doFetch(`${base}/api/upload`, {
        method: 'POST',
        credentials: 'same-origin',
        headers: headers(false),
        body: form,
      });
    } catch {
      throw new MailError('connect', 'The files couldn’t be uploaded. Check your connection and try again.');
    }
    if (!response.ok) throw await failure(response);
  }

  /**
   * A command that shows a file picker on a computer: the browser's picker
   * first (opened at once, inside the click), then the upload, then the
   * command, which picks what was uploaded.
   */
  async function withFiles<T>(pick: FilePick, command: string, args?: Record<string, unknown>): Promise<T> {
    const files = await pickFiles(pick);
    await upload(files ?? []);
    return call<T>(command, args);
  }

  /**
   * Google and Microsoft sign-in: a small window opens now (inside the
   * click, so it isn't blocked) at /oauth/start, which the server sends
   * on to the provider once the command has started the sign-in.
   */
  async function withSignInWindow<T>(command: string, args: Record<string, unknown>): Promise<T> {
    const popup = openWindow(`${base}/oauth/start`, 'mocky-mail-sign-in', 'popup,width=520,height=700');
    if (!popup) {
      throw new MailError('invalid', 'Allow pop-up windows for this site, then try signing in again.');
    }
    try {
      return await call<T>(command, args);
    } finally {
      if (!popup.closed) popup.close();
    }
  }

  // ------------------------------------------------------------ events

  const listeners = new Map<string, Set<Listener>>();
  let socket: WebSocket | null = null;
  let attempts = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let stopped = false;
  let everOpened = false;

  const deliver = (event: string, payload: unknown) => {
    for (const listener of listeners.get(event) ?? []) {
      try {
        listener(payload);
      } catch (error: unknown) {
        console.error(error);
      }
    }
  };

  /** After a gap, everything that shows server state reloads. */
  const resync = () => {
    deliver('mail://accounts-changed', {});
    deliver('mail://tasks-changed', {});
  };

  const notify = (payload: unknown) => {
    const { title, body } = (payload ?? {}) as { title?: unknown; body?: unknown };
    if (typeof title !== 'string' || typeof Notification === 'undefined') return;
    if (Notification.permission !== 'granted' || document.visibilityState === 'visible') return;
    try {
      new Notification(title, { body: typeof body === 'string' ? body : '' });
    } catch {
      // Some browsers only allow notifications from a service worker.
    }
  };

  const connect = () => {
    if (stopped || socket) return;
    const ws = new Socket(options.eventsUrl ?? defaultEventsUrl(base));
    socket = ws;
    ws.addEventListener('open', () => {
      attempts = 0;
      if (everOpened) resync();
      everOpened = true;
    });
    ws.addEventListener('message', (message: MessageEvent) => {
      if (typeof message.data !== 'string') return;
      let parsed: { event?: unknown; payload?: unknown };
      try {
        parsed = JSON.parse(message.data) as { event?: unknown; payload?: unknown };
      } catch {
        return;
      }
      if (typeof parsed.event !== 'string') return;
      if (parsed.event === 'server://resync') resync();
      else if (parsed.event === 'server://notification') notify(parsed.payload);
      else deliver(parsed.event, parsed.payload);
    });
    ws.addEventListener('close', (close: CloseEvent) => {
      if (socket === ws) socket = null;
      if (stopped) return;
      if (close.code === SIGNED_OUT_CLOSE) {
        stopped = true;
        options.onSignedOut?.();
        return;
      }
      const wait = backoff(attempts);
      attempts += 1;
      timer = setTimeout(() => {
        timer = null;
        connect();
      }, wait);
    });
  };

  function on<E extends MailEventName>(event: E, handler: (payload: MailEvents[E]) => void): () => void {
    const set = listeners.get(event) ?? new Set<Listener>();
    listeners.set(event, set);
    const listener = handler as Listener;
    set.add(listener);
    connect();
    return () => {
      set.delete(listener);
    };
  }

  function dispose() {
    stopped = true;
    if (timer) clearTimeout(timer);
    timer = null;
    socket?.close();
    socket = null;
    listeners.clear();
  }

  // ------------------------------------------------------------ tabs

  const openTab = (url: string) => {
    openWindow(url, '_blank', 'noopener');
  };

  return {
    suggestServers: (email) => call('suggest_servers', { email }),
    suggestRecipients: (query) => call('suggest_recipients', { query }),
    addAccount: (input) => call('add_account', { input }),
    addOAuthAccount: (input) => withSignInWindow('add_oauth_account', { input }),
    updateAccount: (id, patch) => call('update_account', { id, patch }),
    reconnectAccount: (id) => withSignInWindow('reconnect_account', { id }),
    removeAccount: (id) => call('remove_account', { id }),
    listAccounts: () => call('list_accounts'),
    listFolders: (accountId) => call('list_folders', { accountId }),
    createFolder: (accountId, name, parentId) => call('create_folder', { accountId, name, parentId }),
    renameFolder: (folderId, name) => call('rename_folder', { folderId, name }),
    deleteFolder: (folderId) => call('delete_folder', { folderId }),
    listMessages: ({ threads, ...query }) => call('list_messages', { query, threads: threads ?? false }),
    getThread: (id) => call('get_thread', { id }),
    previewBody: (body) => call('preview_body', { body }),
    // Nothing starts the browser version with a mailto: link.
    takeMailto: () => Promise.resolve(null),
    parseMailto: (url) => call('parse_mailto', { url }),
    setFocusRule: (sender, focus, wholeDomain) => call('set_focus_rule', { sender, focus, wholeDomain }),
    parseSearch: (query) => call('parse_search', { query }),
    listRules: () => call('list_rules'),
    saveRule: (rule) => call('save_rule', { rule }),
    deleteRule: (id) => call('delete_rule', { id }),
    reorderRules: (ids) => call('reorder_rules', { ids }),
    runRules: (ruleIds, folderId) => call('run_rules', { ruleIds, folderId }),
    previewRule: (rule, folderId) => call('preview_rule', { rule, folderId }),
    listImageSenders: () => call('list_image_senders'),
    trustImageSender: (sender, wholeDomain) => call('trust_image_sender', { sender, wholeDomain }),
    untrustImageSender: (sender) => call('untrust_image_sender', { sender }),
    resolveRecipients: (text) => call('resolve_recipients', { text }),
    contactCardAttachment: (contactId) => call('contact_card_attachment', { contactId }),
    messageAsAttachment: (messageId) => call('message_as_attachment', { messageId }),
    answerReadReceipt: (messageId, send) => call('answer_read_receipt', { messageId, send }),
    // Pop out: the draft goes to a new tab through this browser's storage,
    // taken once by that tab.
    openComposeWindow: (draft) => {
      const key = randomKey();
      try {
        window.localStorage.setItem(COMPOSE_PREFIX + key, JSON.stringify(draft));
      } catch {
        return Promise.reject(new MailError('storage', 'This browser won’t hold the message for a new tab.'));
      }
      openTab(`${base}/?compose=${key}`);
      return Promise.resolve();
    },
    takeComposeDraft: (key) => {
      try {
        const text = window.localStorage.getItem(COMPOSE_PREFIX + key);
        window.localStorage.removeItem(COMPOSE_PREFIX + key);
        return Promise.resolve(text ? (JSON.parse(text) as Draft) : null);
      } catch {
        return Promise.resolve(null);
      }
    },
    addExchangeAccount: (input) => call('add_exchange_account', { input }),
    getAutomationInfo: () => Promise.reject(notInBrowser('Automation')),
    resetAutomationToken: () => Promise.reject(notInBrowser('Automation')),
    listKeys: () => call('list_keys'),
    importKey: (password) => withFiles(PICKS.key, 'import_key', { password }),
    exportPublicKey: (id) => call('export_public_key', { id }),
    removeKey: (id) => call('remove_key', { id }),
    setKeyTrusted: (id, trusted) => call('set_key_trusted', { id, trusted }),
    setAccountKey: (accountId, kind, keyId) => call('set_account_key', { accountId, kind, keyId }),
    getAccountKeys: (accountId) => call('get_account_keys', { accountId }),
    setPreferredKind: (accountId, kind) => call('set_preferred_kind', { accountId, kind }),
    checkEncryption: (accountId, addresses, kind) => call('check_encryption', { accountId, addresses, kind }),
    importMailFiles: (folderId) => withFiles(PICKS.mail, 'import_mail_files', { folderId }),
    exportMail: (target, format) => call('export_mail', { target, format }),
    importCalendarFile: (calendarId) => withFiles(PICKS.calendar, 'import_calendar_file', { calendarId }),
    exportCalendar: (calendarId) => call('export_calendar', { calendarId }),
    importContactsFile: (accountId) => withFiles(PICKS.contacts, 'import_contacts_file', { accountId }),
    exportContacts: (accountId) => call('export_contacts', { accountId }),
    importPst: (accountId) => withFiles(PICKS.pst, 'import_pst', { accountId }),
    // Files opened with the app exist only on computers and phones.
    takeOpenedFiles: () => Promise.resolve([]),
    readMessageFile: () => Promise.reject(notInBrowser('Opening a file from the computer')),
    importMessageFile: () => Promise.reject(notInBrowser('Opening a file from the computer')),
    importOpenedFile: () => Promise.reject(notInBrowser('Opening a file from the computer')),
    connectCalendarAndContacts: (accountId) => withSignInWindow('connect_calendar_and_contacts', { accountId }),
    setCalendarVisible: (calendarId, visible) => call('set_calendar_visible', { calendarId, visible }),
    getFreeBusy: (accountId, emails, from, to) => call('get_free_busy', { accountId, emails, from, to }),
    listDueReminders: () => call('list_due_reminders'),
    dismissReminder: (key) => call('dismiss_reminder', { key }),
    snoozeReminder: (key, minutes) => call('snooze_reminder', { key, minutes }),
    listTaskLists: () => call('list_task_lists'),
    listTasks: (listId, includeCompleted) => call('list_tasks', { listId, includeCompleted }),
    saveTask: (task) => call('save_task', { task }),
    deleteTask: (id) => call('delete_task', { id }),
    syncTasks: () => call('sync_tasks'),
    listContactGroups: () => call('list_contact_groups'),
    saveContactGroup: (group) => call('save_contact_group', { group }),
    deleteContactGroup: (id) => call('delete_contact_group', { id }),
    getMessage: (id, allowRemote) => call('get_message', { id, allowRemote }),
    setFlags: (ids, change) => call('set_flags', { ids, ...change }),
    moveMessages: (ids, target) => call('move_messages', { ids, target }),
    deleteForever: (ids) => call('delete_forever', { ids }),
    copyMessages: (ids, target) => call('copy_messages', { ids, target }),
    markJunk: (ids, junk) => call('mark_junk', { ids, junk }),
    listCategories: () => call('list_categories'),
    saveCategory: (category, previousName) => call('save_category', { category, previousName }),
    deleteCategory: (name) => call('delete_category', { name }),
    setCategories: (ids, add, remove) => call('set_categories', { ids, add, remove }),
    setFolderFavorite: (folderId, favorite) => call('set_folder_favorite', { folderId, favorite }),
    reorderAccounts: (ids) => call('reorder_accounts', { ids }),
    openMessageWindow: (id) => {
      openTab(`${base}/?message=${encodeURIComponent(id)}`);
      return Promise.resolve();
    },
    saveAttachment: (messageId, index) => call('save_attachment', { messageId, index }),
    saveMessage: (messageId) => call('save_message', { messageId }),
    messageSource: (messageId) => call('message_source', { messageId }),
    printHtml: (html) => print(html),
    previewAttachment: async (messageId, index) => {
      let response: Response;
      try {
        response = await doFetch(`${base}/api/attachments/${encodeURIComponent(messageId)}/${String(index)}`, {
          credentials: 'same-origin',
        });
      } catch {
        throw new MailError('connect', 'Mocky Mail’s server can’t be reached. Check your connection and try again.');
      }
      if (!response.ok) throw await failure(response);
      return response.arrayBuffer();
    },
    // Opening a file in another app is a download in the browser.
    openAttachment: async (messageId, index) => {
      await call('save_attachment', { messageId, index });
    },
    pickAttachments: () => withFiles(PICKS.any, 'pick_attachments'),
    checkDraft: (draft) => call('check_draft', { draft }),
    sendMessage: (draft) => call('send_message', { draft }),
    saveDraft: (draft) => call('save_draft', { draft }),
    attachmentsForDraft: (messageId) => call('attachments_for_draft', { messageId }),
    listOutbox: () => call('list_outbox'),
    outboxSendNow: (id) => call('outbox_send_now', { id }),
    outboxCancel: (id) => call('outbox_cancel', { id }),
    outboxEdit: (id) => call('outbox_edit', { id }),
    syncNow: (accountId) => call('sync_now', { accountId }),
    // The server's operator updates it.
    checkForUpdate: () => Promise.resolve(null),
    installUpdate: () => Promise.reject(notInBrowser('Updating')),
    listContacts: (query) => call('list_contacts', { query }),
    getContact: (id) => call('get_contact', { id }),
    saveContact: (contact) => call('save_contact', { contact }),
    deleteContact: (id) => call('delete_contact', { id }),
    syncContacts: () => call('sync_contacts'),
    listCalendars: () => call('list_calendars'),
    listEvents: (from, to) => call('list_events', { from, to }),
    getEvent: (id) => call('get_event', { id }),
    saveEvent: (event) => call('save_event', { event }),
    deleteEvent: (id, occurrence, notify) => call('delete_event', { id, occurrence, notify: notify ?? false }),
    syncCalendars: () => call('sync_calendars'),
    answerInvitation: (id, answer, notify) => call('answer_invitation', { id, answer, notify }),
    removeCancelledEvent: (id) => call('remove_cancelled_event', { id }),
    applyInvitationReply: (id) => call('apply_invitation_reply', { id }),
    getOutOfOffice: (accountId) => call('get_out_of_office', { accountId }),
    setOutOfOffice: (accountId, settings) => call('set_out_of_office', { accountId, settings }),
    getSignature: (accountId, reply) => call('get_signature', { accountId, reply: reply ?? false }),
    listSignatures: (accountId) => call('list_signatures', { accountId }),
    saveSignature: (accountId, id, name, html) => call('save_signature', { accountId, id, name, html }),
    deleteSignature: (accountId, id) => call('delete_signature', { accountId, id }),
    listSavedReplies: () => call('list_saved_replies'),
    saveSavedReply: (id, name, html, subject) => call('save_saved_reply', { id, name, html, subject }),
    deleteSavedReply: (id) => call('delete_saved_reply', { id }),
    renderSavedReply: (id, target) =>
      call('render_saved_reply', { id, accountId: target.accountId ?? null, to: target.to ?? null, messageId: target.messageId ?? null }),
    // In-app AI keeps the user's key on their own device: not in the browser version.
    getAiSettings: () => Promise.resolve({ enabled: false, model: 'claude-opus-5-5', hasKey: false, models: [] }),
    saveAiSettings: () => Promise.reject(notInBrowser('AI')),
    testAiKey: () => Promise.reject(notInBrowser('AI')),
    aiSummarize: () => Promise.reject(notInBrowser('AI')),
    aiTranslate: () => Promise.reject(notInBrowser('AI')),
    aiCheckMessage: () => Promise.reject(notInBrowser('AI')),
    aiFindActions: () => Promise.reject(notInBrowser('AI')),
    aiAskAttachments: () => Promise.reject(notInBrowser('AI')),
    aiDraftReply: () => Promise.reject(notInBrowser('AI')),
    setSignatureDefaults: (accountId, defaultNew, defaultReply) =>
      call('set_signature_defaults', { accountId, defaultNew, defaultReply }),
    setSignatureImage: (accountId, id) => withFiles(PICKS.picture, 'set_signature_image', { accountId, id }),
    setSignatureImageWidth: (accountId, id, width) => call('set_signature_image_width', { accountId, id, width }),
    removeSignatureImage: (accountId, id) => call('remove_signature_image', { accountId, id }),
    getSettings: () => call('get_settings'),
    setSettings: (settings) => call('set_settings', { settings }),
    // Links open in a new tab, never with this page as their opener.
    openExternal: (url) => {
      if (!/^(https?|mailto):/i.test(url)) return Promise.reject(new MailError('invalid', 'That link can’t be opened.'));
      openWindow(url, '_blank', 'noopener,noreferrer');
      return Promise.resolve();
    },
    on,
    dispose,
  };
}
