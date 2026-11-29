import { vi } from 'vitest';

import { createHttpMailApi, SIGNED_OUT_CLOSE, type HttpMailApiOptions } from './httpMailApi';

interface Sent {
  url: string;
  init: RequestInit | undefined;
}

function json(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
}

/** A WebSocket stand-in the test drives. */
class FakeSocket {
  static all: FakeSocket[] = [];
  readonly url: string;
  closed = false;
  private handlers = new Map<string, ((event: unknown) => void)[]>();
  constructor(url: string) {
    this.url = url;
    FakeSocket.all.push(this);
  }
  addEventListener(name: string, handler: (event: unknown) => void) {
    this.handlers.set(name, [...(this.handlers.get(name) ?? []), handler]);
  }
  fire(name: string, event: unknown = {}) {
    for (const handler of this.handlers.get(name) ?? []) handler(event);
  }
  close() {
    this.closed = true;
  }
}

function setup(answers: Response[], extra: Partial<HttpMailApiOptions> = {}) {
  const sent: Sent[] = [];
  const fetchMock = vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
    sent.push({ url, init });
    const next = answers.shift();
    return Promise.resolve(next ?? json(200, { ok: null }));
  });
  const onSignedOut = vi.fn();
  const api = createHttpMailApi({
    csrf: () => 'token-1',
    onSignedOut,
    fetch: fetchMock,
    WebSocket: FakeSocket as unknown as typeof WebSocket,
    eventsUrl: 'wss://mail.example/api/events',
    backoff: () => 10,
    ...extra,
  });
  return { api, sent, onSignedOut };
}

