import { screen, within } from '@testing-library/react';
import { vi } from 'vitest';

import type { AiActions, AiCheck, AiFilesAnswer, AiText } from '../../api/types';
import { dayText } from '../calendar/calendarTime';
import { MOCK_MESSAGES } from '../../api/mock/mockData';
import { MOCK_SECURITY_MESSAGES } from '../../api/mock/mockSecurity';
import { accountFolders, deferred, reader, renderApp, rows } from '../../test/renderApp';

const pane = () => within(reader());

async function openFirst(options: Parameters<typeof renderApp>[0] = {}) {
  const ctx = renderApp(options);
  await rows();
  await pane().findByText(/Attached is the revised quotation/);
  return ctx;
}

describe('AI in the reading pane', () => {
  it('stays hidden until AI is on', async () => {
    await openFirst();
    expect(pane().queryByRole('toolbar', { name: 'AI' })).not.toBeInTheDocument();
    expect(pane().queryByRole('button', { name: 'Summarize' })).not.toBeInTheDocument();
  });

  it('summarizes the conversation, marked as written by AI', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    const bar = within(await pane().findByRole('toolbar', { name: 'AI' }));
    await user.click(bar.getByRole('button', { name: 'Summarize' }));
    const card = within(await pane().findByRole('region', { name: 'Summary' }));
    expect(card.getByText(/Wanjiru Kamau wrote about “Revised quotation/)).toHaveTextContent('For you: - Reply to Wanjiru Kamau.');
    expect(card.getByText(/^Written by Claude Opus 5\.5\./)).toHaveTextContent('AI can get things wrong');
    expect(api.aiCalls).toEqual([{ method: 'aiSummarize', messageId: 'm1' }]);

    await user.click(card.getByRole('button', { name: 'Close' }));
    expect(pane().queryByRole('region', { name: 'Summary' })).not.toBeInTheDocument();
  });

  it('shows the answer as text, never as HTML', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    const answer: AiText = {
      text: '<img src=x onerror=alert(1)> <b>bold</b>',
      html: '',
      model: 'claude-opus-5-5',
      truncated: true,
      leftOut: 3,
    };
    vi.spyOn(api, 'aiSummarize').mockResolvedValue(answer);
    await user.click(await pane().findByRole('button', { name: 'Summarize' }));
    const card = await pane().findByRole('region', { name: 'Summary' });
    expect(card.querySelector('img, b')).toBeNull();
    expect(within(card).getByText('<img src=x onerror=alert(1)> <b>bold</b>')).toBeInTheDocument();
    expect(within(card).getByText('This was cut off at the length limit.')).toBeInTheDocument();
    expect(within(card).getByText(/the 3 earliest messages were left out/)).toBeInTheDocument();
  });

  it('translates into Kiswahili or English', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    await user.click(await pane().findByRole('button', { name: 'Translate' }));
    await user.click(screen.getByRole('menuitem', { name: 'Into Kiswahili' }));
    const card = within(await pane().findByRole('region', { name: 'Kwa Kiswahili' }));
    expect(card.getByText(/^Kiswahili: Hi,/)).toBeInTheDocument();

    await user.click(pane().getByRole('button', { name: 'Translate' }));
    await user.click(screen.getByRole('menuitem', { name: 'Into English' }));
    expect(await pane().findByRole('region', { name: 'In English' })).toBeInTheDocument();
    expect(pane().queryByRole('region', { name: 'Kwa Kiswahili' })).not.toBeInTheDocument();
    expect(api.aiCalls.map((c) => c.language)).toEqual(['sw', 'en']);
  });

  it('says it is working, and lets the buttons rest meanwhile', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    const later = deferred<AiText>();
    vi.spyOn(api, 'aiSummarize').mockReturnValue(later.promise);
    await user.click(await pane().findByRole('button', { name: 'Summarize' }));
    expect(pane().getByRole('status')).toHaveTextContent('Summarizing…');
    expect(pane().getByRole('button', { name: 'Summarize' })).toBeDisabled();
    expect(pane().getByRole('button', { name: 'Translate' })).toBeDisabled();
    later.resolve({ text: 'Done.', html: '<p>Done.</p>', model: 'claude-haiku-5-5', truncated: false, leftOut: 0 });
    const card = within(await pane().findByRole('region', { name: 'Summary' }));
    expect(card.getByText(/^Written by claude-haiku-5-5|^Written by Claude Haiku 5\.5/)).toBeInTheDocument();
    expect(pane().getByRole('button', { name: 'Summarize' })).toBeEnabled();
  });

  it('explains a failure and tries again', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    api.failNext('aiSummarize', { kind: 'auth', message: 'Anthropic didn’t accept your API key. Check it in Settings › AI.' });
    await user.click(await pane().findByRole('button', { name: 'Summarize' }));
    const alert = within(await pane().findByRole('alert'));
    expect(alert.getByText(/didn’t accept your API key/)).toBeInTheDocument();
    await user.click(alert.getByRole('button', { name: 'Try again' }));
    expect(await pane().findByRole('region', { name: 'Summary' })).toBeInTheDocument();
    expect(pane().queryByRole('alert')).not.toBeInTheDocument();
  });

  it('drops an answer once the reader moves to another message', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    const later = deferred<AiText>();
    vi.spyOn(api, 'aiSummarize').mockReturnValueOnce(later.promise);
    await user.click(await pane().findByRole('button', { name: 'Summarize' }));
    await user.click((await rows()).getByRole('button', { name: /Lunch on Friday/ }));
    await pane().findByRole('heading', { name: /Lunch on Friday/ });
    later.resolve({ text: 'Old answer', html: '', model: 'claude-opus-5-5', truncated: false, leftOut: 0 });
    await Promise.resolve();
    expect(pane().queryByText('Old answer')).not.toBeInTheDocument();
    expect(pane().queryByRole('status')).not.toBeInTheDocument();
    expect(pane().getByRole('button', { name: 'Summarize' })).toBeEnabled();
  });

  it('is not offered for encrypted mail, which is never sent', async () => {
    const { user } = await openFirst({ ai: { enabled: true }, messages: [...MOCK_MESSAGES, ...MOCK_SECURITY_MESSAGES] });
    await user.click((await rows()).getByRole('button', { name: /Site access codes/ }));
    await pane().findByText(/door codes for the site/);
    expect(pane().queryByRole('toolbar', { name: 'AI' })).not.toBeInTheDocument();
  });

  it('appears as soon as AI is turned on in Settings', async () => {
    const { user } = await openFirst();
    await user.click(screen.getByRole('button', { name: 'Settings' }));
    const group = within(await screen.findByRole('group', { name: 'AI' }));
    await user.type(group.getByLabelText('Anthropic API key'), 'sk-ant-api03-0123456789abcdef{Enter}');
    await group.findByText('Key saved in your system keychain. AI is on.');
    await user.click(screen.getByRole('button', { name: 'Mail' }));
    expect(await pane().findByRole('toolbar', { name: 'AI' })).toBeInTheDocument();
  });
});

