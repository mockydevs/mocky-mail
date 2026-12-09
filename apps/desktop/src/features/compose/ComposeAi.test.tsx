import { screen, within } from '@testing-library/react';
import { vi } from 'vitest';

import type { AiText } from '../../api/types';
import { messageText } from '../../test/editor';
import { deferred, reader, renderApp, rows } from '../../test/renderApp';
import { preloadEditor } from './editor/loader';

beforeAll(async () => {
  await preloadEditor();
});

const composeForm = (name = 'New message') => within(screen.getByRole('form', { name }));
const dialog = () => within(screen.getByRole('dialog', { name: 'Write with AI' }));

async function newMessage(user: ReturnType<typeof renderApp>['user']) {
  await rows();
  await user.click(screen.getByRole('button', { name: 'New message' }));
  const form = composeForm();
  await form.findByLabelText('Message');
  return form;
}

async function reply(user: ReturnType<typeof renderApp>['user']) {
  await rows();
  await user.click(await within(reader()).findByRole('button', { name: 'Reply' }));
  const form = composeForm('Reply');
  await form.findByLabelText('Message');
  return form;
}

async function openDialog(user: ReturnType<typeof renderApp>['user'], form: ReturnType<typeof composeForm>) {
  await user.click(form.getByRole('button', { name: 'Insert' }));
  await user.click(await screen.findByRole('menuitem', { name: 'Write with AI…' }));
  return dialog();
}

describe('Write with AI in compose', () => {
  it('is not offered while AI is off', async () => {
    const { user } = renderApp();
    const form = await newMessage(user);
    await user.click(form.getByRole('button', { name: 'Insert' }));
    expect(screen.getByRole('menuitem', { name: 'Saved reply…' })).toBeInTheDocument();
    expect(screen.queryByRole('menuitem', { name: 'Write with AI…' })).not.toBeInTheDocument();
  });

  it('drafts a reply in the user’s voice, with no instructions needed', async () => {
    const { user, api } = renderApp({ ai: { enabled: true } });
    const form = await reply(user);
    const d = await openDialog(user, form);
    expect(d.getByText(/^Leave it empty for a suitable reply\./)).toHaveTextContent('Read it before you send.');
    await user.click(d.getByRole('button', { name: 'Write draft' }));

    const box = form.getByLabelText('Message');
    await vi.waitFor(() => {
      expect(messageText(box)).toContain('Hi Wanjiru,');
    });
    expect(messageText(box)).toContain('Thanks for your message.');
    // The quoted original is still below.
    expect(messageText(box)).toContain('> Thanks,\n> Wanjiru');
    expect(screen.queryByRole('dialog', { name: 'Write with AI' })).not.toBeInTheDocument();
    expect(form.getByRole('status')).toHaveTextContent('Claude Opus 5.5 wrote this draft. Read it before you send.');
    expect(api.aiCalls).toEqual([{ method: 'aiDraftReply', messageId: 'm1', accountId: 'work', instructions: null }]);
  });

  it('writes a new message from instructions, with Ctrl+Enter', async () => {
    const { user, api } = renderApp({ ai: { enabled: true } });
    const form = await newMessage(user);
    const d = await openDialog(user, form);
    expect(d.queryByText(/Leave it empty/)).not.toBeInTheDocument();
    expect(d.getByRole('button', { name: 'Write draft' })).toBeDisabled();
    const field = d.getByLabelText('What should it say?');
    await user.type(field, 'Tell the team{Enter}the office is closed on Friday');
    // Enter alone is a new line, not a send or a write.
    expect(api.aiCalls).toEqual([]);
    expect(screen.getByRole('dialog', { name: 'Write with AI' })).toBeInTheDocument();
    await user.keyboard('{Control>}{Enter}{/Control}');

    const box = form.getByLabelText('Message');
    await vi.waitFor(() => {
      expect(messageText(box)).toContain('the office is closed on Friday');
    });
    expect(api.aiCalls).toEqual([
      { method: 'aiDraftReply', messageId: null, accountId: 'work', instructions: 'Tell the team\nthe office is closed on Friday' },
    ]);
    // Nothing was sent.
    expect(screen.getByRole('form', { name: 'New message' })).toBeInTheDocument();
  });

  it('keeps the dialog open with the reason when writing fails', async () => {
    const { user, api } = renderApp({ ai: { enabled: true } });
    const form = await reply(user);
    api.failNext('aiDraftReply', { kind: 'connect', message: 'Anthropic is busy right now. Try again in a minute.' });
    const d = await openDialog(user, form);
    await user.type(d.getByLabelText('What should it say?'), 'say yes');
    await user.click(d.getByRole('button', { name: 'Write draft' }));
    expect(await d.findByRole('alert')).toHaveTextContent('Anthropic is busy right now.');
    expect(d.getByLabelText('What should it say?')).toHaveValue('say yes');
    await user.click(d.getByRole('button', { name: 'Write draft' }));
    await vi.waitFor(() => {
      expect(messageText(form.getByLabelText('Message'))).toContain('say yes');
    });
  });

  it('says it is writing, and can’t be closed meanwhile', async () => {
    const { user, api } = renderApp({ ai: { enabled: true } });
    const later = deferred<AiText>();
    vi.spyOn(api, 'aiDraftReply').mockReturnValue(later.promise);
    const form = await reply(user);
    const d = await openDialog(user, form);
    await user.click(d.getByRole('button', { name: 'Write draft' }));
    expect(d.getByRole('status')).toHaveTextContent('Writing…');
    expect(d.getByRole('button', { name: 'Cancel' })).toBeDisabled();
    await user.keyboard('{Escape}');
    expect(screen.getByRole('dialog', { name: 'Write with AI' })).toBeInTheDocument();
    later.resolve({ text: 'Hello', html: '<p>Hello &amp; welcome</p>', model: 'claude-sonnet-5-5', truncated: true, leftOut: 0 });
    await vi.waitFor(() => {
      expect(messageText(form.getByLabelText('Message'))).toContain('Hello & welcome');
    });
    expect(form.getByRole('status')).toHaveTextContent('Claude Sonnet 5.5 wrote this draft, cut off at the length limit.');
  });

  it('refuses instructions that are too long, and Cancel sends nothing', async () => {
    const { user, api } = renderApp({ ai: { enabled: true } });
    const form = await newMessage(user);
    const d = await openDialog(user, form);
    await user.click(d.getByLabelText('What should it say?'));
    await user.paste('x'.repeat(2001));
    expect(d.getByRole('alert')).toHaveTextContent('Keep it under 2000 characters.');
    expect(d.getByRole('button', { name: 'Write draft' })).toBeDisabled();
    await user.keyboard('{Control>}{Enter}{/Control}');
    expect(api.aiCalls).toEqual([]);
    await user.click(d.getByRole('button', { name: 'Cancel' }));
    expect(screen.queryByRole('dialog', { name: 'Write with AI' })).not.toBeInTheDocument();
    expect(api.aiCalls).toEqual([]);
  });
});
