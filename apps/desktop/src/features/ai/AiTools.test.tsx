import { screen, within } from '@testing-library/react';
import { vi } from 'vitest';

import type { AiText } from '../../api/types';
import { MOCK_MESSAGES } from '../../api/mock/mockData';
import { MOCK_SECURITY_MESSAGES } from '../../api/mock/mockSecurity';
import { deferred, reader, renderApp, rows, unified } from '../../test/renderApp';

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
    await user.click(unified().getByRole('button', { name: /^Inbox/ }));
    expect(await pane().findByRole('toolbar', { name: 'AI' })).toBeInTheDocument();
  });
});
