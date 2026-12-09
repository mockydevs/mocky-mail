import { useState, type KeyboardEvent } from 'react';

import { formatSendTime, nowSeconds } from '../../lib/format';
import { Modal } from '../../ui/Modal';
import { dateInputValue, fromInputs, MAX_SEND_LATER_SECS, sendTimeProblem, timeInputValue } from './sendLater';

interface Props {
  /** The time to start from (Unix seconds). */
  initial: number;
  onClose: () => void;
  onPick: (at: number) => void;
  /** The clock (Unix seconds). */
  now?: () => number;
}

/** Pick the date and time a message sends, in this device's time zone. */
export function SendLaterDialog({ initial, onClose, onPick, now: clock = nowSeconds }: Props) {
  const start = new Date(initial * 1000);
  const [date, setDate] = useState(dateInputValue(start));
  const [time, setTime] = useState(timeInputValue(start));
  const [tried, setTried] = useState(false);
  const now = clock();
  const at = fromInputs(date, time);
  const problem = sendTimeProblem(at, now);

  const submit = () => {
    setTried(true);
    if (problem === null && at !== null) onPick(at);
  };
  // Compose is a form already, and forms do not nest: Enter here schedules,
  // and goes no further (compose must not take it as Send).
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== 'Enter') return;
    event.preventDefault();
    event.stopPropagation();
    submit();
  };

  return (
    <Modal
      title="Send later"
      description="Pick when this message goes. It waits in the Outbox until then; Mocky Mail needs to be running at that time."
      onClose={onClose}
      size="small"
    >
      <div>
        <label className="form-field">
          <span className="form-field__label">Date</span>
          <input
            type="date"
            className="field"
            onKeyDown={onKeyDown}
            value={date}
            min={dateInputValue(new Date(now * 1000))}
            max={dateInputValue(new Date((now + MAX_SEND_LATER_SECS) * 1000))}
            onChange={(e) => {
              setDate(e.target.value);
            }}
          />
        </label>
        <label className="form-field">
          <span className="form-field__label">Time</span>
          <input
            type="time"
            className="field"
            onKeyDown={onKeyDown}
            value={time}
            onChange={(e) => {
              setTime(e.target.value);
            }}
          />
        </label>
        {problem !== null && tried ? (
          <p className="form-error" role="alert">
            {problem}
          </p>
        ) : (
          at !== null && problem === null && <p className="form-hint">Sends {formatSendTime(at, now)}.</p>
        )}
        <div className="modal__actions">
          <button type="button" className="btn btn--secondary" onClick={onClose}>
            Cancel
          </button>
          <button type="button" className="btn btn--primary" onClick={submit}>
            Schedule send
          </button>
        </div>
      </div>
    </Modal>
  );
}
