import { useEffect, useId, useRef, useState, type DragEvent } from 'react';

import { useMailApi } from '../../api/MailApiContext';
import { toAppError } from '../../api/errors';
import type { AppError, SavedReply } from '../../api/types';
import { ConfirmDialog } from '../../ui/Modal';

/** A new one being written, before it is saved. */
const BLANK: SavedReply = { id: '', name: '', subject: null, html: '', text: '', updatedAt: 0 };

/**
 * Saved replies, for every account: words sent again and again, put into a
 * message with Insert › Saved reply.
 */
export function SavedReplies() {
  const api = useMailApi();
  const [replies, setReplies] = useState<SavedReply[] | null>(null);
  const [adding, setAdding] = useState(false);
  const [error, setError] = useState<AppError | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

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

  /** Run a change; show the list as stored. */
  const change = (run: () => Promise<SavedReply[]>, success: string): Promise<boolean> => {
    setBusy(true);
    setError(null);
    setDone(null);
    return run().then(
      (next) => {
        setBusy(false);
        setReplies(next);
        setDone(success);
        return true;
      },
      (e: unknown) => {
        setBusy(false);
        setError(toAppError(e));
        return false;
      },
    );
  };

  return (
    <fieldset className="settings__group" data-section="saved-replies">
      <legend className="settings__legend">Saved replies</legend>
      <p className="form-hint">
        Words you send again and again, for every account. Put one in a message with Insert › Saved reply. Names fill
        themselves in: {'{first_name}'}, {'{last_name}'}, {'{name}'} and {'{email}'} of the person you write to,{' '}
        {'{my_name}'} and {'{my_first_name}'} for you, {'{date}'} and {'{day}'}. {'{first_name|there}'} says
        &ldquo;there&rdquo; when the name isn&rsquo;t known.
      </p>
      {replies === null && !error && (
        <p className="muted" role="status">
          Loading…
        </p>
      )}
      {replies !== null && replies.length === 0 && !adding && <p className="form-hint">No saved replies yet.</p>}
      {adding && (
        <OneReply
          reply={BLANK}
          busy={busy}
          onSave={(name, subject, html) =>
            change(() => api.saveSavedReply(null, name, html, subject), 'Saved reply added.').then((ok) => {
              if (ok) setAdding(false);
              return ok;
            })
          }
          onCancel={() => {
            setAdding(false);
          }}
        />
      )}
      {(replies ?? []).map((reply) => (
        <OneReply
          key={`${reply.id}:${String(reply.updatedAt)}`}
          reply={reply}
          busy={busy}
          onSave={(name, subject, html) =>
            change(() => api.saveSavedReply(reply.id, name, html, subject), 'Saved reply saved.')
          }
          onDelete={() => change(() => api.deleteSavedReply(reply.id), 'Saved reply deleted.').then(() => undefined)}
        />
      ))}
      {!adding && replies !== null && (
        <div className="signature-editor__actions">
          <button
            type="button"
            className="btn btn--secondary"
            disabled={busy}
            onClick={() => {
              setDone(null);
              setAdding(true);
            }}
          >
            New saved reply
          </button>
        </div>
      )}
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
    </fieldset>
  );
}

function OneReply({
  reply,
  busy,
  onSave,
  onDelete,
  onCancel,
}: {
  reply: SavedReply;
  busy: boolean;
  /** Resolves true once stored. */
  onSave: (name: string, subject: string | null, html: string) => Promise<boolean>;
  onDelete?: () => Promise<void>;
  onCancel?: () => void;
}) {
  const id = useId();
  const box = useRef<HTMLDivElement>(null);
  const isNew = reply.id === '';
  const [name, setName] = useState(reply.name);
  const [subject, setSubject] = useState(reply.subject ?? '');
  const [edited, setEdited] = useState(isNew);
  const [confirm, setConfirm] = useState(false);

  // Show the cleaned HTML the backend stored; whatever is typed or pasted is
  // cleaned again when it is saved.
  useEffect(() => {
    if (box.current) box.current.innerHTML = reply.html;
  }, [reply.html]);

  const save = (html: string) => {
    // Kept as edited when the save fails, so it can be tried again.
    void onSave(name, subject.trim() === '' ? null : subject, html).then((ok) => {
      if (ok && !isNew) setEdited(false);
    });
  };

  const refuseDrop = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault();
  };

  return (
    <section className="signature-editor__item" aria-label={isNew ? 'New saved reply' : `Saved reply: ${reply.name}`}>
      <label className="form-field">
        <span className="form-field__label">Name</span>
        <input
          className="field"
          value={name}
          maxLength={80}
          onChange={(e) => {
            setName(e.target.value);
            setEdited(true);
          }}
        />
      </label>
      <label className="form-field">
        <span className="form-field__label">Subject (optional, used when a message has none)</span>
        <input
          className="field"
          value={subject}
          maxLength={300}
          onChange={(e) => {
            setSubject(e.target.value);
            setEdited(true);
          }}
        />
      </label>
      <p className="form-field__label" id={`${id}-words`}>
        Words
      </p>
      <div
        ref={box}
        className="signature-editor__box field"
        role="textbox"
        aria-multiline="true"
        aria-labelledby={`${id}-words`}
        contentEditable={!busy}
        suppressContentEditableWarning
        tabIndex={0}
        onDrop={refuseDrop}
        onInput={() => {
          setEdited(true);
        }}
      />
      <div className="signature-editor__actions">
        <button
          type="button"
          className="btn btn--secondary"
          disabled={busy || !edited}
          onClick={() => {
            save(box.current?.innerHTML ?? '');
          }}
        >
          {isNew ? 'Add saved reply' : 'Save'}
        </button>
        {onCancel && (
          <button type="button" className="btn btn--link" disabled={busy} onClick={onCancel}>
            Cancel
          </button>
        )}
        {onDelete && (
          <button
            type="button"
            className="btn btn--link btn--danger-text"
            disabled={busy}
            onClick={() => {
              setConfirm(true);
            }}
          >
            Delete
          </button>
        )}
      </div>
      {confirm && onDelete && (
        <ConfirmDialog
          title={`Delete “${reply.name}”?`}
          description="It is removed from every account. Messages you already sent with it are not changed."
          confirmLabel="Delete"
          danger
          onConfirm={() => {
            setConfirm(false);
            void onDelete();
          }}
          onCancel={() => {
            setConfirm(false);
          }}
        />
      )}
    </section>
  );
}
