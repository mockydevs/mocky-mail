import { screen, within } from '@testing-library/react';
import { vi } from 'vitest';

import { MOCK_ACCOUNTS } from '../api/mock/mockData';
import { accountFolders, renderApp, rows } from '../test/renderApp';

const bar = () => within(screen.getByRole('navigation', { name: 'Mocky Mail' }));

describe('the bar that switches between mail, calendar, contacts, tasks and settings', () => {
  it('opens each part and marks the one on screen', async () => {
    const { user } = renderApp();
    await rows();
    expect(bar().getByRole('button', { name: 'Mail' })).toHaveAttribute('aria-current', 'page');

    await user.click(bar().getByRole('button', { name: 'Settings' }));
    expect(screen.getByRole('region', { name: 'Settings' })).toBeInTheDocument();
    expect(bar().getByRole('button', { name: 'Settings' })).toHaveAttribute('aria-current', 'page');
    expect(bar().getByRole('button', { name: 'Mail' })).not.toHaveAttribute('aria-current');
    // Settings has its own list of sections where the folders were.
    expect(screen.queryByRole('navigation', { name: 'Mailboxes' })).not.toBeInTheDocument();
    expect(screen.getByRole('navigation', { name: 'Settings sections' })).toBeInTheDocument();

    // The folders belong to the mail: the other parts have the room to themselves.
    for (const part of ['Calendar', 'Contacts', 'Tasks']) {
      await user.click(bar().getByRole('button', { name: part }));
      expect(bar().getByRole('button', { name: part })).toHaveAttribute('aria-current', 'page');
      expect(screen.queryByRole('navigation', { name: 'Mailboxes' })).not.toBeInTheDocument();
    }

    await user.click(bar().getByRole('button', { name: 'Mail' }));
    expect(screen.queryByRole('region', { name: 'Settings' })).not.toBeInTheDocument();
    expect(screen.getByRole('navigation', { name: 'Mailboxes' })).toBeInTheDocument();
    expect(await rows()).toBeDefined();

    // Writing a message is still mail, with the folders beside it.
    await user.click(screen.getByRole('button', { name: 'New message' }));
    expect(bar().getByRole('button', { name: 'Mail' })).toHaveAttribute('aria-current', 'page');
    expect(screen.getByRole('navigation', { name: 'Mailboxes' })).toBeInTheDocument();
  });

  it('is a row of tabs on a phone, out of the way while a message is open', async () => {
    vi.stubGlobal(
      'matchMedia',
      vi.fn((query: string) => ({
        matches: query.startsWith('(max-width'),
        media: query,
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      })),
    );
    try {
      const { user } = renderApp({ phone: true });
      const list = await rows();
      expect(screen.getByRole('navigation', { name: 'Mocky Mail' })).toHaveClass('app-rail--tabs');
      expect(bar().getAllByRole('button').map((b) => b.textContent)).toEqual([
        'Mail',
        'Calendar',
        'Contacts',
        'Tasks',
        'Settings',
      ]);
      // The slide-out menu is for folders and accounts only.
      await user.click(screen.getByRole('button', { name: 'Folders and accounts' }));
      const menu = within(screen.getByRole('navigation', { name: 'Mailboxes' }));
      expect(menu.queryByRole('button', { name: 'Settings' })).not.toBeInTheDocument();
      await user.click(screen.getByRole('button', { name: 'Close menu' }));

      await user.click(list.getByRole('button', { name: /Wanjiru Kamau/ }));
      await vi.waitFor(() => {
        expect(screen.queryByRole('navigation', { name: 'Mocky Mail' })).not.toBeInTheDocument();
      });
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe('the folder list with one account', () => {
  it('shows that account’s folders once, with the Outbox among them', async () => {
    const [work] = MOCK_ACCOUNTS;
    if (!work) throw new Error('mock account missing');
    const { user } = renderApp({ accounts: [work] });
    await rows();
    expect(screen.queryByRole('list', { name: 'All accounts' })).not.toBeInTheDocument();
    const folders = accountFolders('Work');
    // The inbox on screen is this account's: it is the one marked.
    expect(await folders.findByRole('button', { name: /^Inbox/ })).toHaveAttribute('aria-current', 'page');
    expect(folders.getAllByRole('button', { name: /^Inbox/ })).toHaveLength(1);

    await user.click(folders.getByRole('button', { name: /^Outbox/ }));
    expect(folders.getByRole('button', { name: /^Outbox/ })).toHaveAttribute('aria-current', 'page');
    expect(folders.getByRole('button', { name: /^Inbox/ })).not.toHaveAttribute('aria-current');
  });

  it('keeps "All accounts" above the accounts when there are several', async () => {
    renderApp();
    await rows();
    const all = within(screen.getByRole('list', { name: 'All accounts' }));
    expect(all.getByRole('button', { name: /^Inbox/ })).toBeInTheDocument();
    expect(all.getByRole('button', { name: /^Outbox/ })).toBeInTheDocument();
  });
});
