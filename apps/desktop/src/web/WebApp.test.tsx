import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { vi } from 'vitest';

import { createMockMailApi } from '../api/mock/mockMailApi';
import type { HttpMailApi } from '../api/httpMailApi';
import { appError } from '../api/errors';
import { WebAccountSection } from './WebAccountSection';
import { WebApp, invitation } from './WebApp';
import { WebAuthProvider } from './WebAuthContext';
import type { ServerInfo, SessionState, WebAuth } from './webAuth';

const SERVER: ServerInfo = { registration: 'open', google: false, microsoft: false };
const USER = { id: 'u1', email: 'ann@example.com', totpEnabled: false, recoveryCodesLeft: 0 };

function fakeAuth(overrides: Partial<WebAuth> = {}): WebAuth {
  return {
    csrf: () => 'token',
    session: vi.fn(() => Promise.resolve<SessionState>({ signedIn: false, server: SERVER })),
    login: vi.fn(() => Promise.resolve<SessionState>({ signedIn: true, user: USER, server: SERVER })),
    register: vi.fn(() => Promise.resolve<SessionState>({ signedIn: true, user: USER, server: SERVER })),
    totp: vi.fn(() => Promise.resolve<SessionState>({ signedIn: true, user: USER, server: SERVER })),
    logout: vi.fn(() => Promise.resolve()),
    changePassword: vi.fn(() => Promise.resolve()),
    enrolTotp: vi.fn(() => Promise.resolve({ secret: 'ABCDEF', otpauthUri: 'otpauth://totp/x', qrCode: 'data:image/svg+xml;base64,AA==' })),
    confirmTotp: vi.fn(() => Promise.resolve(['aaaa-bbbb-cccc-dddd', 'eeee-ffff-gggg-hhhh'])),
    disableTotp: vi.fn(() => Promise.resolve()),
    ...overrides,
  };
}

/** The mock backend standing in for the server once signed in. */
function mockApi(): HttpMailApi {
  return Object.assign(createMockMailApi({ now: () => 1_700_000_000 }), { dispose: vi.fn() });
}

