/**
 * Send later: the quick choices compose offers, and the checks for a time
 * picked by hand. Times are in this device's own time zone, as the user
 * thinks of them; everything else works in Unix seconds.
 */

/** As the backend allows: a year ahead at most (docs/ipc.md, send_message). */
export const MAX_SEND_LATER_SECS = 366 * 24 * 60 * 60;
/** A chosen time this far in the past still sends (at once). */
export const SEND_LATER_GRACE_SECS = 5 * 60;
/** A time picked by hand must be at least this far ahead. */
const MIN_AHEAD_SECS = 60;

export interface SendLaterChoice {
  /** Stable key, for tests and React. */
  id: 'later-today' | 'tomorrow-morning' | 'tomorrow-afternoon' | 'monday-morning';
  label: string;
  /** Unix seconds. */
  at: number;
}

const seconds = (date: Date): number => Math.floor(date.getTime() / 1000);

/** `date` moved by `days` at `hour`:00 local time. */
function at(date: Date, days: number, hour: number): Date {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate() + days, hour, 0, 0, 0);
}

/**
 * The quick choices from `now`: later today (on the hour, at least two hours
 * ahead, if that is no later than 8 pm), tomorrow morning (8:00) and afternoon (13:00),
 * and Monday morning unless tomorrow is Monday.
 */
export function sendLaterChoices(now: Date): SendLaterChoice[] {
  const choices: SendLaterChoice[] = [];
  const soon = new Date(now.getTime());
  soon.setMinutes(0, 0, 0);
  soon.setHours(soon.getHours() + 3);
  if (soon.getDate() === now.getDate() && soon.getHours() <= 20) {
    choices.push({ id: 'later-today', label: 'Later today', at: seconds(soon) });
  }
  choices.push({ id: 'tomorrow-morning', label: 'Tomorrow morning', at: seconds(at(now, 1, 8)) });
  choices.push({ id: 'tomorrow-afternoon', label: 'Tomorrow afternoon', at: seconds(at(now, 1, 13)) });
  // Days until the coming Monday (1..7); skipped when that is tomorrow.
  const toMonday = ((8 - now.getDay()) % 7) || 7;
  if (toMonday > 1) {
    choices.push({ id: 'monday-morning', label: 'Monday morning', at: seconds(at(now, toMonday, 8)) });
  }
  return choices;
}

/** `YYYY-MM-DD` for a date input, in local time. */
export function dateInputValue(date: Date): string {
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${String(date.getFullYear())}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

/** `HH:MM` for a time input, in local time. */
export function timeInputValue(date: Date): string {
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/** A date input's and a time input's values as Unix seconds (local time); null if either is not valid. */
export function fromInputs(date: string, time: string): number | null {
  const d = /^(\d{4})-(\d{2})-(\d{2})$/.exec(date);
  const t = /^(\d{2}):(\d{2})$/.exec(time);
  if (!d || !t) return null;
  const year = Number(d[1]);
  const month = Number(d[2]);
  const day = Number(d[3]);
  const hour = Number(t[1]);
  const minute = Number(t[2]);
  const value = new Date(year, month - 1, day, hour, minute, 0, 0);
  // Rolled over (31 February, 25:00): not a real time.
  if (value.getFullYear() !== year || value.getMonth() !== month - 1 || value.getDate() !== day) return null;
  // A time a clock change skips (or 24:00) is not a real time either.
  if (value.getHours() !== hour || value.getMinutes() !== minute) return null;
  return seconds(value);
}

/** What is wrong with a time picked by hand, or null when it can be used. */
export function sendTimeProblem(at: number | null, now: number): string | null {
  if (at === null) return 'Pick a date and a time.';
  if (at < now + MIN_AHEAD_SECS) return 'Pick a time in the future.';
  if (at > now + MAX_SEND_LATER_SECS) return 'Messages can be scheduled up to a year ahead.';
  return null;
}
