import { useState, type KeyboardEvent } from 'react';

import { errorTitle, toAppError } from '../../api/errors';
import type { AppError } from '../../api/types';
import { Modal } from '../../ui/Modal';

/** Longest instructions, characters (as the engine allows). */
export const MAX_AI_INSTRUCTIONS = 2000;

/**
 * Compose › Insert › Write with AI: what the draft should say. Replying,
 * the words may be left out for a suitable reply. The draft goes into the
 * message for the user to read; nothing is sent.
 */
export function AiDraftDialog({
  replying,
  model,
  onClose,
  onWrite,
}: {
  replying: boolean;
  /** The model's name, for the note. */
  model: string;
  onClose: () => void;
  /** Write the draft into the message; rejects with the reason it couldn't. */
  onWrite: (instructions: string) => Promise<void>;
}) {
  const [instructions, setInstructions] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<AppError | null>(null);

  const tooLong = instructions.length > MAX_AI_INSTRUCTIONS;
  const empty = instructions.trim() === '';
  const blocked = busy || tooLong || (!replying && empty);

  const write = () => {
    if (blocked) return;
    setBusy(true);
    setError(null);
    onWrite(instructions.trim()).catch((e: unknown) => {
      setBusy(false);
      setError(toAppError(e));
    });
  };

  // Ctrl+Enter writes; Enter alone is a new line. Forms don't nest in compose.
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== 'Enter' || !(event.ctrlKey || event.metaKey)) return;
    event.preventDefault();
    event.stopPropagation();
    write();
  };

  return (
    <Modal title="Write with AI" onClose={busy ? () => undefined : onClose}>
      <label className="form-field">
        <span className="form-field__label">What should it say?</span>
        <textarea
          className="field"
          rows={4}
          value={instructions}
          placeholder={
            replying
              ? 'For example: say yes, and ask whether Thursday at 10 works.'
              : 'For example: tell the team the office is closed on Friday.'
          }
          // eslint-disable-next-line jsx-a11y/no-autofocus -- the one thing to do in this dialog
          autoFocus
          disabled={busy}
          onKeyDown={onKeyDown}
          onChange={(e) => {
            setInstructions(e.target.value);
          }}
        />
      </label>
      {tooLong ? (
        <p className="form-error" role="alert">
          Keep it under {MAX_AI_INSTRUCTIONS} characters.
        </p>
      ) : (
        <p className="form-hint">
          {replying ? 'Leave it empty for a suitable reply. ' : ''}
          {model} writes it in your style, from your sent mail, into the message. Read it before you send.
        </p>
      )}
      {busy && (
        <p className="muted" role="status">
          Writing…
        </p>
      )}
      {error && (
        <p className="form-error" role="alert">
          {errorTitle(error.kind)}: {error.message}
        </p>
      )}
      <div className="modal__actions">
        <button type="button" className="btn btn--secondary" disabled={busy} onClick={onClose}>
          Cancel
        </button>
        <button type="button" className="btn btn--primary" disabled={blocked} onClick={write}>
          {busy ? 'Writing…' : 'Write draft'}
        </button>
      </div>
    </Modal>
  );
}