const PHISH: AiCheck = {
  risk: 'high',
  kind: 'phishing',
  summary: 'It asks you to sign in on a page that isn’t the bank’s.',
  reasons: ['The link opens login-verify.example, not the bank.', 'It gives you 24 hours.'],
  advice: ['Don’t open the link.', 'Call the bank on the number on your card.'],
  found: ['A link shows www.kcbgroup.com but opens kcb.co.ke.login-verify.example.'],
  raised: false,
  model: 'claude-opus-5-5',
};

describe('Check for scams', () => {
  const check = async (user: Awaited<ReturnType<typeof openFirst>>['user']) => {
    await user.click(await pane().findByRole('button', { name: 'Check for scams' }));
    return within(await pane().findByRole('region', { name: 'Scam check' }));
  };

  it('says when nothing looks wrong, without calling the message safe', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    const card = await check(user);
    expect(card.getByRole('heading', { name: 'No warning signs found' })).toBeInTheDocument();
    expect(card.getByText(/^An ordinary message from Wanjiru Kamau/)).toBeInTheDocument();
    expect(card.getByText(/^Checked by Claude Opus 5\.5\./)).toHaveTextContent('AI can miss a scam and can doubt honest mail.');
    expect(card.queryByRole('list')).not.toBeInTheDocument();
    expect(card.queryByRole('button', { name: 'Move to Junk' })).not.toBeInTheDocument();
    expect(card.queryByText(/safe/i)).not.toBeInTheDocument();
    expect(api.aiCalls).toEqual([{ method: 'aiCheckMessage', messageId: 'm1' }]);

    await user.click(card.getByRole('button', { name: 'Close' }));
    expect(pane().queryByRole('region', { name: 'Scam check' })).not.toBeInTheDocument();
  });

  it('warns of phishing with what the app found, what the AI noticed and what to do', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    vi.spyOn(api, 'aiCheckMessage').mockResolvedValue(PHISH);
    const card = await check(user);
    expect(card.getByRole('heading', { name: 'This looks like phishing' })).toBeInTheDocument();
    expect(pane().getByRole('region', { name: 'Scam check' })).toHaveClass('ai-tools__card--high');
    expect(card.getByText('It asks you to sign in on a page that isn’t the bank’s.')).toBeInTheDocument();
    const list = (name: string) => within(card.getByRole('list', { name })).getAllByRole('listitem').map((li) => li.textContent);
    expect(list('What Mocky Mail found')).toEqual(PHISH.found);
    expect(list('What the AI noticed')).toEqual(PHISH.reasons);
    expect(list('What to do')).toEqual(PHISH.advice);
    expect(card.queryByText(/own checks found a warning sign/)).not.toBeInTheDocument();

    // Move to Junk takes it out of the Inbox.
    await user.click(card.getByRole('button', { name: 'Move to Junk' }));
    expect(await screen.findByText('Marked as junk')).toBeInTheDocument();
    await vi.waitFor(async () => {
      expect((await rows()).queryByRole('button', { name: /Revised quotation/ })).not.toBeInTheDocument();
    });
  });

  it('names each kind of danger, and falls back for one it doesn’t know', async () => {
    const titles: [string, string][] = [
      ['scam', 'This looks like a scam'],
      ['impersonation', 'This looks like someone pretending to be someone else'],
      ['malware', 'This may carry a harmful file'],
      ['spam', 'This looks like junk mail'],
      ['wire-fraud', 'This looks dangerous'],
      ['none', 'This looks dangerous'],
    ];
    const { user, api } = await openFirst({ ai: { enabled: true } });
    const asked = vi.spyOn(api, 'aiCheckMessage');
    for (const [kind, title] of titles) {
      asked.mockResolvedValueOnce({ ...PHISH, kind });
      const card = await check(user);
      expect(card.getByRole('heading', { name: title })).toBeInTheDocument();
      await user.click(card.getByRole('button', { name: 'Close' }));
    }
  });

  it('says when the app’s own checks raised the verdict', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    vi.spyOn(api, 'aiCheckMessage').mockResolvedValue({
      ...PHISH,
      risk: 'medium',
      kind: 'other',
      summary: 'It looks like an ordinary invoice.',
      reasons: [],
      advice: [],
      found: ['The attachment invoice.js is a program or script. Opening it can harm your computer.'],
      raised: true,
    });
    const card = await check(user);
    expect(card.getByRole('heading', { name: 'Be careful with this message' })).toBeInTheDocument();
    expect(pane().getByRole('region', { name: 'Scam check' })).toHaveClass('ai-tools__card--medium');
    expect(card.getByText(/own checks found a warning sign, so take care whatever the AI concluded/)).toBeInTheDocument();
    expect(card.getAllByRole('list')).toHaveLength(1);
    expect(card.getByRole('button', { name: 'Move to Junk' })).toBeInTheDocument();
  });

  it('shows what comes back as text, never as HTML', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    const nasty = '<img src=x onerror=alert(1)><a href="https://evil.example">click</a>';
    vi.spyOn(api, 'aiCheckMessage').mockResolvedValue({ ...PHISH, summary: nasty, reasons: [nasty], advice: [nasty], found: [nasty] });
    await check(user);
    const region = pane().getByRole('region', { name: 'Scam check' });
    expect(region.querySelector('img, a')).toBeNull();
    expect(within(region).getAllByText(nasty)).toHaveLength(4);
  });

  it('says it is checking, and drops a verdict for a message the reader left', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    const later = deferred<AiCheck>();
    vi.spyOn(api, 'aiCheckMessage').mockReturnValueOnce(later.promise);
    await user.click(await pane().findByRole('button', { name: 'Check for scams' }));
    expect(pane().getByRole('status')).toHaveTextContent('Checking for scams…');
    expect(pane().getByRole('button', { name: 'Check for scams' })).toBeDisabled();
    expect(pane().getByRole('button', { name: 'Summarize' })).toBeDisabled();

    await user.click((await rows()).getByRole('button', { name: /Lunch on Friday/ }));
    await pane().findByRole('heading', { name: /Lunch on Friday/ });
    later.resolve(PHISH);
    await Promise.resolve();
    expect(pane().queryByRole('region', { name: 'Scam check' })).not.toBeInTheDocument();
    expect(pane().getByRole('button', { name: 'Check for scams' })).toBeEnabled();
  });

  it('explains a failure, tries again, and gives way to another AI answer', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    api.failNext('aiCheckMessage', { kind: 'connect', message: 'The AI’s answer couldn’t be read. Try again.' });
    await user.click(await pane().findByRole('button', { name: 'Check for scams' }));
    const alert = within(await pane().findByRole('alert'));
    expect(alert.getByText('The AI’s answer couldn’t be read. Try again.')).toBeInTheDocument();
    await user.click(alert.getByRole('button', { name: 'Try again' }));
    expect(await pane().findByRole('region', { name: 'Scam check' })).toBeInTheDocument();
    expect(pane().queryByRole('alert')).not.toBeInTheDocument();
    expect(api.aiCalls.filter((c) => c.method === 'aiCheckMessage')).toHaveLength(1);

    await user.click(pane().getByRole('button', { name: 'Summarize' }));
    expect(await pane().findByRole('region', { name: 'Summary' })).toBeInTheDocument();
    expect(pane().queryByRole('region', { name: 'Scam check' })).not.toBeInTheDocument();
  });

  it('doesn’t offer Junk for mail already in Spam', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    vi.spyOn(api, 'aiCheckMessage').mockResolvedValue(PHISH);
    await user.click(pane().getByRole('button', { name: 'Junk' }));
    await screen.findByText('Marked as junk');
    await user.click(await accountFolders('Work').findByRole('button', { name: /^Spam/ }));
    await user.click((await rows('Spam')).getByRole('button', { name: /Revised quotation/ }));
    const card = await check(user);
    expect(card.getByRole('heading', { name: 'This looks like phishing' })).toBeInTheDocument();
    expect(card.queryByRole('button', { name: 'Move to Junk' })).not.toBeInTheDocument();
  });

  it('flags a program attached, in the mock, as the engine would', async () => {
    const { api } = await openFirst({ ai: { enabled: true } });
    expect((await api.aiCheckMessage('m1')).risk).toBe('low');
    await expect(api.aiCheckMessage('nope')).rejects.toMatchObject({ kind: 'not_found' });
  });
});

