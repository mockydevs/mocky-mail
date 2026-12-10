import { screen, within } from '@testing-library/react';
import { vi } from 'vitest';

import { renderApp, rows } from '../../test/renderApp';

const KEY = 'sk-ant-api03-a-real-looking-key-0123';

async function openAi(options: Parameters<typeof renderApp>[0] = {}) {
  const ctx = renderApp(options);
  await rows();
  await ctx.user.click(screen.getByRole('button', { name: 'Settings' }));
  const region = within(screen.getByRole('region', { name: 'Settings' }));
  const group = within(await region.findByRole('group', { name: 'AI' }));
  await group.findByLabelText('Use AI in Mocky Mail');
  return { ...ctx, group };
}

describe('Settings › AI', () => {
  it('starts off, explains what is sent, and needs a key to turn on', async () => {
    const { group } = await openAi();
    expect(group.getByText(/^Summaries, translations, reply drafts and scam checks/)).toHaveTextContent('Encrypted mail is never sent.');
    expect(group.getByText(/^Summaries, translations, reply drafts and scam checks/)).toHaveTextContent('Nothing is sent until you press an AI button.');
    const toggle = group.getByLabelText('Use AI in Mocky Mail');
    expect(toggle).not.toBeChecked();
    expect(toggle).toBeDisabled();
    expect(group.getByText('Add your API key below to turn AI on.')).toBeInTheDocument();
    expect(group.getByRole('button', { name: 'Save key' })).toBeDisabled();
    expect(group.getByRole('button', { name: 'Test key' })).toBeDisabled();
    expect(group.getByLabelText('Model')).toHaveValue('claude-opus-5-5');
    expect(group.getByText('The most capable; the best drafts.')).toBeInTheDocument();
  });

  it('refuses something that is not an Anthropic key, then saves one and turns AI on', async () => {
    const { user, api, group } = await openAi();
    const field = group.getByLabelText('Anthropic API key');
    expect(field).toHaveAttribute('type', 'password');
    await user.type(field, 'sk-proj-openai-key-000000000');
    await user.click(group.getByRole('button', { name: 'Save key' }));
    expect(await group.findByRole('alert')).toHaveTextContent('That isn’t an Anthropic API key.');
    expect((await api.getAiSettings()).hasKey).toBe(false);

    await user.clear(field);
    await user.type(field, `${KEY}{Enter}`);
    expect(await group.findByRole('status')).toHaveTextContent('Key saved in your system keychain. AI is on.');
    expect(group.queryByRole('alert')).not.toBeInTheDocument();
    expect(group.getByLabelText('Use AI in Mocky Mail')).toBeChecked();
    expect(group.getByText('Your key is saved in your system keychain.')).toBeInTheDocument();
    // The key is never shown again.
    expect(group.queryByLabelText('Anthropic API key')).not.toBeInTheDocument();
    expect(screen.queryByDisplayValue(KEY)).not.toBeInTheDocument();
    expect(await api.getAiSettings()).toMatchObject({ enabled: true, hasKey: true, model: 'claude-opus-5-5' });
  });

  it('tests a key without saving it', async () => {
    const { user, api, group } = await openAi();
    const test = vi.spyOn(api, 'testAiKey');
    await user.type(group.getByLabelText('Anthropic API key'), 'sk-ant-bad-key-000000000000');
    await user.click(group.getByRole('button', { name: 'Test key' }));
    expect(await group.findByRole('alert')).toHaveTextContent('Anthropic didn’t accept your API key.');

    await user.clear(group.getByLabelText('Anthropic API key'));
    await user.type(group.getByLabelText('Anthropic API key'), KEY);
    await user.click(group.getByRole('button', { name: 'Test key' }));
    expect(await group.findByRole('status')).toHaveTextContent('The key works: Claude Opus 5.5 is ready.');
    expect(test).toHaveBeenLastCalledWith(KEY, 'claude-opus-5-5');
    expect((await api.getAiSettings()).hasKey).toBe(false);
    // Still typed, ready to save.
    expect(group.getByLabelText('Anthropic API key')).toHaveValue(KEY);
  });

  it('picks the model, and turns AI off and on again', async () => {
    const { user, api, group } = await openAi({ ai: { enabled: true } });
    await user.selectOptions(group.getByLabelText('Model'), 'claude-haiku-5-5');
    expect(await group.findByRole('status')).toHaveTextContent('Claude Haiku 5.5 will write from now on.');
    expect(group.getByText('The fastest and cheapest; fine for summaries and translations.')).toBeInTheDocument();
    expect((await api.getAiSettings()).model).toBe('claude-haiku-5-5');

    await user.click(group.getByLabelText('Use AI in Mocky Mail'));
    await vi.waitFor(() => {
      expect(group.getByRole('status')).toHaveTextContent('AI is off.');
    });
    expect(group.getByLabelText('Use AI in Mocky Mail')).not.toBeChecked();
    expect(await api.getAiSettings()).toMatchObject({ enabled: false, hasKey: true, model: 'claude-haiku-5-5' });
    await user.click(group.getByLabelText('Use AI in Mocky Mail'));
    await vi.waitFor(() => {
      expect(group.getByRole('status')).toHaveTextContent('AI is on.');
    });
    // The stored key is tested when nothing is typed.
    const test = vi.spyOn(api, 'testAiKey');
    await user.click(group.getByRole('button', { name: 'Test key' }));
    expect(await group.findByText('The key works: Claude Haiku 5.5 is ready.')).toBeInTheDocument();
    expect(test).toHaveBeenCalledWith(null, 'claude-haiku-5-5');
  });

  it('replaces the key, or removes it after asking', async () => {
    const { user, api, group } = await openAi({ ai: { enabled: true } });
    await user.click(group.getByRole('button', { name: 'Replace key' }));
    await user.type(group.getByLabelText('Anthropic API key'), 'typo');
    await user.click(group.getByRole('button', { name: 'Cancel' }));
    expect(group.queryByLabelText('Anthropic API key')).not.toBeInTheDocument();
    expect(group.queryByRole('alert')).not.toBeInTheDocument();

    await user.click(group.getByRole('button', { name: 'Replace key' }));
    expect(group.getByLabelText('Anthropic API key')).toHaveValue('');
    await user.type(group.getByLabelText('Anthropic API key'), KEY);
    await user.click(group.getByRole('button', { name: 'Save key' }));
    expect(await group.findByRole('status')).toHaveTextContent('Key saved');

    await user.click(group.getByRole('button', { name: 'Remove key' }));
    const confirm = within(screen.getByRole('dialog', { name: 'Remove your API key?' }));
    await user.click(confirm.getByRole('button', { name: 'Cancel' }));
    expect((await api.getAiSettings()).hasKey).toBe(true);

    await user.click(group.getByRole('button', { name: 'Remove key' }));
    await user.click(within(screen.getByRole('dialog', { name: 'Remove your API key?' })).getByRole('button', { name: 'Remove key' }));
    expect(await group.findByText('Key removed. AI is off.')).toBeInTheDocument();
    expect(await api.getAiSettings()).toMatchObject({ enabled: false, hasKey: false });
    expect(group.getByLabelText('Use AI in Mocky Mail')).toBeDisabled();
    expect(group.getByLabelText('Anthropic API key')).toBeInTheDocument();
  });

  it('shows why a save failed and keeps what was typed', async () => {
    const { user, api, group } = await openAi();
    api.failNext('saveAiSettings', { kind: 'keyring', message: 'The system keychain is locked.' });
    await user.type(group.getByLabelText('Anthropic API key'), KEY);
    await user.click(group.getByRole('button', { name: 'Save key' }));
    expect(await group.findByRole('alert')).toHaveTextContent('The system keychain is locked.');
    expect(group.getByLabelText('Anthropic API key')).toHaveValue(KEY);
    expect(group.getByRole('button', { name: 'Save key' })).toBeEnabled();
  });

  it('opens the Claude Console to make a key', async () => {
    const { user, api, group } = await openAi();
    await user.click(group.getByRole('button', { name: 'Make a key in the Claude Console' }));
    expect(api.opened).toEqual(['https://console.anthropic.com/settings/keys']);
  });
});
