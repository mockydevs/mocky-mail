import { useEffect, useRef, useState } from 'react';

import { useMailApi } from '../../api/MailApiContext';
import { toAppError } from '../../api/errors';
import type { AiCheck, AiLanguage, AiSettings, AiText, AppError, MessageDetail } from '../../api/types';
import { copyText } from '../../lib/clipboard';
import { Icon } from '../../ui/Icon';
import { MenuButton, MenuItem } from '../../ui/Menu';
import { modelName, useAiSettings } from './useAiSettings';

type TextJob = 'summary' | AiLanguage;
type Job = TextJob | 'check';

const BUSY: Record<Job, string> = {
  summary: 'Summarizing…',
  en: 'Translating into English…',
  sw: 'Translating into Kiswahili…',
  check: 'Checking for scams…',
};

const TITLE: Record<TextJob, string> = {
  summary: 'Summary',
  en: 'In English',
  sw: 'Kwa Kiswahili',
};

/** What a high-risk message is called, by the AI's kind. */
const DANGER: Record<string, string> = {
  phishing: 'This looks like phishing',
  scam: 'This looks like a scam',
  impersonation: 'This looks like someone pretending to be someone else',
  malware: 'This may carry a harmful file',
  spam: 'This looks like junk mail',
};

function checkTitle(check: AiCheck): string {
  if (check.risk === 'high') return DANGER[check.kind] ?? 'This looks dangerous';
  if (check.risk === 'medium') return 'Be careful with this message';
  return 'No warning signs found';
}

type State =
  | { phase: 'idle' }
  | { phase: 'busy'; job: Job }
  | { phase: 'done'; job: TextJob; result: AiText }
  | { phase: 'checked'; check: AiCheck }
  | { phase: 'failed'; job: Job; error: AppError };

function Lines({ title, lines }: { title: string; lines: string[] }) {
  if (lines.length === 0) return null;
  return (
    <>
      <h4 className="ai-tools__subtitle">{title}</h4>
      <ul className="ai-tools__list" aria-label={title}>
        {lines.map((line, i) => (
          // Lines can repeat; their place is their identity.
          <li key={i}>{line}</li>
        ))}
      </ul>
    </>
  );
}

/** The verdict of Check for scams: the device's own findings, then the AI's. */
function CheckCard({
  check,
  settings,
  onJunk,
  onClose,
}: {
  check: AiCheck;
  settings: AiSettings;
  onJunk?: (() => void) | undefined;
  onClose: () => void;
}) {
  return (
    <section className={`ai-tools__card ai-tools__card--${check.risk}`} aria-label="Scam check">
      <h3 className="ai-tools__title">
        <Icon name={check.risk === 'low' ? 'shield' : 'alert'} size={16} />
        {checkTitle(check)}
      </h3>
      <div className="ai-tools__text">{check.summary}</div>
      {check.raised && (
        <p className="form-hint">Mocky Mail’s own checks found a warning sign, so take care whatever the AI concluded.</p>
      )}
      <Lines title="What Mocky Mail found" lines={check.found} />
      <Lines title="What the AI noticed" lines={check.reasons} />
      <Lines title="What to do" lines={check.advice} />
      <p className="ai-tools__note">
        Checked by {modelName(settings, check.model)}. AI can miss a scam and can doubt honest mail. If you’re unsure, ask the sender in
        a way you already trust, not by replying.
      </p>
      <div className="ai-tools__actions">
        {check.risk !== 'low' && onJunk && (
          <button type="button" className="btn btn--secondary btn--small" onClick={onJunk}>
            <Icon name="junk" size={16} />
            Move to Junk
          </button>
        )}
        <button type="button" className="btn btn--ghost btn--small" onClick={onClose}>
          Close
        </button>
      </div>
    </section>
  );
}

/**
 * The reading pane's AI bar, when AI is on: summarize the conversation,
 * translate the message, or check it for scams. What comes back is shown
 * as text, marked as written by AI. Hidden for encrypted mail, which is
 * never sent.
 */
export function AiTools({ message, onJunk }: { message: MessageDetail; onJunk?: (() => void) | undefined }) {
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

  const failed = (job: Job) => (e: unknown) => {
    if (live.current) setState({ phase: 'failed', job, error: toAppError(e) });
  };

  const run = (job: Job) => {
    setCopied(false);
    setState({ phase: 'busy', job });
    if (job === 'check') {
      api.aiCheckMessage(message.id).then((check) => {
        if (live.current) setState({ phase: 'checked', check });
      }, failed(job));
      return;
    }
    const asked = job === 'summary' ? api.aiSummarize(message.id) : api.aiTranslate(message.id, job);
    asked.then((result) => {
      if (live.current) setState({ phase: 'done', job, result });
    }, failed(job));
  };

  const busy = state.phase === 'busy';
  const close = () => {
    setState({ phase: 'idle' });
  };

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
        <button
          type="button"
          className="btn btn--ghost btn--small"
          disabled={busy}
          title="Look this message over for phishing, scams and harmful attachments"
          onClick={() => {
            run('check');
          }}
        >
          <Icon name="shield" size={16} />
          Check for scams
        </button>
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
            <button type="button" className="btn btn--ghost btn--small" onClick={close}>
              Close
            </button>
          </div>
        </div>
      )}

      {state.phase === 'checked' && <CheckCard check={state.check} settings={settings} onJunk={onJunk} onClose={close} />}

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
            <button type="button" className="btn btn--ghost btn--small" onClick={close}>
              Close
            </button>
          </div>
        </section>
      )}
    </div>
  );
}