const FOUND: AiActions = {
  tasks: [
    { title: 'Pay the 30% deposit', notes: 'KES 145,000, ref Q-2291.', due: '2026-12-11' },
    { title: 'Send the signed contract', notes: '', due: null },
  ],
  events: [
    {
      title: 'Site visit',
      location: 'Westlands Square, 4th floor',
      notes: 'Bring the floor plan.',
      day: '2026-12-14',
      endDay: '2026-12-14',
      startTime: '14:00',
      endTime: '15:00',
      allDay: false,
    },
  ],
  model: 'claude-opus-5-5',
};

describe('Find tasks and dates', () => {
  const find = async (user: Awaited<ReturnType<typeof openFirst>>['user']) => {
    await user.click(await pane().findByRole('button', { name: 'Find tasks and dates' }));
    return within(await pane().findByRole('region', { name: 'Tasks and dates' }));
  };
  /** Just what `items` needs from a `within(...)` result. */
  interface Card {
    getByRole: (role: 'list', options: { name: string }) => HTMLElement;
  }
  const items = (card: Card, name: string) => within(card.getByRole('list', { name })).getAllByRole('listitem');

  it('lists what the message asks for, and adds a task linked to the message', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    vi.spyOn(api, 'aiFindActions').mockResolvedValue(FOUND);
    const card = await find(user);
    const todo = items(card, 'To do');
    expect(todo).toHaveLength(2);
    expect(todo[0]).toHaveTextContent('Pay the 30% deposit');
    expect(todo[0]).toHaveTextContent(`Due ${dayText(new Date(2026, 11, 11))}`);
    expect(todo[0]).toHaveTextContent('KES 145,000, ref Q-2291.');
    expect(todo[1]).not.toHaveTextContent('Due');
    const dates = items(card, 'Dates');
    expect(dates).toHaveLength(1);
    expect(dates[0]).toHaveTextContent('Site visit');
    expect(dates[0]).toHaveTextContent(dayText(new Date(2026, 11, 14)));
    expect(dates[0]).toHaveTextContent('Westlands Square, 4th floor');
    expect(card.getByText(/^Found by Claude Opus 5\.5\./)).toHaveTextContent('check them against the message before you add anything');

    // Nothing is added until asked.
    const before = (await api.listTasks(null, true)).length;
    await user.click(card.getByRole('button', { name: 'Add task: Pay the 30% deposit' }));
    const done = await card.findByRole('button', { name: 'Added: Pay the 30% deposit' });
    expect(done).toBeDisabled();
    expect(card.getByRole('button', { name: 'Add task: Send the signed contract' })).toBeEnabled();
    const tasks = await api.listTasks(null, true);
    expect(tasks).toHaveLength(before + 1);
    const device = (await api.listTaskLists()).find((l) => l.provider === 'device');
    expect(tasks.find((t) => t.title === 'Pay the 30% deposit')).toMatchObject({
      listId: device?.id,
      notes: 'KES 145,000, ref Q-2291.',
      due: Date.UTC(2026, 11, 11) / 1000,
      messageId: 'm1',
      completed: false,
      reminder: null,
    });

    await user.click(card.getByRole('button', { name: 'Close' }));
    expect(pane().queryByRole('region', { name: 'Tasks and dates' })).not.toBeInTheDocument();
  });

  it('opens the event editor filled in, for the reader to check and save', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    vi.spyOn(api, 'aiFindActions').mockResolvedValue(FOUND);
    const card = await find(user);
    await user.click(card.getByRole('button', { name: 'Add to calendar: Site visit' }));

    const form = within(await screen.findByRole('form', { name: 'New event' }));
    expect(form.getByRole('textbox', { name: 'Title' })).toHaveValue('Site visit');
    expect(form.getByLabelText('Starts')).toHaveValue('2026-12-14');
    expect(form.getByLabelText('Start Time')).toHaveValue('14:00');
    expect(form.getByLabelText('Ends')).toHaveValue('2026-12-14');
    expect(form.getByLabelText('End Time')).toHaveValue('15:00');
    expect(form.getByRole('textbox', { name: 'Location' })).toHaveValue('Westlands Square, 4th floor');
    expect(form.getByRole('textbox', { name: 'Notes' })).toHaveValue(
      'Bring the floor plan.\n\nFrom the email “Revised quotation for the Westlands office fit-out” from Wanjiru Kamau.',
    );
    expect(await screen.findByRole('region', { name: 'December 2026' })).toBeInTheDocument();

    // Nothing is saved until the reader saves it.
    const month = () => api.listEvents(Date.UTC(2026, 11, 1) / 1000, Date.UTC(2027, 0, 1) / 1000);
    expect((await month()).filter((e) => e.title === 'Site visit')).toHaveLength(0);
    await user.click(form.getByRole('button', { name: 'Save' }));
    await vi.waitFor(async () => {
      expect((await month()).filter((e) => e.title === 'Site visit')).toHaveLength(1);
    });
    const saved = (await month()).find((e) => e.title === 'Site visit');
    expect(saved).toMatchObject({ location: 'Westlands Square, 4th floor', allDay: false });
    expect(new Date((saved?.start ?? 0) * 1000).getHours()).toBe(14);
    expect((saved?.end ?? 0) - (saved?.start ?? 0)).toBe(3600);
  });

  it('opens a whole-day event over several days as one', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    vi.spyOn(api, 'aiFindActions').mockResolvedValue({
      ...FOUND,
      tasks: [],
      events: [
        { title: 'Trade fair', location: '', notes: '', day: '2026-12-14', endDay: '2026-12-16', startTime: null, endTime: null, allDay: true },
      ],
    });
    const card = await find(user);
    expect(card.queryByRole('list', { name: 'To do' })).not.toBeInTheDocument();
    expect(items(card, 'Dates')[0]).toHaveTextContent(
      `${dayText(new Date(2026, 11, 14))} – ${dayText(new Date(2026, 11, 16))}, all day`,
    );
    await user.click(card.getByRole('button', { name: 'Add to calendar: Trade fair' }));
    const form = within(await screen.findByRole('form', { name: 'New event' }));
    expect(form.getByRole('checkbox', { name: 'All day' })).toBeChecked();
    expect(form.getByLabelText('Starts')).toHaveValue('2026-12-14');
    expect(form.getByLabelText('Ends')).toHaveValue('2026-12-16');
    expect(form.queryByLabelText('Start Time')).not.toBeInTheDocument();
    expect(form.getByRole('textbox', { name: 'Notes' })).toHaveValue(
      'From the email “Revised quotation for the Westlands office fit-out” from Wanjiru Kamau.',
    );
  });

  it('says so when there is no calendar to add to', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    vi.spyOn(api, 'aiFindActions').mockResolvedValue(FOUND);
    vi.spyOn(api, 'listCalendars').mockResolvedValue([]);
    const card = await find(user);
    await user.click(card.getByRole('button', { name: 'Add to calendar: Site visit' }));
    expect(await screen.findByText('No calendar to add events to yet')).toBeInTheDocument();
    expect(screen.queryByRole('form', { name: 'New event' })).not.toBeInTheDocument();
    // Still reading the message.
    expect(pane().getByRole('region', { name: 'Tasks and dates' })).toBeInTheDocument();
  });

  it('says when the message asks for nothing', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    vi.spyOn(api, 'aiFindActions').mockResolvedValue({ tasks: [], events: [], model: 'claude-haiku-5-5' });
    const card = await find(user);
    expect(card.getByText('Nothing to do or to put in the calendar was found in this message.')).toBeInTheDocument();
    expect(card.queryByRole('list')).not.toBeInTheDocument();
    expect(card.getByText(/^Found by Claude Haiku 5\.5\./)).toBeInTheDocument();
  });

  it('shows what comes back as text, and leaves out dates it can’t read', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    const nasty = '<img src=x onerror=alert(1)><a href="https://evil.example">click</a>';
    const event = FOUND.events[0];
    if (!event) throw new Error('no event');
    vi.spyOn(api, 'aiFindActions').mockResolvedValue({
      tasks: [
        { title: nasty, notes: nasty, due: 'tomorrow' },
        { title: '   ', notes: 'No title', due: null },
      ],
      events: [
        { ...event, title: nasty, location: nasty, notes: nasty },
        { ...event, title: 'No day', day: 'next Monday' },
        { ...event, title: 'Odd time', startTime: '2pm' },
        { ...event, title: 'Odd end', endDay: '' },
      ],
      model: 'claude-opus-5-5',
    });
    await find(user);
    const region = pane().getByRole('region', { name: 'Tasks and dates' });
    expect(region.querySelector('img, a')).toBeNull();
    expect(within(region).getAllByText(nasty)).toHaveLength(5);
    const card = within(region);
    expect(items(card, 'To do')).toHaveLength(1);
    expect(items(card, 'To do')[0]).not.toHaveTextContent('Due');
    expect(items(card, 'Dates')).toHaveLength(1);
  });

  it('says when a task couldn’t be added, and lets the reader try again', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    vi.spyOn(api, 'aiFindActions').mockResolvedValue(FOUND);
    const card = await find(user);
    api.failNext('saveTask', { kind: 'internal', message: 'The task couldn’t be saved.' });
    await user.click(card.getByRole('button', { name: 'Add task: Send the signed contract' }));
    expect(await card.findByRole('alert')).toHaveTextContent('The task couldn’t be saved.');
    const again = card.getByRole('button', { name: 'Add task: Send the signed contract' });
    expect(again).toBeEnabled();
    await user.click(again);
    expect(await card.findByRole('button', { name: 'Added: Send the signed contract' })).toBeDisabled();
    expect(card.queryByRole('alert')).not.toBeInTheDocument();
    expect((await api.listTasks(null, true)).filter((t) => t.title === 'Send the signed contract')).toHaveLength(1);
  });

  it('says it is looking, and drops an answer for a message the reader left', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    const later = deferred<AiActions>();
    vi.spyOn(api, 'aiFindActions').mockReturnValueOnce(later.promise);
    await user.click(await pane().findByRole('button', { name: 'Find tasks and dates' }));
    expect(pane().getByRole('status')).toHaveTextContent('Looking for tasks and dates…');
    expect(pane().getByRole('button', { name: 'Find tasks and dates' })).toBeDisabled();
    expect(pane().getByRole('button', { name: 'Check for scams' })).toBeDisabled();

    await user.click((await rows()).getByRole('button', { name: /Lunch on Friday/ }));
    await pane().findByRole('heading', { name: /Lunch on Friday/ });
    later.resolve(FOUND);
    await Promise.resolve();
    expect(pane().queryByRole('region', { name: 'Tasks and dates' })).not.toBeInTheDocument();
    expect(pane().getByRole('button', { name: 'Find tasks and dates' })).toBeEnabled();
  });

  it('explains a failure and tries again', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    api.failNext('aiFindActions', { kind: 'invalid', message: 'This message has no text to look through.' });
    await user.click(await pane().findByRole('button', { name: 'Find tasks and dates' }));
    const alert = within(await pane().findByRole('alert'));
    expect(alert.getByText('This message has no text to look through.')).toBeInTheDocument();
    await user.click(alert.getByRole('button', { name: 'Try again' }));
    const card = within(await pane().findByRole('region', { name: 'Tasks and dates' }));
    // The mock finds a reply to write, due two days after the message.
    expect(items(card, 'To do')[0]).toHaveTextContent('Reply to Wanjiru Kamau');
    expect(api.aiCalls.filter((c) => c.method === 'aiFindActions')).toEqual([{ method: 'aiFindActions', messageId: 'm1' }]);
  });

  it('answers in the mock as the engine would', async () => {
    const { api } = await openFirst({ ai: { enabled: true } });
    const found = await api.aiFindActions('m1');
    expect(found.tasks).toEqual([
      { title: 'Reply to Wanjiru Kamau', notes: 'About “Revised quotation for the Westlands office fit-out”.', due: '2026-11-15' },
    ]);
    expect(found.events).toEqual([]);
    const lunch = MOCK_MESSAGES.find((m) => m.subject.startsWith('Lunch on Friday'));
    expect((await api.aiFindActions(lunch?.id ?? '')).events).toMatchObject([{ title: 'Lunch on Friday?', startTime: '13:00', allDay: false }]);
    await expect(api.aiFindActions('nope')).rejects.toMatchObject({ kind: 'not_found' });
    const off = renderApp().api;
    await expect(off.aiFindActions('m1')).rejects.toMatchObject({ kind: 'config' });
  });
});