describe('createHttpMailApi', () => {
  beforeEach(() => {
    FakeSocket.all = [];
  });

  it('posts commands with the camelCase arguments and the CSRF token', async () => {
    const { api, sent } = setup([json(200, { ok: { id: 'm1' } }), json(200, { ok: [] })]);
    await expect(api.getMessage('m1', true)).resolves.toEqual({ id: 'm1' });
    await api.setFlags(['a', 'b'], { seen: true });
    expect(sent[0]?.url).toBe('/api/call/get_message');
    expect(sent[0]?.init?.method).toBe('POST');
    expect(sent[0]?.init?.body).toBe(JSON.stringify({ id: 'm1', allowRemote: true }));
    expect(sent[0]?.init?.headers).toMatchObject({ 'Content-Type': 'application/json', 'X-CSRF-Token': 'token-1' });
    expect(sent[1]?.url).toBe('/api/call/set_flags');
    expect(sent[1]?.init?.body).toBe(JSON.stringify({ ids: ['a', 'b'], seen: true }));
  });

  it('turns error answers into AppErrors and a 401 into signed out', async () => {
    const { api, onSignedOut } = setup([
      json(422, { error: { kind: 'auth', message: 'Wrong password' } }),
      json(401, { error: { kind: 'auth', message: 'ended' } }),
      new Response('<html>bad gateway</html>', { status: 502 }),
    ]);
    await expect(api.listAccounts()).rejects.toMatchObject({ kind: 'auth', message: 'Wrong password' });
    expect(onSignedOut).not.toHaveBeenCalled();
    await expect(api.listAccounts()).rejects.toMatchObject({ kind: 'auth' });
    expect(onSignedOut).toHaveBeenCalledTimes(1);
    await expect(api.listAccounts()).rejects.toMatchObject({ kind: 'connect' });
  });

  it('downloads what a save made', async () => {
    const download = vi.fn();
    const { api } = setup([json(200, { ok: 'a.pdf', downloads: [{ token: 't/1', fileName: 'a.pdf' }] })], { download });
    await expect(api.saveAttachment('m1', 0)).resolves.toBe('a.pdf');
    expect(download).toHaveBeenCalledWith('/api/download/t%2F1', 'a.pdf');
  });

  it('uploads the picked files before a picker command, and an empty upload when cancelled', async () => {
    const file = new File(['hello'], 'notes.txt');
    const pickFiles = vi.fn().mockResolvedValueOnce([file]).mockResolvedValueOnce(null);
    const { api, sent } = setup(
      [json(200, { uploads: [] }), json(200, { ok: [{ path: '/x', fileName: 'notes.txt', size: 5 }] }), json(200, { uploads: [] }), json(200, { ok: null })],
      { pickFiles },
    );
    await expect(api.pickAttachments()).resolves.toHaveLength(1);
    expect(pickFiles).toHaveBeenCalledWith({ multiple: true });
    expect(sent[0]?.url).toBe('/api/upload');
    const form = sent[0]?.init?.body as FormData;
    expect((form.get('file') as File).name).toBe('notes.txt');
    expect(sent[0]?.init?.headers).toEqual({ 'X-CSRF-Token': 'token-1' });
    expect(sent[1]?.url).toBe('/api/call/pick_attachments');

    await api.importContactsFile(null);
    expect(pickFiles).toHaveBeenLastCalledWith({ accept: '.vcf,.vcard', multiple: false });
    expect([...(sent[2]?.init?.body as FormData).keys()]).toEqual([]);
    expect(sent[3]?.url).toBe('/api/call/import_contacts_file');
  });

  it('opens the sign-in window inside the click and closes it after', async () => {
    const popup = { closed: false, close: vi.fn() };
    const openWindow = vi.fn(() => popup as unknown as Window);
    const { api, sent } = setup([json(200, { ok: { id: 'acc' } })], { openWindow });
    const pending = api.addOAuthAccount({ provider: 'google', email: '', displayName: '' });
    // Opened before any await, so the browser doesn't block it.
    expect(openWindow).toHaveBeenCalledWith('/oauth/start', 'mocky-mail-sign-in', expect.stringContaining('popup'));
    await expect(pending).resolves.toEqual({ id: 'acc' });
    expect(sent[0]?.url).toBe('/api/call/add_oauth_account');
    expect(popup.close).toHaveBeenCalled();

    const blocked = setup([], { openWindow: () => null });
    await expect(blocked.api.reconnectAccount('acc')).rejects.toMatchObject({ kind: 'invalid' });
    expect(blocked.sent).toHaveLength(0);
  });

  it('opens links, messages and pop-outs in new tabs and hands the draft over once', async () => {
    const openWindow = vi.fn(() => null);
    const { api } = setup([], { openWindow });
    await api.openExternal('https://example.com/a');
    expect(openWindow).toHaveBeenLastCalledWith('https://example.com/a', '_blank', 'noopener,noreferrer');
    await expect(api.openExternal('javascript:alert(1)')).rejects.toMatchObject({ kind: 'invalid' });
    await api.openMessageWindow('m 1');
    expect(openWindow).toHaveBeenLastCalledWith('/?message=m%201', '_blank', 'noopener');

    const draft = { accountId: 'a', to: 'b@example.com', cc: '', bcc: '', subject: 'Hi', bodyText: 'x', references: [], attachments: [] };
    await api.openComposeWindow(draft as never);
    const url = String((openWindow.mock.calls.at(-1) as unknown[] | undefined)?.[0]);
    const key = new URLSearchParams(url.split('?')[1]).get('compose') ?? '';
    expect(key).toMatch(/^[0-9a-f]{32}$/);
    await expect(api.takeComposeDraft(key)).resolves.toMatchObject({ subject: 'Hi' });
    await expect(api.takeComposeDraft(key)).resolves.toBeNull();
  });

  it('says what the browser has no use for', async () => {
    const { api, sent } = setup([]);
    await expect(api.checkForUpdate()).resolves.toBeNull();
    await expect(api.takeMailto()).resolves.toBeNull();
    await expect(api.takeOpenedFiles()).resolves.toEqual([]);
    await expect(api.getAutomationInfo()).rejects.toMatchObject({ kind: 'invalid' });
    await expect(api.installUpdate()).rejects.toMatchObject({ kind: 'invalid' });
    expect(sent).toHaveLength(0);
  });

  it('fetches attachment previews as bytes', async () => {
    const { api, sent } = setup([new Response(new Uint8Array([1, 2, 3]), { status: 200 })]);
    const bytes = await api.previewAttachment('m/1', 2);
    expect(new Uint8Array(bytes)).toEqual(new Uint8Array([1, 2, 3]));
    expect(sent[0]?.url).toBe('/api/attachments/m%2F1/2');
  });

  it('delivers events, reconnects after a drop and stops when signed out', async () => {
    vi.useFakeTimers();
    try {
      const { api, onSignedOut } = setup([]);
      const handler = vi.fn();
      const changed = vi.fn();
      const stop = api.on('mail://new-mail', handler);
      api.on('mail://accounts-changed', changed);
      expect(FakeSocket.all).toHaveLength(1);
      const first = FakeSocket.all[0];
      expect(first?.url).toBe('wss://mail.example/api/events');
      first?.fire('open');
      first?.fire('message', { data: JSON.stringify({ event: 'mail://new-mail', payload: { accountId: 'a', count: 2 } }) });
      first?.fire('message', { data: 'not json' });
      expect(handler).toHaveBeenCalledWith({ accountId: 'a', count: 2 });

      // Dropped: a new socket after the backoff, and everything reloads.
      first?.fire('close', { code: 1006 });
      await vi.advanceTimersByTimeAsync(20);
      expect(FakeSocket.all).toHaveLength(2);
      FakeSocket.all[1]?.fire('open');
      expect(changed).toHaveBeenCalledWith({});

      stop();
      FakeSocket.all[1]?.fire('message', { data: JSON.stringify({ event: 'mail://new-mail', payload: {} }) });
      expect(handler).toHaveBeenCalledTimes(1);

      FakeSocket.all[1]?.fire('close', { code: SIGNED_OUT_CLOSE });
      await vi.advanceTimersByTimeAsync(100);
      expect(FakeSocket.all).toHaveLength(2);
      expect(onSignedOut).toHaveBeenCalled();
      api.dispose();
    } finally {
      vi.useRealTimers();
    }
  });
});
