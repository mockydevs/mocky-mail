import { useId, useRef, useState, type SyntheticEvent } from 'react';

import { toAppError } from '../api/errors';
import { PasswordField } from '../ui/PasswordField';
import { useWebAuth } from './WebAuthContext';
import type { TotpEnrolment } from './webAuth';

/**
 * Settings › Your sign-in (the browser version only): who is signed in,
 * sign out, change the password, and two-step sign-in with an
 * authenticator app.
 */
export function WebAccountSection() {
  const web = useWebAuth();
  const id = useId();
  if (!web) return null;
  return (
    <section className="settings__group settings__group--wide web-account" aria-labelledby={`${id}-title`} data-section="sign-in">
      <h2 id={`${id}-title`} className="settings__legend">
        Your sign-in
      </h2>
      <div className="web-account__who">
        <p>
          Signed in to this server as <strong>{web.user.email}</strong>.
        </p>
        <button type="button" className="btn btn--secondary" onClick={web.signOut}>
          Sign out
        </button>
      </div>
      <ChangePassword />
      <TwoStep />
    </section>
  );
}

function ChangePassword() {
  const web = useWebAuth();
  const id = useId();
  const current = useRef<HTMLInputElement>(null);
  const next = useRef<HTMLInputElement>(null);
  const again = useRef<HTMLInputElement>(null);
  const [message, setMessage] = useState<{ tone: 'error' | 'done'; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  if (!web) return null;

  const submit = (event: SyntheticEvent) => {
    event.preventDefault();
    const now = current.current?.value ?? '';
    const wanted = next.current?.value ?? '';
    if (now === '' || wanted === '') {
      setMessage({ tone: 'error', text: 'Enter your current password and a new one.' });
      return;
    }
    if (wanted !== (again.current?.value ?? '')) {
      setMessage({ tone: 'error', text: 'The two new passwords don’t match.' });
      return;
    }
    setBusy(true);
    setMessage(null);
    web.auth.changePassword(now, wanted).then(
      () => {
        setBusy(false);
        for (const field of [current, next, again]) if (field.current) field.current.value = '';
        setMessage({ tone: 'done', text: 'Password changed. Other browsers signed in to this account were signed out.' });
      },
      (e: unknown) => {
        setBusy(false);
        setMessage({ tone: 'error', text: toAppError(e).message });
      },
    );
  };

  return (
    <form className="web-account__form" aria-labelledby={`${id}-title`} onSubmit={submit} noValidate>
      <h3 id={`${id}-title`} className="web-account__title">
        Change password
      </h3>
      <div className="form-field">
        <label className="form-field__label" htmlFor={`${id}-current`}>
          Current password
        </label>
        <PasswordField id={`${id}-current`} inputRef={current} autoComplete="current-password" />
      </div>
      <div className="form-field">
        <label className="form-field__label" htmlFor={`${id}-next`}>
          New password
        </label>
        <PasswordField id={`${id}-next`} inputRef={next} autoComplete="new-password" />
      </div>
      <div className="form-field">
        <label className="form-field__label" htmlFor={`${id}-again`}>
          New password again
        </label>
        <PasswordField id={`${id}-again`} inputRef={again} autoComplete="new-password" />
      </div>
      {message && (
        <p className={message.tone === 'error' ? 'form-error' : 'form-hint'} role={message.tone === 'error' ? 'alert' : 'status'}>
          {message.text}
        </p>
      )}
      <div>
        <button type="submit" className="btn btn--secondary" disabled={busy}>
          Change password
        </button>
      </div>
    </form>
  );
}

function TwoStep() {
  const web = useWebAuth();
  const id = useId();
  const [enrolment, setEnrolment] = useState<TotpEnrolment | null>(null);
  const [codes, setCodes] = useState<string[] | null>(null);
  const [code, setCode] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const password = useRef<HTMLInputElement>(null);
  if (!web) return null;

  const fail = (e: unknown) => {
    setBusy(false);
    setError(toAppError(e).message);
  };

  const start = () => {
    setBusy(true);
    setError(null);
    web.auth.enrolTotp().then((e) => {
      setBusy(false);
      setEnrolment(e);
    }, fail);
  };

  const confirm = (event: SyntheticEvent) => {
    event.preventDefault();
    const typed = password.current?.value ?? '';
    if (typed === '' || code.trim() === '') {
      setError('Enter your password and the 6-digit code your app shows.');
      return;
    }
    setBusy(true);
    setError(null);
    web.auth.confirmTotp(typed, code.trim()).then((recovery) => {
      setBusy(false);
      setCode('');
      setEnrolment(null);
      setCodes(recovery);
    }, fail);
  };

  const disable = (event: SyntheticEvent) => {
    event.preventDefault();
    const typed = password.current?.value ?? '';
    if (typed === '' || code.trim() === '') {
      setError('Enter your password and a code from your app (or a recovery code).');
      return;
    }
    setBusy(true);
    setError(null);
    web.auth.disableTotp(typed, code.trim()).then(() => {
      setBusy(false);
      setCode('');
      void web.refresh();
    }, fail);
  };

  const codeField = (label: string) => (
    <label className="form-field" htmlFor={`${id}-code`}>
      <span className="form-field__label">{label}</span>
      <input
        id={`${id}-code`}
        className="field"
        autoComplete="one-time-code"
        autoCapitalize="off"
        spellCheck={false}
        value={code}
        onChange={(e) => {
          setCode(e.target.value);
        }}
      />
    </label>
  );

  const errorLine = error && (
    <p className="form-error" role="alert">
      {error}
    </p>
  );

  if (codes) {
    return (
      <div className="web-account__form" role="region" aria-labelledby={`${id}-codes`}>
        <h3 id={`${id}-codes`} className="web-account__title">
          Save your recovery codes
        </h3>
        <p>
          Two-step sign-in is on. If you lose your phone, each of these codes signs you in once. Keep them somewhere safe;
          they won’t be shown again.
        </p>
        <ul className="web-account__codes">
          {codes.map((c) => (
            <li key={c}>
              <code>{c}</code>
            </li>
          ))}
        </ul>
        <div>
          <button
            type="button"
            className="btn btn--primary"
            onClick={() => {
              setCodes(null);
              void web.refresh();
            }}
          >
            I’ve saved them
          </button>
        </div>
      </div>
    );
  }

  if (web.user.totpEnabled) {
    return (
      <form className="web-account__form" aria-labelledby={`${id}-title`} onSubmit={disable} noValidate>
        <h3 id={`${id}-title`} className="web-account__title">
          Two-step sign-in
        </h3>
        <p>
          On: signing in asks for a code from your authenticator app. {web.user.recoveryCodesLeft} recovery code
          {web.user.recoveryCodesLeft === 1 ? '' : 's'} left.
        </p>
        <div className="form-field">
          <label className="form-field__label" htmlFor={`${id}-password`}>
            Password
          </label>
          <PasswordField id={`${id}-password`} inputRef={password} autoComplete="current-password" />
        </div>
        {codeField('Code from your app, or a recovery code')}
        {errorLine}
        <div>
          <button type="submit" className="btn btn--secondary" disabled={busy}>
            Turn off two-step sign-in
          </button>
        </div>
      </form>
    );
  }

  if (enrolment) {
    return (
      <form className="web-account__form" aria-labelledby={`${id}-title`} onSubmit={confirm} noValidate>
        <h3 id={`${id}-title`} className="web-account__title">
          Set up two-step sign-in
        </h3>
        <p>Scan this with an authenticator app (such as Aegis, Google Authenticator or 1Password), then enter your password and the code it shows.</p>
        {enrolment.qrCode && <img className="web-account__qr" src={enrolment.qrCode} alt="QR code for your authenticator app" width={200} height={200} />}
        <p className="form-hint">
          Can’t scan it? Enter this key instead: <code className="web-account__secret">{enrolment.secret}</code>
        </p>
        <div className="form-field">
          <label className="form-field__label" htmlFor={`${id}-password`}>
            Password
          </label>
          <PasswordField id={`${id}-password`} inputRef={password} autoComplete="current-password" />
        </div>
        {codeField('Code from your app')}
        {errorLine}
        <div className="web-account__buttons">
          <button type="submit" className="btn btn--primary" disabled={busy}>
            Turn on
          </button>
          <button
            type="button"
            className="btn btn--secondary"
            onClick={() => {
              setEnrolment(null);
              setError(null);
            }}
          >
            Cancel
          </button>
        </div>
      </form>
    );
  }

  return (
    <div className="web-account__form">
      <h3 className="web-account__title">Two-step sign-in</h3>
      <p>Off. Turn it on to ask for a code from your phone as well as your password.</p>
      {errorLine}
      <div>
        <button type="button" className="btn btn--secondary" disabled={busy} onClick={start}>
          Set up two-step sign-in
        </button>
      </div>
    </div>
  );
}