describe('Ask about attachments', () => {
  const PDF = 'Quotation-Westlands-rev2.pdf';
  const PLAN = 'Floor-plan.png';
  const open = async (user: Awaited<ReturnType<typeof openFirst>>['user']) => {
    await user.click(await pane().findByRole('button', { name: 'Ask about attachments' }));
    return within(await pane().findByRole('form', { name: 'Ask about the attachments' }));
  };
  const answered = async () => within(await pane().findByRole('region', { name: 'About the attachments' }));
  const list = (card: { getByRole: (role: 'list', options: { name: string }) => HTMLElement }, name: string) =>
    within(card.getByRole('list', { name }))
      .getAllByRole('listitem')
      .map((li) => li.textContent);

  it('is offered only for a message with attachments', async () => {
    const { user } = await openFirst({ ai: { enabled: true } });
    expect(await pane().findByRole('button', { name: 'Ask about attachments' })).toBeInTheDocument();
    await user.click((await rows()).getByRole('button', { name: /Lunch on Friday/ }));
    await pane().findByRole('heading', { name: /Lunch on Friday/ });
    expect(await pane().findByRole('button', { name: 'Summarize' })).toBeInTheDocument();
    expect(pane().queryByRole('button', { name: 'Ask about attachments' })).not.toBeInTheDocument();
  });

  it('says what will be sent, then answers the question from the files', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    const form = await open(user);
    const box = form.getByRole('textbox', { name: 'Your question about the attachments' });
    expect(box).toHaveFocus();
    expect(box).toHaveAttribute('maxlength', '1000');
    expect(form.getByText(/^The text Mocky Mail can read in the 2 attachments, and any photos, go to Anthropic/)).toHaveTextContent(
      'The files themselves are not sent.',
    );
    expect(form.getByRole('button', { name: 'Ask' })).toBeDisabled();
    // Nothing has been sent yet.
    expect(api.aiCalls).toEqual([]);

    await user.type(box, '  How much is the total?  {Enter}');
    const card = await answered();
    expect(card.getByText('You asked: How much is the total?')).toBeInTheDocument();
    expect(card.getByText(/^You asked: How much is the total\?\s+From Quotation-Westlands/)).toHaveTextContent(
      `From ${PDF} and ${PLAN}: the answer would be here`,
    );
    expect(list(card, 'Read')).toEqual([PDF, PLAN]);
    expect(card.queryByRole('list', { name: 'Not read' })).not.toBeInTheDocument();
    expect(card.getByText(/^Written by Claude Opus 5\.5\./)).toHaveTextContent(
      'AI can misread a document: check amounts, dates and account numbers against the file itself.',
    );
    expect(pane().queryByRole('form', { name: 'Ask about the attachments' })).not.toBeInTheDocument();
    expect(api.aiCalls).toEqual([{ method: 'aiAskAttachments', messageId: 'm1', question: 'How much is the total?' }]);

    await user.click(card.getByRole('button', { name: 'Close' }));
    expect(pane().queryByRole('region', { name: 'About the attachments' })).not.toBeInTheDocument();
  });

  it('summarizes them in one click, and asks another from the answer', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    const form = await open(user);
    await user.click(form.getByRole('button', { name: 'Summarize them' }));
    const card = await answered();
    expect(card.getByText('A summary of the attachments')).toBeInTheDocument();
    expect(api.aiCalls[0]).toMatchObject({ method: 'aiAskAttachments', question: expect.stringMatching(/^Summarize what these attachments say/) as string });

    await user.click(card.getByRole('button', { name: 'Ask another' }));
    const again = within(await pane().findByRole('form', { name: 'Ask about the attachments' }));
    expect(again.getByRole('textbox')).toHaveValue('');
    expect(pane().queryByRole('region', { name: 'About the attachments' })).not.toBeInTheDocument();
    await user.click(again.getByRole('button', { name: 'Close' }));
    expect(pane().queryByRole('form', { name: 'Ask about the attachments' })).not.toBeInTheDocument();
  });

  it('says which files were read in part or not at all', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    const partial: AiFilesAnswer = {
      text: 'The total is KES 483,500.',
      model: 'claude-sonnet-5-5',
      truncated: true,
      files: [
        { name: PDF, used: true, note: 'Only the first part was read.' },
        { name: 'scan.pdf', used: false, note: 'It has no text that can be read. It may be a scan.' },
        { name: 'odd.bin', used: false, note: null },
      ],
    };
    vi.spyOn(api, 'aiAskAttachments').mockResolvedValue(partial);
    const form = await open(user);
    await user.type(form.getByRole('textbox'), 'Total?');
    await user.click(form.getByRole('button', { name: 'Ask' }));
    const card = await answered();
    expect(card.getByText('The total is KES 483,500.')).toBeInTheDocument();
    expect(card.getByText('This was cut off at the length limit.')).toBeInTheDocument();
    expect(list(card, 'Read')).toEqual([`${PDF} (Only the first part was read.)`]);
    expect(list(card, 'Not read')).toEqual(['scan.pdf: It has no text that can be read. It may be a scan.', 'odd.bin']);
    expect(card.getByText(/^Written by Claude Sonnet 5\.5\./)).toBeInTheDocument();
  });

  it('shows the answer and the file names as text, never as HTML', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    const nasty = '<img src=x onerror=alert(1)><a href="https://evil.example">click</a>';
    vi.spyOn(api, 'aiAskAttachments').mockResolvedValue({
      text: nasty,
      model: 'claude-opus-5-5',
      truncated: false,
      files: [
        { name: nasty, used: true, note: null },
        { name: 'x', used: false, note: nasty },
      ],
    });
    const form = await open(user);
    await user.type(form.getByRole('textbox'), `${nasty.replace(/[[{]/g, '')}{Enter}`);
    await answered();
    const region = pane().getByRole('region', { name: 'About the attachments' });
    expect(region.querySelector('img, a')).toBeNull();
    expect(within(region).getAllByText(nasty, { exact: false }).length).toBeGreaterThanOrEqual(3);
  });

  it('says it is reading, and drops an answer for a message the reader left', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    const later = deferred<AiFilesAnswer>();
    vi.spyOn(api, 'aiAskAttachments').mockReturnValueOnce(later.promise);
    const form = await open(user);
    await user.type(form.getByRole('textbox'), 'Total?{Enter}');
    expect(pane().getByRole('status')).toHaveTextContent('Reading the attachments…');
    expect(pane().getByRole('button', { name: 'Ask about attachments' })).toBeDisabled();
    expect(pane().queryByRole('form', { name: 'Ask about the attachments' })).not.toBeInTheDocument();

    await user.click((await rows()).getByRole('button', { name: /Invoice INV-0142 paid/ }));
    await pane().findByRole('heading', { name: /Invoice INV-0142 paid/ });
    later.resolve({ text: 'Late.', model: 'claude-opus-5-5', truncated: false, files: [] });
    await Promise.resolve();
    expect(pane().queryByRole('region', { name: 'About the attachments' })).not.toBeInTheDocument();
  });

  it('explains a failure and asks the same question again', async () => {
    const { user, api } = await openFirst({ ai: { enabled: true } });
    api.failNext('aiAskAttachments', { kind: 'too_large', message: 'That is too much for the AI to read at once.' });
    const form = await open(user);
    await user.type(form.getByRole('textbox'), 'When is it due?{Enter}');
    const alert = within(await pane().findByRole('alert'));
    expect(alert.getByText('That is too much for the AI to read at once.')).toBeInTheDocument();
    await user.click(alert.getByRole('button', { name: 'Try again' }));
    const card = await answered();
    expect(card.getByText('You asked: When is it due?')).toBeInTheDocument();
    expect(api.aiCalls).toEqual([{ method: 'aiAskAttachments', messageId: 'm1', question: 'When is it due?' }]);
  });

  it('answers in the mock as the engine would', async () => {
    const { api } = await openFirst({ ai: { enabled: true } });
    const answer = await api.aiAskAttachments('m1', 'Total?');
    expect(answer.files).toEqual([
      { name: PDF, used: true, note: null },
      { name: PLAN, used: true, note: null },
    ]);
    await expect(api.aiAskAttachments('m1', '   ')).rejects.toMatchObject({ kind: 'invalid', message: 'Type a question first.' });
    await expect(api.aiAskAttachments('m1', 'q'.repeat(1001))).rejects.toMatchObject({ kind: 'invalid' });
    const lunch = MOCK_MESSAGES.find((m) => m.subject.startsWith('Lunch on Friday'));
    await expect(api.aiAskAttachments(lunch?.id ?? '', 'Total?')).rejects.toMatchObject({
      kind: 'invalid',
      message: 'This message has no attachments.',
    });
    await expect(api.aiAskAttachments('nope', 'Total?')).rejects.toMatchObject({ kind: 'not_found' });
    const off = renderApp().api;
    await expect(off.aiAskAttachments('m1', 'Total?')).rejects.toMatchObject({ kind: 'config' });
  });
});
