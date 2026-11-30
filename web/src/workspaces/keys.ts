import { useEffect, useRef } from 'react';
import { chordKeyOf, MODIFIER_KEYS } from '../keymap/combo';
import { chordShortcut, directShortcut, getKeymap, isPrefixPress, isRecording } from '../keymap/keymap';
import type { KeyAction } from '../keymap/shortcuts';

export type { KeyAction } from '../keymap/shortcuts';

/** The action for the key pressed after the prefix, or null for an unbound key. */
function chordAction(key: string): KeyAction | null {
  const s = chordShortcut(getKeymap(), key);
  return s && s.action.type !== 'inboxKey' ? s.action : null;
}

/** The mounted prefix handler, so the phone's key bar (⌃] then a typed key) runs the same shortcuts. */
let current: ((a: KeyAction) => void) | null = null;

/** Runs the shortcut for `key` as if it followed the prefix; false when no shortcut has that key. */
export function runPrefixKey(key: string): boolean {
  const action = chordAction(key);
  if (!action || !current) return false;
  current(action);
  return true;
}

/**
 * Listens for the prefix, then one key, and for the one-step shortcuts, on the window in the capture phase, so the
 * terminal never sees them. Pressing the prefix twice lets the second one through to whatever has focus (the terminal
 * sends Ctrl+] as 0x1d). The keys are the keymap's (keymap/shortcuts.ts, with the user's changes), read on each press.
 */
export function usePrefixKeys(onAction: (a: KeyAction) => void) {
  const armed = useRef(false);
  const handler = useRef(onAction);
  handler.current = onAction;
  useEffect(() => {
    const run = (a: KeyAction) => handler.current(a);
    current = run;
    const onKey = (e: KeyboardEvent) => {
      // Settings is recording a key: it wants the key, not what it does.
      if (isRecording()) {
        armed.current = false;
        return;
      }
      const km = getKeymap();
      if (armed.current) {
        if (MODIFIER_KEYS.has(e.key)) return;
        armed.current = false;
        if (isPrefixPress(km, e)) return; // second prefix: let the terminal have it
        e.preventDefault();
        e.stopPropagation();
        const key = chordKeyOf(e);
        const action = key ? chordAction(key) : null;
        if (action) handler.current(action);
        return;
      }
      if (isPrefixPress(km, e)) {
        e.preventDefault();
        e.stopPropagation();
        armed.current = true;
        return;
      }
      const direct = directShortcut(km, e);
      if (direct && direct.action.type !== 'inboxKey') {
        // A held key's repeats stay hidden from the terminal, but only tab stepping runs again.
        e.preventDefault();
        e.stopPropagation();
        if (!e.repeat || direct.repeats) handler.current(direct.action);
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => {
      window.removeEventListener('keydown', onKey, true);
      if (current === run) current = null;
    };
  }, []);
}
