import { screen, within } from '@testing-library/react';
import { vi } from 'vitest';

import { renderApp, rows } from '../../test/renderApp';

async function openSavedReplies(options: Parameters<typeof renderApp>[0] = {}) {
  const ctx = renderApp(options);
  await rows();
  await ctx.user.click(screen.getByRole('button', { name: 'Settings' }));
  const region = within(screen.getByRole('region', { name: 'Settings' }));
  const group = within(region.getByRole('group', { name: 'Saved replies' }));
  return { ...ctx, group };
}

describe('saved replies in Settings', () => {
  it('lists them by name and explains the placeholders', async () => {
    const { group } = await openSavedReplies();
    const items = await group.findAllByRole('region', { name: /^Saved reply: / });
    expect(items.map((i) => i.getAttribute('aria-label'))).toEqual(['Saved reply: Office directions', 'Saved reply: Received, thank you']);
    expect(group.getByText(/^Words you send again and again/)).toHaveTextContent('{first_name|there} says “there”');
    const [firstItem] = items;
    if (!firstItem) throw new Error('no saved replies listed');
    const first = within(firstItem);
    expect(first.getByLabelText(/^Subject/)).toHaveValue('Directions to our office');
    expect(first.getByRole('textbox', { name: 'Words' })).toHaveTextContent('Parking is in the basement.');
    // Nothing changed yet: nothing to save.
    expect(first.getByRole('button', { name: 'Save' })).toBeDisabled();
  });

  it('adds one, refusing an empty or duplicate one first', async () => {
    const { user, api, group } = await openSavedReplies({ savedReplies: [] });
    expect(await group.findByText('No saved replies yet.')).toBeInTheDocument();
    await user.click(group.getByRole('button', { name: 'New saved reply' }));
    const item = within(group.getByRole('region', { name: 'New saved reply' }));
    await user.type(item.getByLabelText('Name'), 'Bank details');
    await user.click(item.getByRole('button', { name: 'Add saved reply' }));
    expect(await group.findByRole('alert')).toHaveTextContent('Write the words to save first.');

    const words = item.getByRole('textbox', { name: 'Words' });
    words.innerHTML = '<p>Paybill 123456, account {email}</p>';
    await user.click(item.getByRole('button', { name: 'Add saved reply' }));
    expect(await group.findByRole('region', { name: 'Saved reply: Bank details' })).toBeInTheDocument();
    expect(group.queryByRole('region', { name: 'New saved reply' })).not.toBeInTheDocument();
    expect(group.getByRole('status')).toHaveTextContent('Saved reply added.');
    expect((await api.listSavedReplies())[0]).toMatchObject({ name: 'Bank details', subject: null, text: 'Paybill 123456, account {email}' });

    await user.click(group.getByRole('button', { name: 'New saved reply' }));
    const second = within(group.getByRole('region', { name: 'New saved reply' }));
    await user.type(second.getByLabelText('Name'), 'bank DETAILS');
    second.getByRole('textbox', { name: 'Words' }).innerHTML = '<p>x</p>';
    await user.click(second.getByRole('button', { name: 'Add saved reply' }));
    expect(await group.findByRole('alert')).toHaveTextContent('There is already a saved reply called Bank details.');
    await user.click(second.getByRole('button', { name: 'Cancel' }));
    expect(group.queryByRole('region', { name: 'New saved reply' })).not.toBeInTheDocument();
  });

  it('changes and deletes one, asking first', async () => {
    const { user, api, group } = await openSavedReplies();
    const save = vi.spyOn(api, 'saveSavedReply');
    const item = within(await group.findByRole('region', { name: 'Saved reply: Received, thank you' }));
    await user.clear(item.getByLabelText('Name'));
    await user.type(item.getByLabelText('Name'), 'Got it');
    await user.type(item.getByLabelText(/^Subject/), 'Received');
    await user.click(item.getByRole('button', { name: 'Save' }));
    expect(save).toHaveBeenCalledWith('r-received', 'Got it', expect.stringContaining('Received with thanks'), 'Received');
    const renamed = within(await group.findByRole('region', { name: 'Saved reply: Got it' }));

    await user.click(renamed.getByRole('button', { name: 'Delete' }));
    const confirm = within(screen.getByRole('dialog', { name: 'Delete “Got it”?' }));
    await user.click(confirm.getByRole('button', { name: 'Cancel' }));
    expect(group.getByRole('region', { name: 'Saved reply: Got it' })).toBeInTheDocument();
    await user.click(renamed.getByRole('button', { name: 'Delete' }));
    await user.click(within(screen.getByRole('dialog', { name: 'Delete “Got it”?' })).getByRole('button', { name: 'Delete' }));
    expect(await group.findByText('Saved reply deleted.')).toBeInTheDocument();
    expect(group.queryByRole('region', { name: 'Saved reply: Got it' })).not.toBeInTheDocument();
    expect((await api.listSavedReplies()).map((r) => r.name)).toEqual(['Office directions']);
  });

  it('shows a backend refusal and keeps the edit', async () => {
    const { user, api, group } = await openSavedReplies();
    const item = within(await group.findByRole('region', { name: 'Saved reply: Office directions' }));
    await user.type(item.getByLabelText('Name'), ' (old)');
    api.failNext('saveSavedReply', { kind: 'storage', message: 'Could not write the settings.' });
    await user.click(item.getByRole('button', { name: 'Save' }));
    expect(await group.findByRole('alert')).toHaveTextContent('Could not write the settings.');
    expect(item.getByLabelText('Name')).toHaveValue('Office directions (old)');
    expect(item.getByRole('button', { name: 'Save' })).toBeEnabled();
  });

  it('opens from the command palette', async () => {
    // The palette lists dated things too: the sample mail's day.
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(new Date('2026-11-13T09:00:00Z'));
    try {
      const { user } = renderApp();
      await rows();
      await user.keyboard('{Control>}k{/Control}');
      const palette = within(screen.getByRole('dialog', { name: 'Command palette' }));
      await user.type(palette.getByRole('combobox', { name: 'Find a command' }), 'saved replies');
      await user.click(palette.getByRole('option', { name: /Saved replies settings/ }));
      const region = within(await screen.findByRole('region', { name: 'Settings' }));
      expect(region.getByRole('group', { name: 'Saved replies' })).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });
});
