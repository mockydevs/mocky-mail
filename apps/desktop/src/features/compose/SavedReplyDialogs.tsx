import { useEffect, useState, type KeyboardEvent } from 'react';

import { useMailApi } from '../../api/MailApiContext';
import { errorTitle, toAppError } from '../../api/errors';
import type { AppError, SavedReply } from '../../api/types';
import { Modal } from '../../ui/Modal';

/** First line of a saved reply, for the list. */
function preview(reply: SavedReply): string {
  const line = reply.text.split('\n').find((l) => l.trim() !== '') ?? '';
  return line.length > 90 ? `${line.slice(0, 89)}…` : line;
}

/** Choose a saved reply to put in the message. */
export function SavedReplyPicker({ onClose, onPick }: { onClose: () => void; onPick: (reply: SavedReply) => void }) {
  const api = useMailApi();
  const [replies, setReplies] = useState<SavedReply[] | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [filter, setFilter] = useState('');

  useEffect(() => {
    let active = true;
    api.listSavedReplies().then(
      (list) => {
        if (active) setReplies(list);
      },
      (e: unknown) => {
        if (active) setError(toAppError(e));
      },
    );
    return () => {
      active = false;
    };
  }, [api]);

  const words = filter.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const shown = (replies ?? []).filter((r) => {
    const hay = `${r.name}\n${r.subject ?? ''}\n${r.text}`.toLowerCase();
    return words.every((w) => hay.includes(w));
  });

  // Enter in the search box takes the first match; forms don't nest in compose.
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== 'Enter') return;
    event.preventDefault();
    event.stopPropagation();
    const first = shown[0];
    if (first) onPick(first);
  };

  return (
    <Modal title="Insert a saved reply" onClose={onClose}>
      {error ? (
        <p className="form-error" role="alert">
          {errorTitle(error.kind)}: {error.message}
        </p>
      ) : replies === null ? (
        <p className="muted" role="status">
          Loading…
        </p>
      ) : replies.length === 0 ? (
        <div className="empty">
          <p className="empty__title">No saved replies yet</p>
          <p className="empty__text">
            Write the words once in a message and choose Insert › Save as a saved reply, or add them in Settings › Saved replies.
          </p>
        </div>
      ) : (
        <>
          <label className="form-field">
            <span className="form-field__label">Find</span>
            <input
              className="field"
              type="search"
              value={filter}
              // eslint-disable-next-line jsx-a11y/no-autofocus -- the one thing to do in this dialog
              autoFocus
              onKeyDown={onKeyDown}
              onChange={(e) => {
                setFilter(e.target.value);
              }}
            />
          </label>
          {shown.length === 0 ? (
            <p className="form-hint" role="status">
              No saved reply has those words.
            </p>
          ) : (
            <ul className="saved-replies" aria-label="Saved replies">
              {shown.map((reply) => (
                <li key={reply.id}>
                  <button
                    type="button"
                    className="saved-replies__item"
                    onClick={() => {
                      onPick(reply);
                    }}
                  >
                    <span className="saved-replies__name">{reply.name}</span>
                    <span className="saved-replies__preview">{preview(reply)}</span>
                  </button>
                </li>
              ))}
            </ul>
          )}
        </>
      )}
      <div className="modal__actions">
        <button type="button" className="btn btn--secondary" onClick={onClose}>
          Cancel
        </button>
      </div>
    </Modal>
  );
}

/** Keep the message's words (and maybe its subject) as a saved reply. */
export function SaveReplyDialog({
  subject,
  hasWords,
  onClose,
  onSave,
}: {
  /** The message's subject now ('' when none). */
  subject: string;
  /** Whether there are words to save (not just a signature or a quote). */
  hasWords: boolean;
  onClose: () => void;
  onSave: (name: string, withSubject: boolean) => Promise<void>;
}) {
  const [name, setName] = useState(subject.replace(/^((re|fwd?|aw|sv):\s*)+/i, '').trim().slice(0, 80));
  // A reply's or forward's subject is about that conversation, not the words.
  const [withSubject, setWithSubject] = useState(subject.trim() !== '' && !/^(re|fwd?):/i.test(subject.trim()));
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);

  const save = () => {
    if (busy || !hasWords) return;
    if (name.trim() === '') {
      setError({ kind: 'invalid', message: 'Give the saved reply a name.' });
      return;
    }
    setBusy(true);
    setError(null);
    onSave(name, withSubject).catch((e: unknown) => {
      setBusy(false);
      setError(toAppError(e));
    });
  };
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== 'Enter') return;
    event.preventDefault();
    event.stopPropagation();
    save();
  };

  return (
    <Modal
      title="Save as a saved reply"
      description="Keeps the words you wrote, without the signature or the message you are answering. Use {first_name|there} and the like to have names filled in later."
      onClose={onClose}
      size="small"
    >
      {!hasWords ? (
        <p className="form-error" role="alert">
          Write the words to save first.
        </p>
      ) : (
        <>
          <label className="form-field">
            <span className="form-field__label">Name</span>
            <input
              className="field"
              value={name}
              maxLength={80}
              // eslint-disable-next-line jsx-a11y/no-autofocus -- the one field in this dialog
              autoFocus
              onKeyDown={onKeyDown}
              onChange={(e) => {
                setName(e.target.value);
              }}
            />
          </label>
          {subject.trim() !== '' && (
            <label className="choice">
              <input
                type="checkbox"
                checked={withSubject}
                onChange={(e) => {
                  setWithSubject(e.target.checked);
                }}
              />
              Save the subject too ({subject.trim()})
            </label>
          )}
          {error && (
            <p className="form-error" role="alert">
              {error.message}
            </p>
          )}
        </>
      )}
      <div className="modal__actions">
        <button type="button" className="btn btn--secondary" onClick={onClose}>
          Cancel
        </button>
        <button type="button" className="btn btn--primary" disabled={!hasWords || busy} onClick={save}>
          {busy ? 'Saving' : 'Save'}
        </button>
      </div>
    </Modal>
  );
}
