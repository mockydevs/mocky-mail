import { fireEvent, screen, within } from '@testing-library/react';
import { vi } from 'vitest';

import { MOCK_NOW } from '../../api/mock/mockData';
import { reader, renderApp, rows, unified } from '../../test/renderApp';
import { preloadEditor } from './editor/loader';

beforeAll(async () => {
  await preloadEditor();
});

const composeForm = (name = 'New message') => within(screen.getByRole('form', { name }));
/** `days` after MOCK_NOW's day, at `hour`:00 local time, in Unix seconds. */
function localAt(days: number, hour: number, from = MOCK_NOW): number {
  const now = new Date(from * 1000);
  return new Date(now.getFullYear(), now.getMonth(), now.getDate() + days, hour).getTime() / 1000;
}
const pad = (n: number) => String(n).padStart(2, '0');
const dateValue = (seconds: number) => {
  const d = new Date(seconds * 1000);
  return `${String(d.getFullYear())}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
};

async function startMessage(user: ReturnType<typeof renderApp>['user']) {
  await rows();
  await user.click(screen.getByRole('button', { name: 'New message' }));
  const form = composeForm();
  await user.type(form.getByLabelText('To'), 'peter@client.example');
  await user.type(form.getByLabelText('Subject'), 'Plan for the week');
  return form;
}

describe('send later', () => {
  it('schedules a message from the Send later menu and says when it goes', async () => {
    const { user, api } = renderApp();
    const send = vi.spyOn(api, 'sendMessage');
    const form = await startMessage(user);
    await user.click(form.getByRole('button', { name: 'Send later' }));
    const menu = within(screen.getByRole('group', { name: 'Send later' }));
    expect(menu.getByRole('menuitem', { name: /^Tomorrow morning/ })).toHaveTextContent('tomorrow at 08:00');
    expect(menu.getByRole('menuitem', { name: /^Monday morning/ })).toHaveTextContent('Mon 16 Nov at 08:00');
    await user.click(menu.getByRole('menuitem', { name: /^Tomorrow morning/ }));

    const at = localAt(1, 8);
    expect(send).toHaveBeenCalledWith(expect.objectContaining({ subject: 'Plan for the week', sendAt: at }));
    expect(await screen.findByText('It sends tomorrow at 08:00. Change or cancel it in the Outbox.')).toBeInTheDocument();
    const entries = await api.listOutbox();
    expect(entries[entries.length - 1]).toMatchObject({
      scheduledFor: at,
      status: { state: 'queued', next_attempt_at: at, maybe_sent: false },
    });

    // The Outbox shows it as scheduled, with the time.
    await user.click(await unified().findByRole('button', { name: 'Outbox 4 waiting' }));
    const outbox = await rows('Outbox');
    await user.click(outbox.getByRole('button', { name: /Plan for the week/ }));
    const banner = within(within(reader()).getByRole('status', { name: 'Delivery status' }));
    expect(banner.getByText('Scheduled to send tomorrow at 08:00')).toBeInTheDocument();
    expect(banner.getByRole('button', { name: 'Send now' })).toBeInTheDocument();
    expect(banner.getByRole('button', { name: 'Cancel sending' })).toBeInTheDocument();
  });

  it('undo brings the message back with its time still set', async () => {
    const { user } = renderApp();
    const form = await startMessage(user);
    await user.click(form.getByRole('button', { name: 'Send later' }));
    await user.click(screen.getByRole('menuitem', { name: /^Monday morning/ }));
    await screen.findByText(/^It sends Mon 16 Nov at 08:00/);
    await user.click(screen.getByRole('button', { name: 'Undo' }));
    const back = composeForm();
    expect(await back.findByText('Sends Mon 16 Nov at 08:00.')).toBeInTheDocument();
    expect(back.getByRole('button', { name: 'Schedule' })).toBeInTheDocument();
  });

  it('picks a date and time by hand, and refuses times in the past or over a year ahead', async () => {
    const { user, api } = renderApp();
    const send = vi.spyOn(api, 'sendMessage');
    const form = await startMessage(user);
    await user.click(form.getByRole('button', { name: 'Send later' }));
    await user.click(screen.getByRole('menuitem', { name: 'Pick a date and time…' }));
    const dialog = within(screen.getByRole('dialog', { name: 'Send later' }));
    const date = dialog.getByLabelText('Date');
    const time = dialog.getByLabelText('Time');
    // Starts at tomorrow morning.
    expect(date).toHaveValue(dateValue(localAt(1, 8)));
    expect(time).toHaveValue('08:00');

    fireEvent.change(date, { target: { value: dateValue(localAt(-1, 8)) } });
    await user.click(dialog.getByRole('button', { name: 'Schedule send' }));
    expect(dialog.getByRole('alert')).toHaveTextContent('Pick a time in the future.');
    fireEvent.change(date, { target: { value: dateValue(localAt(400, 8)) } });
    expect(dialog.getByRole('alert')).toHaveTextContent('Messages can be scheduled up to a year ahead.');
    fireEvent.change(date, { target: { value: '' } });
    expect(dialog.getByRole('alert')).toHaveTextContent('Pick a date and a time.');
    expect(send).not.toHaveBeenCalled();

    fireEvent.change(date, { target: { value: dateValue(localAt(3, 0)) } });
    fireEvent.change(time, { target: { value: '14:30' } });
    expect(dialog.getByText(/^Sends Mon 16 Nov at 14:30\.$/)).toBeInTheDocument();
    await user.click(dialog.getByRole('button', { name: 'Schedule send' }));
    expect(send).toHaveBeenCalledWith(expect.objectContaining({ sendAt: localAt(3, 14) + 30 * 60 }));
    expect(screen.queryByRole('dialog', { name: 'Send later' })).not.toBeInTheDocument();
  });

  it('cancelling the dialog sends nothing and keeps the message open', async () => {
    const { user, api } = renderApp();
    const send = vi.spyOn(api, 'sendMessage');
    const form = await startMessage(user);
    await user.click(form.getByRole('button', { name: 'Send later' }));
    await user.click(screen.getByRole('menuitem', { name: 'Pick a date and time…' }));
    await user.click(within(screen.getByRole('dialog', { name: 'Send later' })).getByRole('button', { name: 'Cancel' }));
    expect(send).not.toHaveBeenCalled();
    expect(composeForm().getByRole('button', { name: 'Send' })).toBeInTheDocument();
  });

  it('Enter in the dialog schedules rather than sending now, and Escape closes only the dialog', async () => {
    const { user, api } = renderApp();
    const send = vi.spyOn(api, 'sendMessage');
    const form = await startMessage(user);
    await user.click(form.getByRole('button', { name: 'Send later' }));
    await user.click(screen.getByRole('menuitem', { name: 'Pick a date and time…' }));
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('dialog', { name: 'Send later' })).not.toBeInTheDocument();
    expect(screen.queryByRole('dialog', { name: 'Discard this message?' })).not.toBeInTheDocument();
    expect(composeForm().getByLabelText('Subject')).toHaveValue('Plan for the week');

    await user.click(composeForm().getByRole('button', { name: 'Send later' }));
    await user.click(screen.getByRole('menuitem', { name: 'Pick a date and time…' }));
    await user.click(within(screen.getByRole('dialog', { name: 'Send later' })).getByLabelText('Time'));
    await user.keyboard('{Enter}');
    expect(send).toHaveBeenCalledTimes(1);
    expect(send).toHaveBeenCalledWith(expect.objectContaining({ sendAt: localAt(1, 8) }));
  });

  it('a scheduled message edited from the Outbox can be sent now instead', async () => {
    let clock = MOCK_NOW;
    const { user, api } = renderApp({ now: () => clock });
    await rows();
    const at = clock + 3600;
    await api.sendMessage({
      accountId: 'work', to: 'ann@client.example', cc: '', bcc: '', subject: 'Reminder', bodyText: 'See you',
      inReplyTo: null, references: [], attachments: [], replyToMessageId: null, draftMessageId: null, sendAt: at,
    });
    // Two hours on, the time has passed while the app was closed (say).
    clock += 7200;
    await user.click(await unified().findByRole('button', { name: 'Outbox 4 waiting' }));
    await user.click((await rows('Outbox')).getByRole('button', { name: /Reminder/ }));
    const banner = within(within(reader()).getByRole('status', { name: 'Delivery status' }));
    await user.click(banner.getByRole('button', { name: 'Edit message' }));
    const form = composeForm('Edit message');
    expect(form.getByText(/that time has passed\.$/)).toBeInTheDocument();

    // Scheduling for a time long past is refused, and the message stays open.
    await user.click(form.getByRole('button', { name: 'Schedule' }));
    expect(await form.findByRole('alert')).toHaveTextContent('That time has already passed. Pick a later time, or send it now.');

    const send = vi.spyOn(api, 'sendMessage');
    await user.click(form.getByRole('button', { name: 'Send now instead' }));
    await user.click(form.getByRole('button', { name: 'Send' }));
    expect(send).toHaveBeenCalledWith(expect.objectContaining({ subject: 'Reminder', sendAt: null }));
    expect(await screen.findByText('You have 5 seconds to undo.')).toBeInTheDocument();
  });

  it('the backend refuses a time more than a year ahead', async () => {
    const { api } = renderApp();
    await rows();
    const draft = {
      accountId: 'work', to: 'ann@client.example', cc: '', bcc: '', subject: 'x', bodyText: '',
      inReplyTo: null, references: [], attachments: [], replyToMessageId: null, draftMessageId: null,
    };
    await expect(api.sendMessage({ ...draft, sendAt: MOCK_NOW + 400 * 86_400 })).rejects.toMatchObject({ kind: 'invalid' });
    await expect(api.checkDraft({ ...draft, sendAt: MOCK_NOW - 3600 })).rejects.toMatchObject({ kind: 'invalid' });
    // Just past (within five minutes) still goes, at once.
    const late = await api.sendMessage({ ...draft, sendAt: MOCK_NOW - 60 });
    expect(late.scheduledFor).toBeNull();
  });
});
