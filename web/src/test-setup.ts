import '@testing-library/jest-dom/vitest';
import { cleanup, configure } from '@testing-library/react';
import { afterAll, afterEach, beforeEach, vi } from 'vitest';

// Vitest globals are off, so RTL's automatic cleanup does not register itself.
afterEach(() => cleanup());

// findBy* / waitFor give up after this long. Lazy chunks, the app's 2 s polls and a busy runner can take over the
// default 1 s. Tests don't pass a shorter `timeout` of their own: it would cut CI's margin.
configure({ asyncUtilTimeout: process.env.CI ? 10_000 : 5_000 });

// jsdom gaps that React Aria and Sonner touch (skipped in node-environment tests such as lint.test.ts).
if (typeof window !== 'undefined') {
  Element.prototype.setPointerCapture ??= () => {};
  Element.prototype.releasePointerCapture ??= () => {};
  // CodeMirror measures text through ranges.
  const noRects = { length: 0, item: () => null, [Symbol.iterator]: [][Symbol.iterator] } as unknown as DOMRectList;
  Range.prototype.getClientRects ??= () => noRects;
  Range.prototype.getBoundingClientRect ??= () => new DOMRect();
  // React Flow measures nodes with ResizeObserver.
  window.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
  window.matchMedia ??= ((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => false,
  })) as unknown as typeof window.matchMedia;
  // jsdom runs animation frames and focus fixup from one timer it arms with the global setTimeout and keeps until it
  // fires. Armed while a test fakes timers, it is a fake one that never fires once they're real again, and no frame
  // runs for the rest of the file: jsdom's own timer stays on real time.
  const realSetTimeout = setTimeout;
  const realClearTimeout = clearTimeout;
  const scheduler = (window as unknown as { _renderingScheduler?: Record<string, (...args: unknown[]) => void> })._renderingScheduler;
  for (const name of ['requestFrame', 'requestStyleUpdate', 'cancelFrame']) {
    const run = scheduler?.[name]?.bind(scheduler);
    if (!scheduler || !run) continue;
    scheduler[name] = (...args) => {
      const [set, clear] = [globalThis.setTimeout, globalThis.clearTimeout];
      globalThis.setTimeout = realSetTimeout;
      globalThis.clearTimeout = realClearTimeout;
      try {
        run(...args);
      } finally {
        globalThis.setTimeout = set;
        globalThis.clearTimeout = clear;
      }
    };
  }
}

// Nothing a test stubs, spies on or stores outlives it (`unstubGlobals` and `restoreMocks` in vite.config.ts undo the
// stubs and spies).
afterEach(() => {
  if (typeof window === 'undefined') return;
  localStorage.clear();
  sessionStorage.clear();
});

// The app keeps what is on screen in the path (PDT-111): every test starts at `/`.
afterEach(() => {
  if (typeof window !== 'undefined') window.history.replaceState(null, '', '/');
});

// What views remember when they're left (PDT-379), and what other modules keep for the page (drafts, toasts shown,
// the phone Inbox's segment, the theme chosen, the router's history, the conversations shown), starts empty in every test.
afterEach(async () => {
  if (typeof window === 'undefined') return;
  const [{ clearViewStates }, { resetDrafts }, { resetClearToasts }, { resetPhoneInboxSegment }, { resetThemePref }, { resetRouter }, { resetConversations }] =
    await Promise.all([
      import('./common/viewState'),
      import('./conversation/drafts'),
      import('./tickets/clearToStart'),
      import('./inbox/PhoneInboxList'),
      import('@ui/theme'),
      import('./shell/router'),
      import('./conversation/useConversation'),
    ]);
  clearViewStates();
  resetDrafts();
  resetClearToasts();
  resetPhoneInboxSegment();
  resetThemePref();
  resetRouter();
  resetConversations();
});

// Answers go out at once in tests, with no cool-down between them or wait for a confirming press (PDT-623); the tests
// of the guard, Undo and confirm steps set the real timings. Nothing is held from one test to the next.
if (typeof window !== 'undefined') {
  const [{ answerTiming, resetAnswerGuard }, { holdTiming, resetHeldAnswers }, { twoPressTiming }] = await Promise.all([
    import('./common/answerGuard'),
    import('./inbox/held'),
    import('@ui/lib/twoPress'),
  ]);
  beforeEach(() => {
    answerTiming.cooldownMs = 0;
    holdTiming.undoMs = 0;
    twoPressTiming.confirmAfterMs = 0;
  });
  afterEach(() => {
    resetAnswerGuard();
    resetHeldAnswers();
  });
  // Sonner removes a closed toast 200 ms later on a timer unmounting doesn't clear: a file that ends inside that window
  // has it fire after jsdom is gone ("window is not defined"). A file that showed a toast waits it out.
  const { toast: sonner } = await import('sonner');
  afterAll(async () => {
    if (sonner.getHistory().length > 0) await new Promise((r) => setTimeout(r, 250));
  });
}

// A test that fakes timers and fails before it puts the real ones back doesn't leave them fake for the next.
afterEach(() => {
  vi.useRealTimers();
});
