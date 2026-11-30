import { act, render } from '@testing-library/react';
import { EditorView } from '@codemirror/view';
import { QueryClientProvider } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { onTestFinished, vi } from 'vitest';
import { ConfirmProvider, Toaster } from '@ui';
import { createQueryClient } from './common/queryClient';
import { connectionKinds } from './api/gen/connectionKinds';
import type { ForgeLinks } from './api/gen/ForgeLinks';
import { projectSettingsSchemas } from './api/gen/projectSettingsSchemas';

export function renderWithQuery(ui: ReactNode) {
  // The same client and providers as main.tsx: the fallback mutation toast, confirm dialogs and toasts.
  const qc = createQueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrap = (node: ReactNode) => (
    <QueryClientProvider client={qc}>
      <ConfirmProvider>
        {node}
        <Toaster />
      </ConfirmProvider>
    </QueryClientProvider>
  );
  const result = render(wrap(ui));
  return { ...result, qc, rerender: (node: ReactNode) => result.rerender(wrap(node)) };
}

/** A connected GitHub login (Settings › Plugins › GitHub). */
/** GitHub's forge login (PDT-244), with `accounts`. */
export const githubLogin = (over: object = {}) => ({
  kind: 'github', label: 'GitHub', changeRequestName: 'pull request', defaultApiUrl: 'https://api.github.com', apiUrlExample: 'https://github.example.com/api/v3',
  scopes: 'repo', tokenHelp: 'A classic token with the repo scope.', hasDeviceFlow: true, deviceFlow: true, accounts: [],
  pending: null, error: null, ...over,
});

/** An account on `host`. */
export const forgeAccount = (login: string, host = 'github.com', over: object = {}) => ({
  host, login, apiUrl: host === 'github.com' ? 'https://api.github.com' : `https://${host}/api/v3`, webUrl: `https://${host}`,
  signedInAt: 1, rejectedAt: null, expiresAt: null, renews: false, ...over,
});

const githubConnected = githubLogin({ accounts: [forgeAccount('me')] });

/** A stub route value that answers with a specific status and JSON body. */
export class Reply {
  constructor(public status: number, public body: unknown) {}
}

export interface Call { method: string; path: string; body: unknown }
type Route = ((call: Call) => unknown) | object | string | number | boolean | null | undefined;

/**
 * Stubs fetch with `"METHOD /path"` routes. `undefined` responds 204; unknown routes respond 404. A request with a query
 * string matches its exact route first, then the route without the query (a function route can read `call.path`).
 * `GET /api/connections/kinds` answers PDT's kinds of connection, `GET /api/integrations/project-settings` its
 * integrations' project settings, and `GET /api/forges/github/login` a connected GitHub login, unless a test stubs them.
 */
export function stubApi(given: Record<string, Route>): Call[] {
  const routes: Record<string, Route> = {
    'GET /api/connections/kinds': connectionKinds,
    'GET /api/forges/github/login': githubConnected,
    'GET /api/integrations/project-settings': projectSettingsSchemas,
    ...given,
  };
  const calls: Call[] = [];
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const call: Call = {
      method: (init?.method ?? 'GET').toUpperCase(),
      path: String(input),
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
    };
    // The UI token the client sends with the user's own changes (PDT-204): not one of the calls a test looks at.
    if (call.path === '/api/ui/token') return new Response(JSON.stringify({ token: 'ui-token' }), { status: 200 });
    calls.push(call);
    const exact = `${call.method} ${call.path}`;
    const key = exact in routes ? exact : `${call.method} ${call.path.split('?')[0]}`;
    if (!(key in routes)) return new Response(JSON.stringify({ code: 'not_found', message: exact }), { status: 404 });
    const route = routes[key];
    // A function route may return a promise, to hold the response until the test resolves it (or the request's
    // signal aborts it, as fetch would).
    const answer = Promise.resolve(typeof route === 'function' ? (route as (c: Call) => unknown)(call) : route);
    const signal = init?.signal;
    const value = await (signal
      ? Promise.race([answer, new Promise<never>((_, reject) => {
          const abort = () => reject(new DOMException('The operation was aborted.', 'AbortError'));
          if (signal.aborted) abort();
          else signal.addEventListener('abort', abort);
        })])
      : answer);
    if (value instanceof Reply) return new Response(JSON.stringify(value.body), { status: value.status });
    if (value instanceof Response) return value;
    return value === undefined ? new Response(null, { status: 204 }) : new Response(JSON.stringify(value), { status: 200 });
  }));
  return calls;
}

/**
 * Sets `target[key]` (a property jsdom lacks or that `vi.stubGlobal` can't reach, such as `navigator.clipboard` or
 * `document.fonts`) for this test: what was there is put back when the test ends, passed or failed.
 */
export function stubProperty<T extends object>(target: T, key: PropertyKey, value: unknown) {
  const before = Object.getOwnPropertyDescriptor(target, key);
  Object.defineProperty(target, key, { value, configurable: true, writable: true });
  onTestFinished(() => {
    if (before) Object.defineProperty(target, key, before);
    else delete (target as Record<PropertyKey, unknown>)[key];
  });
}

/** Stubs `navigator.clipboard` for this test (put back when it ends). */
export const stubClipboard = (clipboard: Partial<Clipboard>) => stubProperty(navigator, 'clipboard', clipboard);

/** The text in a CodeMirror editor, given its text box (or anything inside it). */
export function editorText(el: HTMLElement): string {
  return editorView(el).state.sliceDoc();
}

/** Replaces a CodeMirror editor's text, as typing would (the change goes through its update listeners). */
export function setEditorText(el: HTMLElement, text: string) {
  const view = editorView(el);
  act(() => view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text } }));
}

function editorView(el: HTMLElement): EditorView {
  const view = EditorView.findFromDOM(el.closest<HTMLElement>('.cm-editor') ?? el);
  if (!view) throw new Error('not a CodeMirror editor');
  return view;
}

/** A project's links on GitHub, as the GitHub forge plugin gives them (`Project.forge`). */
export function githubLinks(repo: string): ForgeLinks {
  const repoUrl = `https://github.com/${repo}`;
  return { kind: 'github', name: 'GitHub', repo, repoUrl, branchUrl: `${repoUrl}/tree/{branch}`, compareUrl: `${repoUrl}/compare/{base}...{branch}?expand=1` };
}

/**
 * A text matcher for text split across elements (a sentence with a `<RelativeTime>` in it): matches the innermost
 * element whose whole text is `text`.
 */
export const fullText = (text: string | RegExp) => (_: string, el: Element | null) => {
  const has = (e: Element) => (typeof text === 'string' ? e.textContent === text : text.test(e.textContent ?? ''));
  return !!el && has(el) && ![...el.children].some(has);
};
