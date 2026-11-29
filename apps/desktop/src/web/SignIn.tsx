import { useId, useRef, useState, type SyntheticEvent } from 'react';

import { toAppError } from '../api/errors';
import { Logo } from '../ui/Icon';
import { PasswordField } from '../ui/PasswordField';
import type { ServerInfo, SessionState, WebAuth } from './webAuth';

export type SignInMode = 'sign-in' | 'register' | 'totp';

interface Props {
  auth: WebAuth;
  server: ServerInfo;
  /** Where to start: the TOTP step when the password was given already. */
  mode: SignInMode;
  /** From an invitation link (`?invite=…&email=…`). */
  invite?: { code: string; email: string } | null;
  onSignedIn: (state: SessionState) => void;
}

/**
 * The browser version's front door: sign in, make an account (when this
 * server allows it), and the authenticator code when two-step sign-in is on.
 */
export function SignIn({ auth, server, mode: initial, invite = null, onSignedIn }: Props) {
  const id = useId();
  const [mode, setMode] = useState<SignInMode>(initial);
  const [email, setEmail] = useState(invite?.email ?? '');
  const [code, setCode] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const password = useRef<HTMLInputElement>(null);
  const confirm = useRef<HTMLInputElement>(null);

  const canRegister = server.registration === 'open' || (server.registration === 'invite' && invite !== null);

  const switchTo = (next: SignInMode) => {
    setError(null);
    setCode('');
    setMode(next);
  };

  const run = (work: () => Promise<SessionState>) => {
    setBusy(true);
    setError(null);
    work().then(
      (state) => {
        setBusy(false);
        if (state.signedIn) onSignedIn(state);
        else if (state.totpRequired) switchTo('totp');
      },
      (e: unknown) => {
        setBusy(false);
        setError(toAppError(e).message);
      },
    );
  };

  const submit = (event: SyntheticEvent) => {
    event.preventDefault();
    if (busy) return;
    const typed = password.current?.value ?? '';
    if (mode === 'totp') {
      if (code.trim() === '') {
        setError('Enter the code from your authenticator app.');
        return;
      }
      run(() => auth.totp(code.trim()));
      return;
    }
    if (email.trim() === '' || typed === '') {
      setError('Enter your email address and password.');
      return;
    }
    if (mode === 'register') {
      if (typed !== (confirm.current?.value ?? '')) {
        setError('The two passwords don’t match.');
        return;
      }
      run(() => auth.register(email.trim(), typed, invite?.code ?? null));
      return;
    }
    run(() => auth.login(email.trim(), typed));
  };

  const title = mode === 'register' ? 'Create your account' : mode === 'totp' ? 'Two-step sign-in' : 'Sign in';

  return (
    <main className="welcome web-signin">
      <section className="welcome__intro">
        <div className="brand">
          <Logo />
          <span className="brand__name">Mocky Mail</span>
        </div>
        <div className="welcome__body">
          <h1 className="welcome__title">Your mail, in the browser</h1>
          <p className="welcome__text">
            Sign in to reach your accounts from anywhere. Mail keeps syncing and sending on the server while you’re away.
          </p>
        </div>
        <p className="welcome__foot">Private, open-source email · mailer.co.ke</p>
      </section>
      <div className="welcome__main">
        <form className="account-form" aria-labelledby={`${id}-title`} onSubmit={submit} noValidate>
          <header className="account-form__header">
            <h2 id={`${id}-title`} className="account-form__title">
              {title}
            </h2>
            {mode === 'totp' && (
              <p className="muted">Enter the 6-digit code from your authenticator app, or one of your recovery codes.</p>
            )}
            {mode === 'register' && server.registration === 'invite' && (
              <p className="muted">You were invited to this server. Choose a password of at least 10 characters.</p>
            )}
          </header>

          {mode === 'totp' ? (
            <label className="form-field" htmlFor={`${id}-code`}>
              <span className="form-field__label">Code</span>
              <input
                id={`${id}-code`}
                className="field"
                inputMode="text"
                autoComplete="one-time-code"
                autoCapitalize="off"
                spellCheck={false}
                value={code}
                onChange={(e) => {
                  setCode(e.target.value);
                }}
              />
            </label>
          ) : (
            <>
              <label className="form-field" htmlFor={`${id}-email`}>
                <span className="form-field__label">Email address</span>
                <input
                  id={`${id}-email`}
                  className="field"
                  type="email"
                  autoComplete="username"
                  autoCapitalize="off"
                  spellCheck={false}
                  value={email}
                  readOnly={mode === 'register' && invite !== null}
                  onChange={(e) => {
                    setEmail(e.target.value);
                  }}
                />
              </label>
              <div className="form-field">
                <label className="form-field__label" htmlFor={`${id}-password`}>
                  Password
                </label>
                <PasswordField
                  id={`${id}-password`}
                  inputRef={password}
                  autoComplete={mode === 'register' ? 'new-password' : 'current-password'}
                />
              </div>
              {mode === 'register' && (
                <div className="form-field">
                  <label className="form-field__label" htmlFor={`${id}-confirm`}>
                    Password again
                  </label>
                  <PasswordField id={`${id}-confirm`} inputRef={confirm} autoComplete="new-password" />
                </div>
              )}
            </>
          )}

          {error && (
            <p className="form-error" role="alert">
              {error}
            </p>
          )}

          <div className="account-form__actions">
            <button type="submit" className="btn btn--primary btn--large account-form__submit" disabled={busy}>
              {busy && <span className="spinner" aria-hidden="true" />}
              {mode === 'register' ? 'Create account' : mode === 'totp' ? 'Continue' : 'Sign in'}
            </button>
          </div>

          <p className="account-form__foot">
            {mode === 'sign-in' && canRegister && (
              <button
                type="button"
                className="btn btn--link"
                onClick={() => {
                  switchTo('register');
                }}
              >
                Create an account
              </button>
            )}
            {mode === 'sign-in' && server.registration === 'invite' && invite === null && (
              <span className="muted">New accounts here are by invitation.</span>
            )}
            {mode !== 'sign-in' && (
              <button
                type="button"
                className="btn btn--link"
                onClick={() => {
                  switchTo('sign-in');
                }}
              >
                {mode === 'totp' ? 'Start again' : 'I already have an account'}
              </button>
            )}
          </p>
        </form>
      </div>
    </main>
  );
}
