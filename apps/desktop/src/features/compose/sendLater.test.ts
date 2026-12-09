import { dateInputValue, fromInputs, MAX_SEND_LATER_SECS, sendLaterChoices, sendTimeProblem, timeInputValue } from './sendLater';

/** Local time, as the user sees it. */
const local = (month: number, day: number, hour: number, minute = 0) => new Date(2026, month - 1, day, hour, minute);
const secs = (date: Date) => Math.floor(date.getTime() / 1000);
const choices = (now: Date) => Object.fromEntries(sendLaterChoices(now).map((c) => [c.id, c.at]));

describe('send later choices', () => {
  it('offers later today, tomorrow and Monday on a weekday morning', () => {
    // Wednesday 9 December, 10:30.
    expect(choices(local(12, 9, 10, 30))).toEqual({
      'later-today': secs(local(12, 9, 13)),
      'tomorrow-morning': secs(local(12, 10, 8)),
      'tomorrow-afternoon': secs(local(12, 10, 13)),
      'monday-morning': secs(local(12, 14, 8)),
    });
  });

  it('keeps later today at least two hours ahead and no later than 8 pm', () => {
    expect(choices(local(12, 9, 10, 0))['later-today']).toBe(secs(local(12, 9, 13)));
    expect(choices(local(12, 9, 17, 59))['later-today']).toBe(secs(local(12, 9, 20)));
    expect(choices(local(12, 9, 18, 0))['later-today']).toBeUndefined();
    // Late at night "later" would be tomorrow: not offered.
    expect(choices(local(12, 9, 23, 30))['later-today']).toBeUndefined();
  });

  it('leaves out Monday when tomorrow is Monday, and means next Monday on a Monday', () => {
    // Sunday 13 December: tomorrow morning is Monday already.
    const sunday = choices(local(12, 13, 9));
    expect(sunday['monday-morning']).toBeUndefined();
    expect(sunday['tomorrow-morning']).toBe(secs(local(12, 14, 8)));
    // Monday 14 December: the next Monday.
    expect(choices(local(12, 14, 9))['monday-morning']).toBe(secs(local(12, 21, 8)));
    // Saturday 12 December: the coming Monday.
    expect(choices(local(12, 12, 9))['monday-morning']).toBe(secs(local(12, 14, 8)));
  });

  it('crosses months and years', () => {
    // Thursday 31 December 2026.
    const eve = choices(local(12, 31, 9));
    expect(eve['tomorrow-morning']).toBe(secs(new Date(2027, 0, 1, 8)));
    expect(eve['monday-morning']).toBe(secs(new Date(2027, 0, 4, 8)));
  });

  it('every choice is in the future and within a year', () => {
    for (let hour = 0; hour < 24; hour++) {
      const now = local(12, 9, hour, 45);
      for (const choice of sendLaterChoices(now)) {
        expect(sendTimeProblem(choice.at, secs(now))).toBeNull();
      }
    }
  });
});

describe('picking a time by hand', () => {
  it('reads the inputs in local time and writes them back the same', () => {
    const at = fromInputs('2026-12-10', '09:05');
    expect(at).toBe(secs(local(12, 10, 9, 5)));
    const date = new Date((at ?? 0) * 1000);
    expect(dateInputValue(date)).toBe('2026-12-10');
    expect(timeInputValue(date)).toBe('09:05');
  });

  it('refuses dates and times that do not exist or are not complete', () => {
    for (const [date, time] of [
      ['2026-02-30', '09:00'],
      ['2026-13-01', '09:00'],
      ['2026-12-10', '24:00'],
      ['2026-12-10', '09:60'],
      ['2026-12-10', '9:00'],
      ['', '09:00'],
      ['2026-12-10', ''],
      ['10/12/2026', '09:00'],
    ] as const) {
      expect(fromInputs(date, time)).toBeNull();
    }
  });

  it('needs a time at least a minute ahead and at most a year ahead', () => {
    const now = secs(local(12, 9, 10));
    expect(sendTimeProblem(null, now)).toBe('Pick a date and a time.');
    expect(sendTimeProblem(now - 3600, now)).toBe('Pick a time in the future.');
    expect(sendTimeProblem(now + 30, now)).toBe('Pick a time in the future.');
    expect(sendTimeProblem(now + 60, now)).toBeNull();
    expect(sendTimeProblem(now + MAX_SEND_LATER_SECS, now)).toBeNull();
    expect(sendTimeProblem(now + MAX_SEND_LATER_SECS + 1, now)).toBe('Messages can be scheduled up to a year ahead.');
  });
});
