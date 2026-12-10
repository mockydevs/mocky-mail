import { useId, useState } from 'react';

import { useMailApi } from '../../api/MailApiContext';
import { toAppError } from '../../api/errors';
import type { AiSettings, AppError } from '../../api/types';
import { Icon } from '../../ui/Icon';
import { ConfirmDialog } from '../../ui/Modal';
import { announceAiSettings, modelName, useAiSettings } from '../ai/useAiSettings';

export const AI_KEYS_PAGE = 'https://console.anthropic.com/settings/keys';

/**
 * Settings › AI: summaries, translations and reply drafts written by
 * Claude, with the user's own Anthropic API key (kept in the system
 * keychain). Off until the user turns it on.
 */
export function AiSection() {
  const api = useMailApi();
  const id = useId();
  const settings = useAiSettings();
  const [key, setKey] = useState('');
  const [replacing, setReplacing] = useState(false);
  const [busy, setBusy] = useState<'save' | 'test' | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const [confirmRemove, setConfirmRemove] = useState(false);

  if (settings === null) {
    return (
      <fieldset className="settings__group" data-section="ai">
        <legend className="settings__legend">AI</legend>
        <p className="muted" role="status">
          Loading…
        </p>
      </fieldset>
    );
  }

  const save = (enabled: boolean, model: string | null, apiKey: string | null, message: string) => {
    setError(null);
    setDone(null);
    setBusy('save');
    api.saveAiSettings(enabled, model, apiKey).then(
      (next: AiSettings) => {
        announceAiSettings(api, next);
        setBusy(null);
        setDone(message);
        if (apiKey !== null) {
          setKey('');
          setReplacing(false);
        }
      },
      (e: unknown) => {
        setBusy(null);
        setError(toAppError(e));
      },
    );
  };

  const test = () => {
    setError(null);
    setDone(null);
    setBusy('test');
    api.testAiKey(key.trim() === '' ? null : key, settings.model).then(
      (check) => {
        setBusy(null);
        setDone(`The key works: ${check.model} is ready.`);
      },
      (e: unknown) => {
        setBusy(null);
        setError(toAppError(e));
      },
    );
  };

  const typing = !settings.hasKey || replacing;
  const chosen = settings.models.find((m) => m.id === settings.model);

  return (
    <fieldset className="settings__group ai-settings" data-section="ai">
      <legend className="settings__legend">AI</legend>
      <p className="form-hint">
        Summaries, translations, reply drafts and scam checks by Claude, with your own Anthropic API key. Nothing is sent
        until you press an AI button. Then only what that button needs goes to Anthropic: the conversation, and for
        drafts a few of your sent messages so it writes like you. Encrypted mail is never sent. Anthropic bills your
        account for what you use.
      </p>

      <label className="choice">
        <input
          type="checkbox"
          checked={settings.enabled}
          disabled={busy !== null || !settings.hasKey}
          onChange={(e) => {
            save(e.target.checked, null, null, e.target.checked ? 'AI is on.' : 'AI is off.');
          }}
        />
        Use AI in Mocky Mail
      </label>
      {!settings.hasKey && <p className="form-hint">Add your API key below to turn AI on.</p>}

      {typing ? (
        <div className="ai-settings__key">
          <label className="form-field">
            <span className="form-field__label">Anthropic API key</span>
            <input
              className="field"
              type="password"
              autoComplete="off"
              spellCheck={false}
              placeholder="sk-ant-…"
              value={key}
              onChange={(e) => {
                setKey(e.target.value);
              }}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && key.trim() !== '') {
                  e.preventDefault();
                  save(true, null, key, 'Key saved in your system keychain. AI is on.');
                }
              }}
            />
          </label>
          <div className="ai-settings__actions">
            <button
              type="button"
              className="btn btn--primary btn--small"
              disabled={busy !== null || key.trim() === ''}
              onClick={() => {
                save(true, null, key, 'Key saved in your system keychain. AI is on.');
              }}
            >
              {busy === 'save' ? 'Saving…' : 'Save key'}
            </button>
            <button
              type="button"
              className="btn btn--secondary btn--small"
              disabled={busy !== null || key.trim() === ''}
              onClick={test}
            >
              {busy === 'test' ? 'Testing…' : 'Test key'}
            </button>
            {replacing && (
              <button
                type="button"
                className="btn btn--ghost btn--small"
                onClick={() => {
                  setReplacing(false);
                  setKey('');
                  setError(null);
                }}
              >
                Cancel
              </button>
            )}
          </div>
          <p className="form-hint">
            <button
              type="button"
              className="btn btn--link"
              onClick={() => {
                api.openExternal(AI_KEYS_PAGE).catch((e: unknown) => {
                  setError(toAppError(e));
                });
              }}
            >
              <Icon name="external" size={16} />
              Make a key in the Claude Console
            </button>
          </p>
        </div>
      ) : (
        <div className="ai-settings__actions">
          <span className="form-hint">Your key is saved in your system keychain.</span>
          <button
            type="button"
            className="btn btn--secondary btn--small"
            disabled={busy !== null}
            onClick={test}
          >
            {busy === 'test' ? 'Testing…' : 'Test key'}
          </button>
          <button
            type="button"
            className="btn btn--ghost btn--small"
            disabled={busy !== null}
            onClick={() => {
              setReplacing(true);
              setDone(null);
            }}
          >
            Replace key
          </button>
          <button
            type="button"
            className="btn btn--ghost btn--small"
            disabled={busy !== null}
            onClick={() => {
              setConfirmRemove(true);
            }}
          >
            Remove key
          </button>
        </div>
      )}

      <label className="form-field">
        <span className="form-field__label" id={`${id}-model`}>
          Model
        </span>
        <select
          className="field"
          value={settings.model}
          disabled={busy !== null}
          onChange={(e) => {
            const next = e.target.value;
            save(settings.enabled, next, null, `${modelName(settings, next)} will write from now on.`);
          }}
        >
          {settings.models.map((m) => (
            <option key={m.id} value={m.id}>
              {m.name}
            </option>
          ))}
        </select>
      </label>
      {chosen && <p className="form-hint">{chosen.detail}</p>}

      {error && (
        <p className="form-error" role="alert">
          {error.message}
        </p>
      )}
      {done && (
        <p className="form-hint" role="status">
          {done}
        </p>
      )}

      {confirmRemove && (
        <ConfirmDialog
          title="Remove your API key?"
          description="Mocky Mail forgets the key and turns AI off. The key itself still works in the Claude Console until you delete it there."
          confirmLabel="Remove key"
          danger
          onCancel={() => {
            setConfirmRemove(false);
          }}
          onConfirm={() => {
            setConfirmRemove(false);
            save(false, null, '', 'Key removed. AI is off.');
          }}
        />
      )}
    </fieldset>
  );
}
