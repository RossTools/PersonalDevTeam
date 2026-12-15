import type { KeyboardEvent } from 'react';

/**
 * Arrow-key navigation for a hand-built `role="tablist"` (put it on the list's `onKeyDown`): Left/Right move to the
 * previous/next tab (wrapping), Home/End to the first/last. The tab it lands on is focused and clicked, so it is
 * shown. Disabled tabs are skipped; keys typed anywhere other than on a tab (a rename field, a close button) pass
 * through. Give the tabs a roving `tabIndex` (`tabIndexOf`) so Tab enters the list once.
 */
export function tabListKeyDown(e: KeyboardEvent<HTMLElement>): void {
  if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
  const target = e.target as HTMLElement;
  if (target.getAttribute('role') !== 'tab') return;
  const tabs = [...e.currentTarget.querySelectorAll<HTMLElement>('[role="tab"]')].filter(
    (t) => t === target || !(t.hasAttribute('disabled') || t.getAttribute('aria-disabled') === 'true'),
  );
  const at = tabs.indexOf(target);
  if (at < 0) return;
  const n = tabs.length;
  const to = { ArrowLeft: (at - 1 + n) % n, ArrowRight: (at + 1) % n, Home: 0, End: n - 1 }[e.key];
  if (to === undefined) return;
  e.preventDefault();
  const next = tabs[to];
  if (!next || next === target) return;
  next.focus();
  next.click();
}

/** A roving `tabIndex`: the selected tab is the list's one Tab stop (the first tab when none is selected). */
export function tabIndexOf(selected: boolean, index: number, anySelected: boolean): 0 | -1 {
  return selected || (!anySelected && index === 0) ? 0 : -1;
}

/** The keys that close a focused closable tab, for its `aria-keyshortcuts`. */
export const CLOSE_TAB_KEYS = 'Delete Backspace';

/**
 * Delete or Backspace on a focused tab closes it: put it on the tab's `onKeyDown`, with the strip's own close (which
 * may ask first). Once the close settles, focus moves to the list's Tab stop (the tab shown next, or this one when the
 * close was refused) if it is on this tab or nowhere. A confirm dialog hands focus back to this tab, whose button may
 * stay until the strip's next refresh, so the same check runs again when the button goes.
 */
export function closeTabKeyDown(close: () => unknown): (e: KeyboardEvent<HTMLElement>) => void {
  return (e) => {
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    if (e.key !== 'Delete' && e.key !== 'Backspace') return;
    e.preventDefault();
    const tab = e.currentTarget;
    const list = tab.closest('[role="tablist"]');
    const refocus = () => {
      const active = document.activeElement;
      if (active && active !== document.body && active !== tab) return;
      list?.querySelector<HTMLElement>('[role="tab"][tabindex="0"]')?.focus();
    };
    const afterRemoval = () => {
      if (!list || !tab.isConnected) return;
      const watch = new MutationObserver(() => {
        if (tab.isConnected) return;
        watch.disconnect();
        refocus();
      });
      watch.observe(list, { childList: true, subtree: true });
      setTimeout(() => watch.disconnect(), 10_000);
    };
    void Promise.resolve()
      .then(close)
      .finally(() => {
        refocus();
        afterRemoval();
        requestAnimationFrame(refocus);
        // A dialog that hands focus back late (after its exit animation) lands on this tab, or on nothing once it's gone.
        setTimeout(refocus, 300);
      });
  };
}
