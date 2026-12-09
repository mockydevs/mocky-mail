import { screen, within } from '@testing-library/react';
import { vi } from 'vitest';

import { editorOf, messageHtml, messageText } from '../../test/editor';
import { reader, renderApp, rows } from '../../test/renderApp';
import { preloadEditor } from './editor/loader';

beforeAll(async () => {
  await preloadEditor();
});

const composeForm = (name = 'New message') => within(screen.getByRole('form', { name }));
const picker = () => within(screen.getByRole('dialog', { name: 'Insert a saved reply' }));

async function newMessage(user: ReturnType<typeof renderApp>['user'], to = 'Peter Mwangi <peter@client.example>') {
  await rows();
  await user.click(screen.getByRole('button', { name: 'New message' }));
  const form = composeForm();
  if (to) await user.type(form.getByLabelText('To'), to);
  await form.findByLabelText('Message');
  return form;
}

async function openPicker(user: ReturnType<typeof renderApp>['user'], form: ReturnType<typeof composeForm>) {
  await user.click(form.getByRole('button', { name: 'Insert' }));
  await user.click(screen.getByRole('menuitem', { name: 'Saved reply…' }));
  return picker();
}

describe('saved replies in compose', () => {
  it('finds a saved reply, fills in the names and the empty subject', async () => {
    const { user, api } = renderApp();
    const render = vi.spyOn(api, 'renderSavedReply');
    const form = await newMessage(user);
    const dialog = await openPicker(user, form);
    expect(await dialog.findByRole('button', { name: /^Office directions/ })).toBeInTheDocument();
    expect(dialog.getByRole('button', { name: /^Received, thank you/ })).toBeInTheDocument();

    await user.type(dialog.getByLabelText('Find'), 'parking');
    expect(dialog.queryByRole('button', { name: /^Received/ })).not.toBeInTheDocument();
    await user.click(dialog.getByRole('button', { name: /^Office directions/ }));

    expect(render).toHaveBeenCalledWith('r-directions', {
      accountId: 'work',
      to: 'Peter Mwangi <peter@client.example>',
      messageId: null,
    });
    const box = form.getByLabelText('Message');
    await vi.waitFor(() => {
      expect(messageText(box)).toContain('Hi Peter,');
    });
    expect(messageText(box)).toContain('Parking is in the basement.');
    expect(messageText(box)).toContain('Work');
    expect(form.getByLabelText('Subject')).toHaveValue('Directions to our office');
    expect(screen.queryByRole('dialog', { name: 'Insert a saved reply' })).not.toBeInTheDocument();
  });

  it('keeps a subject already written, and says "there" for someone without a name', async () => {
    const { user } = renderApp();
    const form = await newMessage(user, 'info@client.example');
    await user.type(form.getByLabelText('Subject'), 'Visit on Monday');
    const dialog = await openPicker(user, form);
    await user.click(await dialog.findByRole('button', { name: /^Office directions/ }));
    const box = form.getByLabelText('Message');
    await vi.waitFor(() => {
      expect(messageText(box)).toContain('Hi there,');
    });
    expect(form.getByLabelText('Subject')).toHaveValue('Visit on Monday');
  });

  it('Enter takes the first match; no match says so; Cancel inserts nothing', async () => {
    const { user, api } = renderApp();
    const render = vi.spyOn(api, 'renderSavedReply');
    const form = await newMessage(user);
    let dialog = await openPicker(user, form);
    await dialog.findByRole('button', { name: /^Office directions/ });
    await user.type(dialog.getByLabelText('Find'), 'nothing like this');
    expect(dialog.getByText('No saved reply has those words.')).toBeInTheDocument();
    await user.keyboard('{Enter}');
    expect(render).not.toHaveBeenCalled();
    await user.click(dialog.getByRole('button', { name: 'Cancel' }));
    expect(screen.queryByRole('dialog', { name: 'Insert a saved reply' })).not.toBeInTheDocument();

    dialog = await openPicker(user, form);
    await dialog.findByRole('button', { name: /^Office directions/ });
    await user.type(dialog.getByLabelText('Find'), 'received');
    await user.keyboard('{Enter}');
    expect(render).toHaveBeenCalledWith('r-received', expect.anything());
    // Enter did not send the message.
    expect(form.getByRole('button', { name: 'Send' })).toBeInTheDocument();
  });

  it('explains how to make one when there are none', async () => {
    const { user } = renderApp({ savedReplies: [] });
    const form = await newMessage(user);
    const dialog = await openPicker(user, form);
    expect(await dialog.findByText('No saved replies yet')).toBeInTheDocument();
    expect(dialog.queryByLabelText('Find')).not.toBeInTheDocument();
  });

  it('reports a saved reply deleted meanwhile', async () => {
    const { user, api } = renderApp();
    const form = await newMessage(user);
    const dialog = await openPicker(user, form);
    await dialog.findByRole('button', { name: /^Office directions/ });
    api.failNext('renderSavedReply', { kind: 'not_found', message: 'That saved reply no longer exists.' });
    await user.click(dialog.getByRole('button', { name: /^Office directions/ }));
    expect(await form.findByRole('alert')).toHaveTextContent('That saved reply no longer exists.');
  });

  it('a reply fills in the person being answered', async () => {
    const { user, api } = renderApp();
    await rows();
    const render = vi.spyOn(api, 'renderSavedReply');
    await user.click(await within(reader()).findByRole('button', { name: 'Reply' }));
    const form = composeForm('Reply');
    await form.findByLabelText('Message');
    const dialog = await openPicker(user, form);
    await user.click(await dialog.findByRole('button', { name: /^Received, thank you/ }));
    expect(render).toHaveBeenCalledWith(
      'r-received',
      expect.objectContaining({ messageId: expect.any(String) as string, to: expect.stringContaining('wanjiru@fitout.example') as string }),
    );
    const box = form.getByLabelText('Message');
    await vi.waitFor(() => {
      expect(messageText(box)).toContain('Hi Wanjiru,');
    });
    // Above the quoted original, where the cursor is.
    const text = messageText(box);
    expect(text.indexOf('Hi Wanjiru,')).toBeLessThan(text.indexOf('> Thanks,'));
  });

  it('saves what was written as a saved reply, without the signature or the quote', async () => {
    const { user, api } = renderApp({ signatures: { work: { html: '<p>Don</p>', text: 'Don' } } });
    const save = vi.spyOn(api, 'saveSavedReply');
    const form = await newMessage(user);
    await user.type(form.getByLabelText('Subject'), 'Price list');
    const box = form.getByLabelText('Message');
    editorOf(box).chain().focus('start').insertContent('<p>Our prices start at KES 5,000.</p>').run();
    expect(messageHtml(box)).toContain('data-mocky-signature');

    await user.click(form.getByRole('button', { name: 'Insert' }));
    await user.click(screen.getByRole('menuitem', { name: 'Save as a saved reply…' }));
    const dialog = within(screen.getByRole('dialog', { name: 'Save as a saved reply' }));
    expect(dialog.getByLabelText('Name')).toHaveValue('Price list');
    expect(dialog.getByRole('checkbox', { name: /Save the subject too/ })).toBeChecked();
    await user.click(dialog.getByRole('button', { name: 'Save' }));

    expect(save).toHaveBeenCalledWith(null, 'Price list', expect.stringContaining('KES 5,000'), 'Price list');
    const html = save.mock.calls[0]?.[2] ?? '';
    expect(html).not.toContain('Don');
    expect(html).not.toContain('data-mocky-signature');
    expect(await form.findByText(/Saved as “Price list”/)).toBeInTheDocument();
    const list = await api.listSavedReplies();
    expect(list.map((r) => r.name)).toEqual(['Office directions', 'Price list', 'Received, thank you']);

    // The same name again is refused, and the dialog stays open to pick another.
    await user.click(form.getByRole('button', { name: 'Insert' }));
    await user.click(screen.getByRole('menuitem', { name: 'Save as a saved reply…' }));
    const again = within(screen.getByRole('dialog', { name: 'Save as a saved reply' }));
    await user.clear(again.getByLabelText('Name'));
    await user.type(again.getByLabelText('Name'), 'price LIST');
    await user.click(again.getByRole('button', { name: 'Save' }));
    expect(await again.findByRole('alert')).toHaveTextContent('There is already a saved reply called Price list.');
    await user.clear(again.getByLabelText('Name'));
    await user.click(again.getByRole('button', { name: 'Save' }));
    expect(again.getByRole('alert')).toHaveTextContent('Give the saved reply a name.');
  });

  it('has nothing to save when only the signature and the quote are there', async () => {
    const { user } = renderApp();
    await rows();
    await user.click(await within(reader()).findByRole('button', { name: 'Reply' }));
    const form = composeForm('Reply');
    await form.findByLabelText('Message');
    await user.click(form.getByRole('button', { name: 'Insert' }));
    await user.click(screen.getByRole('menuitem', { name: 'Save as a saved reply…' }));
    const dialog = within(screen.getByRole('dialog', { name: 'Save as a saved reply' }));
    expect(dialog.getByRole('alert')).toHaveTextContent('Write the words to save first.');
    expect(dialog.getByRole('button', { name: 'Save' })).toBeDisabled();
    // A reply's subject is not offered as the saved reply's subject.
    expect(dialog.queryByRole('checkbox')).not.toBeInTheDocument();
  });
});
