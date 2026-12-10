import { useEffect, useRef, useState } from 'react';

import { useMailApi } from '../../api/MailApiContext';
import { toAppError } from '../../api/errors';
import type {
  AiActions,
  AiCheck,
  AiEventIdea,
  AiLanguage,
  AiSettings,
  AiTaskIdea,
  AiText,
  AppError,
  MessageDetail,
} from '../../api/types';
import { dayText, fromDayKey, fromInputs, timeText, utcMidnight } from '../calendar/calendarTime';
import { copyText } from '../../lib/clipboard';
import { Icon } from '../../ui/Icon';
import { MenuButton, MenuItem } from '../../ui/Menu';
import { modelName, useAiSettings } from './useAiSettings';

type TextJob = 'summary' | AiLanguage;
type Job = TextJob | 'check' | 'actions';

const BUSY: Record<Job, string> = {
  summary: 'Summarizing…',
  en: 'Translating into English…',
  sw: 'Translating into Kiswahili…',
  check: 'Checking for scams…',
  actions: 'Looking for tasks and dates…',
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
  | { phase: 'found'; actions: AiActions }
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

const DAY_KEY = /^\d{4}-\d{2}-\d{2}$/;
const CLOCK = /^\d{2}:\d{2}$/;

/** "Mon 14 Dec, 14:00 – 15:00", "Mon 14 – Wed 16 Dec, all day". */
function eventWhen(e: AiEventIdea): string {
  const first = dayText(fromDayKey(e.day));
  const last = e.endDay !== e.day ? dayText(fromDayKey(e.endDay)) : null;
  if (e.startTime === null) return last ? `${first} – ${last}, all day` : `${first}, all day`;
  const start = timeText(fromInputs(e.day, e.startTime));
  if (e.endTime === null) return `${first}, ${start}`;
  const end = timeText(fromInputs(e.endDay, e.endTime));
  return last ? `${first}, ${start} – ${last}, ${end}` : `${first}, ${start} – ${end}`;
}

/** Suggestions whose dates the app can read; anything else is left out. */
function readable(actions: AiActions): { tasks: AiTaskIdea[]; events: AiEventIdea[] } {
  const clock = (time: string | null) => time === null || CLOCK.test(time);
  return {
    tasks: actions.tasks
      .filter((t) => t.title.trim() !== '')
      .map((t) => (t.due !== null && !DAY_KEY.test(t.due) ? { ...t, due: null } : t)),
    events: actions.events.filter(
      (e) => e.title.trim() !== '' && DAY_KEY.test(e.day) && DAY_KEY.test(e.endDay) && clock(e.startTime) && clock(e.endTime),
    ),
  };
}

/**
 * What Find tasks and dates found: things to do, each with Add task, and
 * dates, each with Add to calendar (which opens the event editor filled
 * in). Nothing is added until the reader presses a button.
 */
function ActionsCard({
  message,
  actions,
  settings,
  onAddEvent,
  onClose,
}: {
  message: MessageDetail;
  actions: AiActions;
  settings: AiSettings;
  onAddEvent?: ((idea: AiEventIdea) => void) | undefined;
  onClose: () => void;
}) {
  const api = useMailApi();
  const [added, setAdded] = useState<Record<number, 'adding' | 'added'>>({});
  const [error, setError] = useState<AppError | null>(null);
  const { tasks, events } = readable(actions);

  const addTask = (idea: AiTaskIdea, index: number) => {
    setError(null);
    setAdded((now) => ({ ...now, [index]: 'adding' }));
    api
      .listTaskLists()
      .then((lists) => {
        const list = lists.find((l) => l.provider === 'device') ?? lists[0];
        if (!list) throw new Error('There is no task list to add to yet.');
        return api.saveTask({
          id: null,
          listId: list.id,
          title: idea.title,
          notes: idea.notes,
          due: idea.due === null ? null : utcMidnight(idea.due),
          reminder: null,
          importance: 'normal',
          completed: false,
          messageId: message.id,
          categories: [],
        });
      })
      .then(
        () => {
          setAdded((now) => ({ ...now, [index]: 'added' }));
        },
        (e: unknown) => {
          setAdded((now) => Object.fromEntries(Object.entries(now).filter(([key]) => key !== String(index))));
          setError(toAppError(e));
        },
      );
  };

  return (
    <section className="ai-tools__card" aria-label="Tasks and dates">
      <h3 className="ai-tools__title">
        <Icon name="check" size={16} />
        Tasks and dates
      </h3>
      {tasks.length === 0 && events.length === 0 && (
        <div className="ai-tools__text">Nothing to do or to put in the calendar was found in this message.</div>
      )}
      {tasks.length > 0 && (
        <>
          <h4 className="ai-tools__subtitle">To do</h4>
          <ul className="ai-tools__ideas" aria-label="To do">
            {tasks.map((task, i) => (
              // Their place is their identity: the list doesn't change once shown.
              <li key={i} className="ai-tools__idea">
                <div className="ai-tools__idea-text">
                  <strong>{task.title}</strong>
                  {task.due !== null && <span className="muted">Due {dayText(fromDayKey(task.due))}</span>}
                  {task.notes !== '' && <span>{task.notes}</span>}
                </div>
                <button
                  type="button"
                  className="btn btn--secondary btn--small"
                  aria-label={`${added[i] === 'added' ? 'Added' : 'Add task'}: ${task.title}`}
                  disabled={added[i] !== undefined}
                  onClick={() => {
                    addTask(task, i);
                  }}
                >
                  {added[i] === 'added' ? (
                    <>
                      <Icon name="check" size={16} />
                      Added
                    </>
                  ) : added[i] === 'adding' ? (
                    'Adding…'
                  ) : (
                    'Add task'
                  )}
                </button>
              </li>
            ))}
          </ul>
        </>
      )}
      {events.length > 0 && (
        <>
          <h4 className="ai-tools__subtitle">Dates</h4>
          <ul className="ai-tools__ideas" aria-label="Dates">
            {events.map((event, i) => (
              <li key={i} className="ai-tools__idea">
                <div className="ai-tools__idea-text">
                  <strong>{event.title}</strong>
                  <span className="muted">{eventWhen(event)}</span>
                  {event.location !== '' && <span>{event.location}</span>}
                  {event.notes !== '' && <span>{event.notes}</span>}
                </div>
                {onAddEvent && (
                  <button
                    type="button"
                    className="btn btn--secondary btn--small"
                    aria-label={`Add to calendar: ${event.title}`}
                    onClick={() => {
                      onAddEvent(event);
                    }}
                  >
                    <Icon name="calendar" size={16} />
                    Add to calendar
                  </button>
                )}
              </li>
            ))}
          </ul>
        </>
      )}
      {error && (
        <p className="form-error" role="alert">
          {error.message}
        </p>
      )}
      <p className="ai-tools__note">
        Found by {modelName(settings, actions.model)}. AI can get dates and details wrong: check them against the message before you add
        anything.
      </p>
      <div className="ai-tools__actions">
        <button type="button" className="btn btn--ghost btn--small" onClick={onClose}>
          Close
        </button>
      </div>
    </section>
  );
}

/**
 * The reading pane's AI bar, when AI is on: summarize the conversation,
 * translate the message, check it for scams, or find the tasks and dates
 * in it. What comes back is shown as text, marked as written by AI.
 * Hidden for encrypted mail, which is never sent.
 */
export function AiTools({
  message,
  onJunk,
  onAddEvent,
}: {
  message: MessageDetail;
  onJunk?: (() => void) | undefined;
  onAddEvent?: ((idea: AiEventIdea) => void) | undefined;
}) {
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
    if (job === 'actions') {
      api.aiFindActions(message.id).then((actions) => {
        if (live.current) setState({ phase: 'found', actions });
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
        <button
          type="button"
          className="btn btn--ghost btn--small"
          disabled={busy}
          title="Find what this message asks you to do, and the dates in it"
          onClick={() => {
            run('actions');
          }}
        >
          <Icon name="check" size={16} />
          Find tasks and dates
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

      {state.phase === 'found' && (
        <ActionsCard message={message} actions={state.actions} settings={settings} onAddEvent={onAddEvent} onClose={close} />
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
            <button type="button" className="btn btn--ghost btn--small" onClick={close}>
              Close
            </button>
          </div>
        </section>
      )}
    </div>
  );
}
