import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { SignIn } from '../api/gen/SignIn';
import { renderWithQuery, stubApi } from '../test-utils';
import { connectionsKey } from '../connections/queries';
import { AccountSignIn, RELAY_READY_MS, SLOW_SIGN_IN_MS, redirectUri } from './AccountSignIn';

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const signIn = (builtIn: boolean): SignIn => ({
  api: '/api/acme',
  service: 'Acme',
  kind: 'acme',
  builtIn,
  pasteCode: builtIn,
  description: 'Sign in with Acme adds an account.',
  ownClient: 'Blocked? Use your own client.',
});

describe('A plugin’s account sign-in', () => {
  it('signs an account in through the service’s page in a window of its own, and signs another out', async () => {
    const popup = { location: { href: '' }, close: vi.fn() };
    const open = vi.spyOn(window, 'open').mockReturnValue(popup as unknown as Window);
    const calls = stubApi({
      'GET /api/ui/token': { token: 'ui' },
      'GET /api/acme/accounts': [
        { connectionId: 'c1', name: 'Work', signedIn: false, email: null, hasClient: true, builtIn: false, agents: false, picker: false, note: 'No file picker (needs a key)' },
        { connectionId: 'c2', name: 'Home', signedIn: true, email: 'me@home.com', hasClient: true, builtIn: false, agents: true, picker: true, note: null },
      ],
      'POST /api/acme/accounts/c1/sign-in': { url: 'https://acme.example/consent?x=1', redirectUri: 'x' },
      'DELETE /api/acme/accounts/c2/sign-in': undefined,
    });
    renderWithQuery(<AccountSignIn signIn={signIn(false)} />);
    expect(await screen.findByText('Signed in as me@home.com')).toBeInTheDocument();
    expect(screen.getByText(redirectUri(signIn(false)))).toBeInTheDocument();
    expect(redirectUri(signIn(false))).toBe(`${window.location.origin}/api/acme/callback`);
    expect(screen.getByText('No file picker (needs a key)')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Allow agents' })).toBeNull();
    await userEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    await waitFor(() => expect(popup.location.href).toBe('https://acme.example/consent?x=1'));
    expect(open).toHaveBeenCalled();
    expect(calls.find((c) => c.path === '/api/acme/accounts/c1/sign-in')?.body).toEqual({ origin: window.location.origin });
    expect(await screen.findByRole('status')).toHaveTextContent('Finish signing in in the Acme window');
    // Signing out asks first, naming what stops working: getting it back is the whole consent again.
    await userEvent.click(screen.getByRole('button', { name: 'Sign out…' }));
    const out = await screen.findByRole('alertdialog', { name: 'Sign Home out of Acme?' });
    expect(out).toHaveTextContent("PDT and its agents can't use Home until you sign in with Acme again.");
    await userEvent.click(within(out).getByRole('button', { name: 'Cancel' }));
    expect(calls.some((c) => c.method === 'DELETE')).toBe(false);
    await userEvent.click(screen.getByRole('button', { name: 'Sign out…' }));
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Sign out' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/api/acme/accounts/c2/sign-in')).toBe(true));
  });

  it('adds an account with PDT’s own client, and lets agents in and out of each', async () => {
    const popup = { location: { href: '' }, close: vi.fn() };
    vi.spyOn(window, 'open').mockReturnValue(popup as unknown as Window);
    const calls = stubApi({
      'GET /api/ui/token': { token: 'ui' },
      'GET /api/acme/accounts': [
        { connectionId: 'c1', name: 'me@work.com', signedIn: true, email: 'me@work.com', hasClient: true, builtIn: true, agents: false, picker: true, note: null },
        { connectionId: 'c2', name: 'me@home.com', signedIn: true, email: 'me@home.com', hasClient: true, builtIn: true, agents: true, picker: true, note: null },
      ],
      'POST /api/acme/sign-in': { url: 'https://acme.example/consent?new=1', redirectUri: 'https://pdt.dev/oauth/acme' },
      'POST /api/acme/accounts/c1/sign-in': { url: 'https://acme.example/consent?agent=1', redirectUri: 'https://pdt.dev/oauth/acme' },
      'DELETE /api/acme/accounts/c2/agents': undefined,
    });
    renderWithQuery(<AccountSignIn signIn={signIn(true)} />);
    expect(await screen.findByText('Agents allowed')).toBeInTheDocument();
    expect(screen.getByText('Sign in with Acme adds an account.')).toBeInTheDocument();
    // Nothing to set up: no redirect URI to add, except under Advanced.
    await userEvent.click(screen.getByRole('button', { name: 'Advanced' }));
    expect(screen.getByText(/Blocked\? Use your own client\./)).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Sign in with Acme' }));
    await waitFor(() => expect(popup.location.href).toBe('https://acme.example/consent?new=1'));
    expect(calls.find((c) => c.path === '/api/acme/sign-in')?.body).toEqual({ origin: window.location.origin });
    await userEvent.click(screen.getByRole('button', { name: 'Allow agents' }));
    await waitFor(() => expect(popup.location.href).toBe('https://acme.example/consent?agent=1'));
    expect(calls.find((c) => c.path === '/api/acme/accounts/c1/sign-in')?.body).toEqual({ origin: window.location.origin, agent: true });
    await userEvent.click(screen.getByRole('button', { name: 'Stop agents…' }));
    const stop = await screen.findByRole('alertdialog', { name: 'Stop agents using me@home.com?' });
    expect(stop).toHaveTextContent("Agents can't use me@home.com until you allow them again");
    await userEvent.click(within(stop).getByRole('button', { name: 'Stop agents' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/api/acme/accounts/c2/agents')).toBe(true));
  });

  it('starts PDT’s own sign-in at the website’s page and hands it the consent page once it is listening', async () => {
    const popup = { location: { href: '' }, close: vi.fn(), postMessage: vi.fn() };
    vi.spyOn(window, 'open').mockReturnValue(popup as unknown as Window);
    stubApi({
      'GET /api/ui/token': { token: 'ui' },
      'GET /api/acme/accounts': [],
      'POST /api/acme/sign-in': { url: 'https://acme.example/consent?new=1', redirectUri: 'https://pdt.dev/oauth/acme', relay: 'https://pdt.dev/oauth/acme' },
    });
    renderWithQuery(<AccountSignIn signIn={signIn(true)} />);
    await userEvent.click(await screen.findByRole('button', { name: 'Sign in with Acme' }));
    await waitFor(() => expect(popup.location.href).toBe('https://pdt.dev/oauth/acme'));
    const ready = (origin: string, source: unknown) =>
      fireEvent(window, new MessageEvent('message', { data: { pdtRelay: 'ready' }, origin, source: source as Window }));
    // Only the relay page, in the sign-in window, gets it.
    ready('https://evil.example', popup);
    ready('https://pdt.dev', window);
    expect(popup.postMessage).not.toHaveBeenCalled();
    ready('https://pdt.dev', popup);
    expect(popup.postMessage).toHaveBeenCalledWith({ pdtRelayTo: 'https://acme.example/consent?new=1' }, 'https://pdt.dev');
    ready('https://pdt.dev', popup);
    expect(popup.postMessage).toHaveBeenCalledTimes(1);
  });

  it('sends the window to the consent page itself when the website’s page never answers, and takes a pasted code', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      const popup = { location: { href: '' }, close: vi.fn(), postMessage: vi.fn() };
      vi.spyOn(window, 'open').mockReturnValue(popup as unknown as Window);
      const calls = stubApi({
        'GET /api/ui/token': { token: 'ui' },
        'GET /api/acme/accounts': [],
        'POST /api/acme/sign-in': { url: 'https://acme.example/consent?new=1', redirectUri: 'https://pdt.dev/oauth/acme', relay: 'https://pdt.dev/oauth/acme' },
        'POST /api/acme/sign-in/code': { message: 'PDT is signed in to Acme as me@work.com for me@work.com.' },
      });
      renderWithQuery(<AccountSignIn signIn={signIn(true)} />);
      const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
      await user.click(await screen.findByRole('button', { name: 'Sign in with Acme' }));
      await waitFor(() => expect(popup.location.href).toBe('https://pdt.dev/oauth/acme'));
      // Isolated by a proxy, the page can't say it is ready.
      vi.advanceTimersByTime(RELAY_READY_MS);
      expect(popup.location.href).toBe('https://acme.example/consent?new=1');
      expect(popup.postMessage).not.toHaveBeenCalled();
      // A slow sign-in says what may be in the way.
      vi.advanceTimersByTime(SLOW_SIGN_IN_MS);
      expect(await screen.findByText(/A company network may be blocking/)).toBeInTheDocument();
      expect(screen.getByText(/Workspace admin/)).toBeInTheDocument();
      await user.click(screen.getByRole('button', { name: 'Paste a code instead' }));
      await user.type(screen.getByRole('textbox', { name: 'Sign-in code' }), '  c3RhdGU9  ');
      await user.click(screen.getByRole('button', { name: 'Finish signing in' }));
      expect(await screen.findByText('PDT is signed in to Acme as me@work.com for me@work.com.')).toBeInTheDocument();
      expect(calls.find((c) => c.path === '/api/acme/sign-in/code')?.body).toEqual({ code: 'c3RhdGU9' });
      expect(screen.queryByRole('button', { name: 'Paste a code instead' })).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it('offers no code to paste when the window comes straight back to PDT', async () => {
    const popup = { location: { href: '' }, close: vi.fn() };
    vi.spyOn(window, 'open').mockReturnValue(popup as unknown as Window);
    stubApi({
      'GET /api/ui/token': { token: 'ui' },
      'GET /api/acme/accounts': [],
      'POST /api/acme/sign-in': { url: 'https://acme.example/consent?desktop=1', redirectUri: 'http://127.0.0.1:7420/api/acme/callback' },
    });
    renderWithQuery(<AccountSignIn signIn={signIn(true)} />);
    await userEvent.click(await screen.findByRole('button', { name: 'Sign in with Acme' }));
    await waitFor(() => expect(popup.location.href).toBe('https://acme.example/consent?desktop=1'));
    expect(await screen.findByRole('status')).toHaveTextContent('Finish signing in in the Acme window');
    expect(screen.queryByRole('button', { name: 'Paste a code instead' })).toBeNull();
  });

  it('asks for pop-ups when PDT’s own sign-in can’t open its window', async () => {
    vi.spyOn(window, 'open').mockReturnValue(null);
    const assign = vi.fn();
    vi.stubGlobal('location', { ...window.location, assign, origin: window.location.origin });
    stubApi({
      'GET /api/ui/token': { token: 'ui' },
      'GET /api/acme/accounts': [],
      'POST /api/acme/sign-in': { url: 'https://acme.example/consent?new=1', redirectUri: 'https://pdt.dev/oauth/acme', relay: 'https://pdt.dev/oauth/acme' },
    });
    renderWithQuery(<AccountSignIn signIn={signIn(true)} />);
    await userEvent.click(await screen.findByRole('button', { name: 'Sign in with Acme' }));
    expect(await screen.findByText(/Allow pop-ups for PDT/)).toBeInTheDocument();
    expect(assign).not.toHaveBeenCalled();
  });

  it('lists a connection as soon as it is saved, without a reload', async () => {
    let accounts: object[] = [];
    stubApi({
      'GET /api/ui/token': { token: 'ui' },
      'GET /api/acme/accounts': () => accounts,
    });
    const { qc } = renderWithQuery(<AccountSignIn signIn={signIn(false)} />);
    expect(await screen.findByText('Add a connection for your Acme account first.')).toBeInTheDocument();
    accounts = [{ connectionId: 'c1', name: 'Work', signedIn: false, email: null, hasClient: true, builtIn: false, agents: false, picker: false, note: null }];
    // What saving or deleting a connection does.
    await qc.invalidateQueries({ queryKey: connectionsKey });
    expect(await screen.findByText('Work')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Sign in' })).toBeEnabled();
  });
});
