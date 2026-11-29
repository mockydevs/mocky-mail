import { MailError, toAppError } from '../api/errors';

/** The person signed in to the browser version (its own account, not a mailbox). */
export interface WebUser {
  id: string;
  email: string;
  totpEnabled: boolean;
  recoveryCodesLeft: number;
}

/** What the server allows, known before signing in. */
export interface ServerInfo {
  registration: 'open' | 'invite' | 'closed';
  google: boolean;
  microsoft: boolean;
}

export interface SessionState {
  signedIn: boolean;
  /** Password accepted; the authenticator code comes next. */
  totpRequired?: boolean;
  user?: WebUser;
  server: ServerInfo;
}

export interface TotpEnrolment {
  /** Base32, for typing into an authenticator app. */
  secret: string;
  otpauthUri: string;
  /** A data: URL of the QR code. */
  qrCode: string | null;
}

/** The server's own accounts: sign in, register, TOTP, password, sign out. */
export interface WebAuth {
  /** The session's CSRF token, once known. */
  csrf: () => string | null;
  session: () => Promise<SessionState>;
  login: (email: string, password: string) => Promise<SessionState>;
  register: (email: string, password: string, invite: string | null) => Promise<SessionState>;
  totp: (code: string) => Promise<SessionState>;
  logout: () => Promise<void>;
  changePassword: (current: string, next: string) => Promise<void>;
  enrolTotp: () => Promise<TotpEnrolment>;
  /** The recovery codes, shown once. */
  confirmTotp: (password: string, code: string) => Promise<string[]>;
  disableTotp: (password: string, code: string) => Promise<void>;
}

interface Options {
  base?: string;
  fetch?: typeof fetch;
}

export function createWebAuth(options: Options = {}): WebAuth {
  const base = options.base ?? '';
  const doFetch = options.fetch ?? ((input, init) => fetch(input, init));
  let csrf: string | null = null;

  async function send<T>(method: 'GET' | 'POST', path: string, body?: unknown): Promise<T> {
    const headers: Record<string, string> = {};
    if (body !== undefined) headers['Content-Type'] = 'application/json';
    if (csrf && method === 'POST') headers['X-CSRF-Token'] = csrf;
    let response: Response;
    try {
      response = await doFetch(`${base}${path}`, {
        method,
        credentials: 'same-origin',
        headers,
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
    } catch {
      throw new MailError('connect', 'Mocky Mail’s server can’t be reached. Check your connection and try again.');
    }
    let json: unknown = null;
    try {
      json = await response.json();
    } catch {
      // Not JSON: handled below.
    }
    const record = (json ?? {}) as Record<string, unknown>;
    if (typeof record['csrfToken'] === 'string') csrf = record['csrfToken'];
    if (!response.ok) {
      if (record['error']) throw toAppError(record['error']);
      throw new MailError('internal', 'Something went wrong on the server. Please try again.');
    }
    return json as T;
  }

  const signedOut = (state: SessionState) => {
    if (!state.signedIn && !state.totpRequired) csrf = null;
    return state;
  };

  return {
    csrf: () => csrf,
    session: () => send<SessionState>('GET', '/api/session').then(signedOut),
    login: (email, password) => send<SessionState>('POST', '/api/auth/login', { email, password }),
    register: (email, password, invite) =>
      send<SessionState>('POST', '/api/auth/register', { email, password, invite }),
    totp: (code) => send<SessionState>('POST', '/api/auth/totp', { code }),
    logout: async () => {
      try {
        await send('POST', '/api/auth/logout', {});
      } finally {
        csrf = null;
      }
    },
    changePassword: async (current, next) => {
      await send('POST', '/api/auth/password', { current, next });
    },
    enrolTotp: () => send<TotpEnrolment>('POST', '/api/auth/totp/enrol', {}),
    confirmTotp: (password, code) =>
      send<{ recoveryCodes: string[] }>('POST', '/api/auth/totp/confirm', { password, code }).then((r) => r.recoveryCodes),
    disableTotp: async (password, code) => {
      await send('POST', '/api/auth/totp/disable', { password, code });
    },
  };
}
