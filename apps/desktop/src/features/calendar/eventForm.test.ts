import { draftForm, formTimes, type EventDraft } from './eventForm';

const NOW = new Date(2026, 11, 10, 9, 0);

const draft = (over: Partial<EventDraft> = {}): EventDraft => ({
  key: 'k',
  title: 'Site visit',
  location: 'Westlands Square',
  notes: 'Bring the floor plan.',
  day: '2026-12-14',
  endDay: '2026-12-14',
  startTime: '14:00',
  endTime: '15:30',
  ...over,
});

const times = (over: Partial<EventDraft>) => {
  const form = draftForm(draft(over), 'cal', NOW, 15);
  return [form.allDay, form.startDay, form.startTime, form.endDay, form.endTime];
};

describe('draftForm', () => {
  it('starts a new event with the draft’s words and times', () => {
    const form = draftForm(draft(), 'cal', NOW, 15);
    expect(form).toMatchObject({
      calendarId: 'cal',
      title: 'Site visit',
      location: 'Westlands Square',
      notes: 'Bring the floor plan.',
      allDay: false,
      startDay: '2026-12-14',
      startTime: '14:00',
      endDay: '2026-12-14',
      endTime: '15:30',
      repeat: 'none',
      reminders: [15],
      showAs: 'busy',
      attendees: '',
    });
    expect(form.id).toBeUndefined();
    const { start, end } = formTimes(form);
    expect(end - start).toBe(90 * 60);
    expect(new Date(start * 1000).getHours()).toBe(14);
  });

  it('gives an hour when there is no end, or the end isn’t after the start', () => {
    expect(times({ endTime: null })).toEqual([false, '2026-12-14', '14:00', '2026-12-14', '15:00']);
    expect(times({ endTime: '13:00' })).toEqual([false, '2026-12-14', '14:00', '2026-12-14', '15:00']);
    expect(times({ endTime: '14:00' })).toEqual([false, '2026-12-14', '14:00', '2026-12-14', '15:00']);
    expect(times({ endTime: 'later' })).toEqual([false, '2026-12-14', '14:00', '2026-12-14', '15:00']);
    // Late at night it stops at the end of the day.
    expect(times({ startTime: '23:30', endTime: null })).toEqual([false, '2026-12-14', '23:30', '2026-12-14', '23:59']);
  });

  it('keeps an end on a later day, even at an earlier hour', () => {
    expect(times({ startTime: '22:00', endDay: '2026-12-15', endTime: '06:00' })).toEqual([
      false,
      '2026-12-14',
      '22:00',
      '2026-12-15',
      '06:00',
    ]);
    // An end day before the start isn't believed.
    expect(times({ endDay: '2026-12-01' })).toEqual([false, '2026-12-14', '14:00', '2026-12-14', '15:30']);
  });

  it('makes whole days of a draft with no start time', () => {
    const form = draftForm(draft({ startTime: null, endTime: null, endDay: '2026-12-16' }), 'cal', NOW, -1);
    expect(form).toMatchObject({ allDay: true, startDay: '2026-12-14', endDay: '2026-12-16', showAs: 'free', reminders: [] });
    const { start, end } = formTimes(form);
    expect(start).toBe(Date.UTC(2026, 11, 14) / 1000);
    expect(end).toBe(Date.UTC(2026, 11, 17) / 1000);
    // A start the app can't read is no start.
    expect(times({ startTime: '2pm' })).toEqual([true, '2026-12-14', expect.any(String), '2026-12-14', expect.any(String)]);
    expect(times({ startTime: '25:00' })[0]).toBe(true);
  });
});
