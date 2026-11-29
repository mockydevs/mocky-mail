import { useCallback, useEffect, useMemo, useState } from 'react';

import { createHttpMailApi, type HttpMailApi, type HttpMailApiOptions } from '../api/httpMailApi';
import { toAppError } from '../api/errors';
import { App } from '../app/App';
import { composeWindowKey } from '../features/compose/ComposeWindow';
import { messageWindowId } from '../features/reader/MessageWindow';
import { SignIn } from './SignIn';
import { WebAuthProvider } from './WebAuthContext';
import type { ServerInfo, SessionState, WebAuth, WebUser } from './webAuth';

type Phase =
  | { kind: 'loading' }
  | { kind: 'unreachable'; message: string }
  | { kind: 'signed-out'; server: ServerInfo; totp: boolean }
  | { kind: 'signed-in'; server: ServerInfo; user: WebUser };

function phaseOf(state: SessionState): Phase {
  if (state.signedIn && state.user) return { kind: 'signed-in', server: state.server, user: state.user };
  return { kind: 'signed-out', server: state.server, totp: state.totpRequired === true };
}

/**
 * An invitation link: `#invite=<code>&email=<address>`. The code is in the
 * fragment, which browsers never send, so it stays out of the server's and
 * any proxy's logs. `?invite=…` (older links) still works.
 */
export function invitation(search: string, hash = ''): { code: string; email: string } | null {
  for (const part of [hash.replace(/^#/, ''), search]) {
    const params = new URLSearchParams(part);
    const code = params.get('invite');
    if (code) return { code, email: params.get('email') ?? '' };
  }
  return null;
}

interface Props {
  auth: WebAuth;
  /** `location.search`: a message or compose tab (or an older invitation link). */
  search: string;
  /** `location.hash`: an invitation. */
  hash?: string;
  /** Replaceable in tests. */
  createApi?: (options: HttpMailApiOptions) => HttpMailApi;
}

/**
 * The browser version: the sign-in screens until someone is signed in, then
 * the same app as on the desktop, talking to mocky-mail-server.
 */
export function WebApp({ auth, search, hash = '', createApi = createHttpMailApi }: Props) {
  const [phase, setPhase] = useState<Phase>({ kind: 'loading' });
  const invite = useMemo(() => invitation(search, hash), [search, hash]);

  const load = useCallback(() => {
    auth.session().then(
      (state) => {
        setPhase(phaseOf(state));
      },
      (e: unknown) => {
        setPhase({ kind: 'unreachable', message: toAppError(e).message });
      },
    );
  }, [auth]);

  useEffect(load, [load]);

  const signedOut = useCallback(() => {
    setPhase((current) =>
      current.kind === 'signed-in' ? { kind: 'signed-out', server: current.server, totp: false } : current,
    );
  }, []);

  const userId = phase.kind === 'signed-in' ? phase.user.id : null;
  const api = useMemo(
    () => (userId ? createApi({ csrf: () => auth.csrf(), onSignedOut: signedOut }) : null),
    [userId, auth, createApi, signedOut],
  );
  useEffect(() => () => api?.dispose(), [api]);

  const refresh = useCallback(async () => {
    const state = await auth.session();
    setPhase(phaseOf(state));
  }, [auth]);

  const signOut = useCallback(() => {
    auth.logout().then(signedOut, signedOut);
  }, [auth, signedOut]);

  if (phase.kind === 'loading') {
    return (
      <div className="splash" aria-busy="true">
        Opening Mocky Mail
      </div>
    );
  }
  if (phase.kind === 'unreachable') {
    return (
      <div className="splash" role="alert">
        <p>{phase.message}</p>
        <button type="button" className="btn btn--secondary" onClick={load}>
          Try again
        </button>
      </div>
    );
  }
  if (phase.kind === 'signed-out' || !api) {
    const server = phase.server;
    const totp = phase.kind === 'signed-out' && phase.totp;
    return (
      <SignIn
        key={totp ? 'totp' : 'password'}
        auth={auth}
        server={server}
        mode={totp ? 'totp' : invite && server.registration !== 'closed' ? 'register' : 'sign-in'}
        invite={invite}
        onSignedIn={(state) => {
          // The invitation is used up; keep it out of the address bar.
          if (invite) window.history.replaceState(null, '', window.location.pathname);
          setPhase(phaseOf(state));
        }}
      />
    );
  }
  return (
    <WebAuthProvider value={{ auth, user: phase.user, signOut, refresh }}>
      <App api={api} messageId={messageWindowId(search)} composeKey={composeWindowKey(search)} />
    </WebAuthProvider>
  );
}
