import { useCallback, useEffect, useRef } from 'react';

/**
 * Whether keyboard focus has nowhere to be: the focused control went away (a card answered, a button that hid itself)
 * and the browser dropped focus on the body. Callers then move it somewhere that still means something, but never take
 * it from where the user put it.
 */
export function focusLost(): boolean {
  const el = document.activeElement;
  return el === null || el === document.body;
}

/** Whether focus is in an overlay that is animating out (React Aria marks it `data-exiting`). */
function inClosingOverlay(): boolean {
  return document.activeElement?.closest('[data-exiting]') != null;
}

type Refocus = { from: Element; to: () => HTMLElement | null | undefined };

/**
 * For a control that removes itself (Unsnooze, Remove, the last watcher's X): call `keep(from, to)` as it acts. Once
 * `from` (the control, or its row) has left the page and focus fell to the body, focus goes to what `to` finds then:
 * the next row, a heading, the control that stays (looking for a few frames, while it renders). Focus the user put elsewhere stays there. It also settles when the
 * component itself goes (its whole section went with the row), so `to` looks things up in the page, not in refs.
 */
export function useKeepFocus(): (from: Element | null | undefined, to: Refocus['to']) => void {
  const pending = useRef<Refocus | null>(null);
  const settle = useCallback(() => {
    const p = pending.current;
    if (!p || p.from.isConnected) return;
    pending.current = null;
    // What takes focus may render a pass later (a List's new rows do), or still be disabled while its save finishes:
    // look for a few frames. A confirm dialog that is animating out still holds focus when the row goes, and drops it
    // on the body only once it unmounts: wait for it (a couple of seconds at most).
    let tries = 10;
    let closing = 120;
    const look = () => {
      if (inClosingOverlay() && --closing > 0) {
        requestAnimationFrame(look);
        return;
      }
      if (!focusLost()) return;
      p.to()?.focus({ preventScroll: true });
      if (focusLost() && --tries > 0) requestAnimationFrame(look);
    };
    look();
  }, []);
  // Every render: the row goes in whichever refresh lands, and settling is idempotent.
  useEffect(settle);
  useEffect(() => settle, [settle]);
  return useCallback((from, to) => {
    pending.current = from ? { from, to } : null;
  }, []);
}

/** The rows of the List or TreeView (React Aria's grid or treegrid) under `root`, in order. */
export function listRows(root: ParentNode | null | undefined): HTMLElement[] {
  return root ? [...root.querySelectorAll<HTMLElement>('[role="row"][data-key]')] : [];
}

/**
 * For `useKeepFocus`: the row that takes a removed row's place in its List or TreeView (the one before, when it was
 * the last), else what `fallback` finds (the whole list went).
 */
export function rowInPlaceOf(from: Element, fallback?: () => HTMLElement | null | undefined): () => HTMLElement | null | undefined {
  const list = from.closest('[role="grid"], [role="treegrid"]');
  const at = Math.max(0, listRows(list).findIndex((r) => r.contains(from)));
  return () => {
    const rows = list?.isConnected ? listRows(list) : [];
    return rows[Math.min(at, rows.length - 1)] ?? fallback?.();
  };
}

/**
 * For `useKeepFocus`, in a plain list: the first button of the item that takes the removed item's place (the one
 * before, when it was the last), else what `fallback` finds (the list went with it).
 */
export function itemInPlaceOf(item: Element | null, fallback?: () => HTMLElement | null | undefined): () => HTMLElement | null | undefined {
  const list = item?.parentElement;
  const at = list ? [...list.children].indexOf(item!) : 0;
  return () => {
    const items = list?.isConnected ? [...list.children] : [];
    return items[Math.min(at, items.length - 1)]?.querySelector<HTMLElement>('button') ?? fallback?.();
  };
}

/** For `useKeepFocus`: the button in the page named `label` (a menu's button, which takes no ref). */
export function buttonNamed(label: string): () => HTMLElement | null {
  return () => document.querySelector<HTMLElement>(`button[aria-label="${label}"]`);
}