describe('the browser version', () => {
  beforeEach(() => {
    vi.stubEnv('VITE_MOCKY_TARGET', 'web');
  });
  afterEach(() => {
    vi.unstubAllEnvs();
  });

  it('signs in and then shows the app', async () => {
    const auth = fakeAuth();
    const createApi = vi.fn(mockApi);
    render(<WebApp auth={auth} search="" createApi={createApi} />);
    const email = await screen.findByLabelText('Email address');
    await userEvent.type(email, 'ann@example.com');
    await userEvent.type(screen.getByLabelText('Password'), 'correct horse battery');
    await userEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    expect(auth.login).toHaveBeenCalledWith('ann@example.com', 'correct horse battery');
    await waitFor(() => {
      expect(createApi).toHaveBeenCalled();
    });
    expect(screen.queryByRole('button', { name: 'Sign in' })).not.toBeInTheDocument();
  });

  it('shows the server’s refusal', async () => {
    const auth = fakeAuth({
      login: vi.fn(() => Promise.reject(appError('auth', 'That email address and password don’t match an account here.'))),
    });
    render(<WebApp auth={auth} search="" createApi={mockApi} />);
    await userEvent.type(await screen.findByLabelText('Email address'), 'ann@example.com');
    await userEvent.type(screen.getByLabelText('Password'), 'wrong one');
    await userEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('don’t match an account');
  });

  it('asks for the authenticator code after the password', async () => {
    const auth = fakeAuth({
      login: vi.fn(() => Promise.resolve<SessionState>({ signedIn: false, totpRequired: true, server: SERVER })),
    });
    const createApi = vi.fn(mockApi);
    render(<WebApp auth={auth} search="" createApi={createApi} />);
    await userEvent.type(await screen.findByLabelText('Email address'), 'ann@example.com');
    await userEvent.type(screen.getByLabelText('Password'), 'correct horse battery');
    await userEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    const code = await screen.findByLabelText('Code');
    expect(screen.getByRole('heading', { name: 'Two-step sign-in' })).toBeInTheDocument();
    await userEvent.type(code, '123456');
    await userEvent.click(screen.getByRole('button', { name: 'Continue' }));
    expect(auth.totp).toHaveBeenCalledWith('123456');
    await waitFor(() => {
      expect(createApi).toHaveBeenCalled();
    });
  });

  it('registers when the server is open, and only by invitation otherwise', async () => {
    const auth = fakeAuth();
    const { unmount } = render(<WebApp auth={auth} search="" createApi={mockApi} />);
    await userEvent.click(await screen.findByRole('button', { name: 'Create an account' }));
    await userEvent.type(screen.getByLabelText('Email address'), 'bob@example.com');
    await userEvent.type(screen.getByLabelText('Password'), 'a long password');
    await userEvent.type(screen.getByLabelText('Password again'), 'a different one');
    await userEvent.click(screen.getByRole('button', { name: 'Create account' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('don’t match');
    expect(auth.register).not.toHaveBeenCalled();
    unmount();

    const invited = fakeAuth({
      session: vi.fn(() => Promise.resolve<SessionState>({ signedIn: false, server: { ...SERVER, registration: 'invite' } })),
    });
    const closed = render(<WebApp auth={invited} search="" createApi={mockApi} />);
    expect(await screen.findByText('New accounts here are by invitation.')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Create an account' })).not.toBeInTheDocument();
    closed.unmount();

    render(<WebApp auth={invited} search="?invite=code-1&email=bob%40example.com" createApi={mockApi} />);
    const email = await screen.findByLabelText('Email address');
    expect(email).toHaveValue('bob@example.com');
    await userEvent.type(screen.getByLabelText('Password'), 'a long password');
    await userEvent.type(screen.getByLabelText('Password again'), 'a long password');
    await userEvent.click(screen.getByRole('button', { name: 'Create account' }));
    expect(invited.register).toHaveBeenCalledWith('bob@example.com', 'a long password', 'code-1');
  });

  it('reads invitation links', () => {
    expect(invitation('?invite=abc&email=a%40b.co')).toEqual({ code: 'abc', email: 'a@b.co' });
    expect(invitation('', '#invite=xyz&email=c%40d.co')).toEqual({ code: 'xyz', email: 'c@d.co' });
    expect(invitation('?m=1', '#invite=xyz')).toEqual({ code: 'xyz', email: '' });
    expect(invitation('', '')).toBeNull();
    expect(invitation('?message=1')).toBeNull();
  });
});

describe('Settings › Your sign-in', () => {
  it('signs out, changes the password and sets up two-step sign-in', async () => {
    const auth = fakeAuth();
    const signOut = vi.fn();
    const refresh = vi.fn(() => Promise.resolve());
    render(
      <WebAuthProvider value={{ auth, user: USER, signOut, refresh }}>
        <WebAccountSection />
      </WebAuthProvider>,
    );
    expect(screen.getByText('ann@example.com')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Sign out' }));
    expect(signOut).toHaveBeenCalled();

    await userEvent.type(screen.getByLabelText('Current password'), 'old password!');
    await userEvent.type(screen.getByLabelText('New password'), 'a new password');
    await userEvent.type(screen.getByLabelText('New password again'), 'a new password');
    await userEvent.click(screen.getByRole('button', { name: 'Change password' }));
    expect(auth.changePassword).toHaveBeenCalledWith('old password!', 'a new password');
    expect(await screen.findByText(/Password changed/)).toBeInTheDocument();

    await userEvent.click(screen.getByRole('button', { name: 'Set up two-step sign-in' }));
    expect(await screen.findByRole('img', { name: /QR code/ })).toBeInTheDocument();
    expect(screen.getByText('ABCDEF')).toBeInTheDocument();
    await userEvent.type(screen.getByLabelText('Password'), 'my password!');
    await userEvent.type(screen.getByLabelText('Code from your app'), '654321');
    await userEvent.click(screen.getByRole('button', { name: 'Turn on' }));
    expect(auth.confirmTotp).toHaveBeenCalledWith('my password!', '654321');
    expect(await screen.findByText('aaaa-bbbb-cccc-dddd')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'I’ve saved them' }));
    expect(refresh).toHaveBeenCalled();
  });

  it('turns two-step sign-in off with the password and a code', async () => {
    const auth = fakeAuth();
    render(
      <WebAuthProvider value={{ auth, user: { ...USER, totpEnabled: true, recoveryCodesLeft: 9 }, signOut: vi.fn(), refresh: vi.fn(() => Promise.resolve()) }}>
        <WebAccountSection />
      </WebAuthProvider>,
    );
    expect(screen.getByText(/9 recovery codes left/)).toBeInTheDocument();
    await userEvent.type(screen.getByLabelText('Password'), 'correct horse battery');
    await userEvent.type(screen.getByLabelText('Code from your app, or a recovery code'), '111111');
    await userEvent.click(screen.getByRole('button', { name: 'Turn off two-step sign-in' }));
    expect(auth.disableTotp).toHaveBeenCalledWith('correct horse battery', '111111');
  });

  it('is not shown outside the browser version', () => {
    const { container } = render(<WebAccountSection />);
    expect(container).toBeEmptyDOMElement();
  });
});
