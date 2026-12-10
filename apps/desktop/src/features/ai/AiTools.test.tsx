import { screen, within } from '@testing-library/react';
import { vi } from 'vitest';

import type { AiCheck, AiText } from '../../api/types';
import { MOCK_MESSAGES } from '../../api/mock/mockData';
import { MOCK_SECURITY_MESSAGES } from '../../api/mock/mockSecurity';
import { accountFolders, deferred, reader, renderApp, rows, unified } from '../../test/renderApp';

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
