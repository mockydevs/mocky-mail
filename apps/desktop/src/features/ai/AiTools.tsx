import { useEffect, useRef, useState } from 'react';

import { useMailApi } from '../../api/MailApiContext';
import { toAppError } from '../../api/errors';
import type { AiLanguage, AiText, AppError, MessageDetail } from '../../api/types';
import { copyText } from '../../lib/clipboard';
import { Icon } from '../../ui/Icon';
import { MenuButton, MenuItem } from '../../ui/Menu';
import { modelName, useAiSettings } from './useAiSettings';

type Job = 'summary' | AiLanguage;

const BUSY: Record<Job, string> = {
  summary: 'Summarizing…',
  en: 'Translating into English…',
  sw: 'Translating into Kiswahili…',
};

const TITLE: Record<Job, string> = {
  summary: 'Summary',
  en: 'In English',
  sw: 'Kwa Kiswahili',
};

type State =
  | { phase: 'idle' }
  | { phase: 'busy'; job: Job }
  | { phase: 'done'; job: Job; result: AiText }
  | { phase: 'failed'; job: Job; error: AppError };

/**
 * The reading pane's AI bar, when AI is on: summarize the conversation or
 * translate the message. What comes back is shown as text, marked as
 * written by AI. Hidden for encrypted mail, which is never sent.
 */
export function AiTools({ message }: { message: MessageDetail }) {
  const api = useMailApi();
  const settings = useAiSettings();
  const [state, setState] = useState<State>({ phase: 'idle' });
  const [copied, setCopied] = useState(false);
  // Answers that come after the reader moved on (the pane keys this by
  // message, so another message is another instance) are dropped.
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    return () => {
      live.current = false;
    };
  }, []);

  if (!settings?.enabled || message.encrypted === true || message.encryption) return null;

  const run = (job: Job) => {
    setCopied(false);
    setState({ phase: 'busy', job });
    const asked = job === 'summary' ? api.aiSummarize(message.id) : api.aiTranslate(message.id, job);
    asked.then(
      (result) => {
        if (live.current) setState({ phase: 'done', job, result });
      },
      (e: unknown) => {
        if (live.current) setState({ phase: 'failed', job, error: toAppError(e) });
      },
    );
  };

  const busy = state.phase === 'busy';

  return (
    <div className="ai-tools">
      <div className="ai-tools__bar" role="toolbar" aria-label="AI">
        <button
          type="button"
          className="btn btn--ghost btn--small"
          disabled={busy}
          onClick={() => {
            run('summary');
          }}
        >
          <Icon name="sparkle" size={16} />
          Summarize
        </button>
        <MenuButton label="Translate" icon="globe" text="Translate" className="btn btn--ghost btn--small" disabled={busy} align="left">
          <MenuItem
            onSelect={() => {
              run('en');
            }}
          >
            Into English
          </MenuItem>
          <MenuItem
            onSelect={() => {
              run('sw');
            }}
          >
            Into Kiswahili
          </MenuItem>
        </MenuButton>
        {busy && (
          <span className="muted" role="status">
            {BUSY[state.job]}
          </span>
        )}
      </div>

      {state.phase === 'failed' && (
        <div className="ai-tools__card ai-tools__card--error" role="alert">
          <p>{state.error.message}</p>
          <div className="ai-tools__actions">
            <button
              type="button"
              className="btn btn--secondary btn--small"
              onClick={() => {
                run(state.job);
              }}
            >
              Try again
            </button>
            <button
              type="button"
              className="btn btn--ghost btn--small"
              onClick={() => {
                setState({ phase: 'idle' });
              }}
            >
              Close
            </button>
          </div>
        </div>
      )}

      {state.phase === 'done' && (
        <section className="ai-tools__card" aria-label={TITLE[state.job]}>
          <h3 className="ai-tools__title">
            <Icon name="sparkle" size={16} />
            {TITLE[state.job]}
          </h3>
          <div className="ai-tools__text">{state.result.text}</div>
          {state.result.truncated && <p className="form-hint">This was cut off at the length limit.</p>}
          {state.result.leftOut > 0 && (
            <p className="form-hint">
              The conversation is long:{' '}
              {state.result.leftOut === 1 ? 'the earliest message was' : `the ${String(state.result.leftOut)} earliest messages were`}{' '}
              left out.
            </p>
          )}
          <p className="ai-tools__note">Written by {modelName(settings, state.result.model)}. AI can get things wrong: check what matters.</p>
          <div className="ai-tools__actions">
            <button
              type="button"
              className="btn btn--ghost btn--small"
              onClick={() => {
                copyText(state.result.text).then(
                  (ok) => {
                    setCopied(ok);
                  },
                  () => {
                    setCopied(false);
                  },
                );
              }}
            >
              <Icon name="copy" size={16} />
              {copied ? 'Copied' : 'Copy'}
            </button>
            <button
              type="button"
              className="btn btn--ghost btn--small"
              onClick={() => {
                setState({ phase: 'idle' });
              }}
            >
              Close
            </button>
          </div>
        </section>
      )}
    </div>
  );
}
