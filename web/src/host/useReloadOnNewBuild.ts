import { useEffect, useRef, useState } from 'react';
import { useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query';
import { api } from '../api/client';
import { hostKeys } from './queries';
import { POLL } from '../common/poll';
import { useHeldIds } from '../inbox/held';

/** How often /api/health is asked for the web build; a restarted dev instance is picked up within this. */
const WEB_BUILD_POLL_MS = POLL.steady;

const reloadPage = () => location.reload();

/** This page started the update (its Update button), so the reload it brings may go at once. */
export function markUpdateStartedHere(qc: QueryClient) {
  qc.setQueryData(hostKeys.updateStartedHere, true);
}

/**
 * The build this page's code came from: the `web-build` meta a production build writes into index.html
 * (web/vite.config.ts), which pdtd's health reports as `webBuild` too. Null under the Vite dev server.
 */
export function servedBuild(doc: Document = document): string | null {
  return doc.querySelector<HTMLMetaElement>('meta[name="web-build"]')?.content || null;
}

/**
 * Reloads the page once pdtd serves a different web build than the one this page's code came from, or reports a
 * different version than the first one this page saw (an update installed from here, the tray or another device), so
 * the browser never runs an old UI against a new daemon. Every dev build reports the same version, so a dev instance
 * restarted with a rebuilt web/dist is seen by its build; an update is usually seen first by its version, which the
 * update banner polls fast while one is underway (this hook only observes that query). The page compares builds
 * against [servedBuild]; a page without one (the Vite dev server) takes the first answer it sees. Health is asked again as soon as the page comes
 * back (a phone restoring a frozen or cached tab), not on the next poll. Waits while an Inbox answer is held for Undo
 * (it goes once sent) or [hasUnsavedInput] says reloading would lose something, and tries again on the next poll;
 * `held` is true meanwhile, for a banner offering the reload (which sends held answers as the page goes). An update
 * this page started ([markUpdateStartedHere]) reloads at once: the user asked for it here.
 */
export function useReloadOnNewBuild(reload: () => void = reloadPage, own: string | null = servedBuild()) {
  // Shares the ['health'] query with useInstance, so the page asks once at load and this observer keeps it fresh.
  const qc = useQueryClient();
  const health = useQuery({ queryKey: hostKeys.health, queryFn: api.health, refetchInterval: WEB_BUILD_POLL_MS });
  const build = health.data?.webBuild;
  const loaded = useRef<string | null>(own);
  // UpdateBanner owns this query and its polling; observing it here never fetches.
  const update = useQuery({ queryKey: hostKeys.update, queryFn: api.updateStatus, enabled: false });
  const version = update.data?.current;
  const loadedVersion = useRef<string | undefined>(undefined);
  const [held, setHeld] = useState(false);
  const answering = useHeldIds().size > 0;
  const { refetch } = health;
  useEffect(() => {
    const check = () => void refetch();
    const onVisible = () => { if (document.visibilityState === 'visible') check(); };
    const onPageShow = (e: PageTransitionEvent) => { if (e.persisted) check(); };
    document.addEventListener('visibilitychange', onVisible);
    window.addEventListener('focus', check);
    window.addEventListener('online', check);
    window.addEventListener('pageshow', onPageShow);
    return () => {
      document.removeEventListener('visibilitychange', onVisible);
      window.removeEventListener('focus', check);
      window.removeEventListener('online', check);
      window.removeEventListener('pageshow', onPageShow);
    };
  }, [refetch]);
  // Every poll checks again (dataUpdatedAt changes even when the answer does not), so a held-back reload happens soon
  // after the field is cleared or the dialog closes, and at once when the last held answer has gone.
  useEffect(() => {
    if (build && !loaded.current) loaded.current = build;
    if (version && loadedVersion.current === undefined) loadedVersion.current = version;
    const newBuild = !!build && build !== loaded.current;
    const newVersion = !!version && version !== loadedVersion.current;
    if (!newBuild && !newVersion) setHeld(false);
    else if (newVersion && qc.getQueryData(hostKeys.updateStartedHere)) reload();
    else if (answering || hasUnsavedInput()) setHeld(true);
    else reload();
  }, [build, health.dataUpdatedAt, version, update.dataUpdatedAt, reload, answering, qc]);
  return { held, reload };
}

/**
 * True while reloading would throw away something on screen: a modal dialog (a form) is open, or the focused field
 * holds text. The terminal's hidden input never counts; composer drafts are kept per browser, but reloading under the
 * user's fingers would still drop the caret mid-sentence.
 */
export function hasUnsavedInput(doc: Document = document): boolean {
  if (doc.querySelector('[aria-modal="true"], dialog[open]')) return true;
  const el = doc.activeElement;
  if (!(el instanceof HTMLElement) || el.classList.contains('xterm-helper-textarea')) return false;
  if (el instanceof HTMLTextAreaElement) return el.value !== '';
  if (el instanceof HTMLInputElement) return TEXT_INPUTS.has(el.type) && el.value !== '';
  return el.matches('[contenteditable]:not([contenteditable="false"])') && (el.textContent ?? '') !== '';
}

const TEXT_INPUTS = new Set(['text', 'search', 'url', 'email', 'tel', 'password', 'number']);
