import { useEffect, useRef } from 'react';

/**
 * The prefix: Ctrl+] (unbound in zsh/readline, Claude Code and Codex; browsers leave it alone). Ctrl+Shift+] is the
 * one-step next tab, so the physical-key fallback needs Shift up.
 */
function isPrefix(e: KeyboardEvent): boolean {
  return e.ctrlKey && !e.altKey && !e.metaKey && (e.key === ']' || (!e.shiftKey && e.code === 'BracketRight'));
}

export type KeyAction =
  | { type: 'newTab' }
  | { type: 'tab'; index: number }
  | { type: 'next' }
  | { type: 'prev' }
  | { type: 'switcher' }
  | { type: 'close' }
  | { type: 'rename' }
  | { type: 'needsYou' }
  | { type: 'palette' }
  | { type: 'backlog' }
  | { type: 'board' }
  | { type: 'inbox' }
  | { type: 'pm' }
  | { type: 'notes' }
  | { type: 'todos' }
  | { type: 'help' };

/** The action for the key pressed after the prefix, or null for an unbound key. */
export function actionFor(key: string): KeyAction | null {
  if (/^[1-9]$/.test(key)) return { type: 'tab', index: Number(key) - 1 };
  switch (key) {
    case 'c': return { type: 'newTab' };
    case 'n': return { type: 'next' };
    case 'p': return { type: 'prev' };
    case 'w': return { type: 'switcher' };
    case 'x': return { type: 'close' };
    case 'r': return { type: 'rename' };
    case 'a': return { type: 'needsYou' };
    case 'k': return { type: 'palette' };
    case 'l': return { type: 'backlog' };
    case 'b': return { type: 'board' };
    case 'i': return { type: 'inbox' };
    case 'm': return { type: 'pm' };
    case 'o': return { type: 'notes' };
    case 't': return { type: 'todos' };
    case '?': return { type: 'help' };
    default: return null;
  }
}

type ActionType = KeyAction['type'];

interface DirectKey {
  /** What `e.key` is, lower-cased, on a US layout. */
  key: string;
  /** The physical key, for layouts whose `e.key` isn't a Latin letter or bracket (Cyrillic, German Ü). */
  code: string;
  shift: boolean;
  label: string;
  action: KeyAction;
  /** Runs again while held (stepping through tabs). The rest run once per press: holding Ctrl+Shift+X mustn't close tab after tab. */
  repeats?: boolean;
}

/**
 * One-step shortcuts: Ctrl+Shift+ a key, on every platform, alongside the Ctrl+] chords. Caught on the window in the
 * capture phase (usePrefixKeys), so a focused terminal never sees them. How each key was chosen:
 *
 * - Terminals (bash, zsh, PowerShell, Claude Code, Codex): xterm sends Ctrl+Shift+letter as the same byte as
 *   Ctrl+letter, so taking it loses nothing; the plain Ctrl+letter still reaches the program. Ctrl+Shift+C and V are
 *   left alone (copy and paste in most terminals), and Ctrl+K stays unbound (kill-line).
 * - Browsers: PDT runs in a browser tab or an installed app window. Chrome and Edge keep Ctrl+Shift+T, W, N and Q
 *   (and Ctrl+Tab) for themselves in a tab, so the page never sees them: none of them is the only key for anything.
 *   Ctrl+Shift+I and J (developer tools) and U (Linux Unicode input) are left alone. The rest (P, O, X, A, E, M, D,
 *   [ and ]) are browser extras a page may take: Chrome's tab search (A) and bookmarks (D, O), Edge's sidebar (E),
 *   the profile switcher (M), Firefox's private window (P, which Firefox may keep).
 * - Letters follow the chords where they can (x close, a needs you, m PM); P is VS Code's and Windows Terminal's
 *   palette; O opens a new tab (T is the browser's); E is the inbox (I is developer tools); D is the todos (T again);
 *   Ctrl+Shift+] and [ step through the tabs, like the browser's ⌘⇧] on a Mac; Ctrl+Tab too, where the window
 *   lets it through (an installed app window does, a browser tab doesn't).
 */
const DIRECT_KEYS: DirectKey[] = [
  { key: 'p', code: 'KeyP', shift: true, label: 'Ctrl+Shift+P', action: { type: 'palette' } },
  { key: 'o', code: 'KeyO', shift: true, label: 'Ctrl+Shift+O', action: { type: 'newTab' } },
  { key: 'x', code: 'KeyX', shift: true, label: 'Ctrl+Shift+X', action: { type: 'close' } },
  { key: '}', code: 'BracketRight', shift: true, label: 'Ctrl+Shift+]', action: { type: 'next' }, repeats: true },
  { key: '{', code: 'BracketLeft', shift: true, label: 'Ctrl+Shift+[', action: { type: 'prev' }, repeats: true },
  { key: 'tab', code: 'Tab', shift: false, label: 'Ctrl+Tab', action: { type: 'next' }, repeats: true },
  { key: 'tab', code: 'Tab', shift: true, label: 'Ctrl+Shift+Tab', action: { type: 'prev' }, repeats: true },
  { key: 'a', code: 'KeyA', shift: true, label: 'Ctrl+Shift+A', action: { type: 'needsYou' } },
  { key: 'e', code: 'KeyE', shift: true, label: 'Ctrl+Shift+E', action: { type: 'inbox' } },
  { key: 'm', code: 'KeyM', shift: true, label: 'Ctrl+Shift+M', action: { type: 'pm' } },
  { key: 'd', code: 'KeyD', shift: true, label: 'Ctrl+Shift+D', action: { type: 'todos' } },
];

function directKeyFor(e: KeyboardEvent): DirectKey | undefined {
  if (!e.ctrlKey || e.altKey || e.metaKey) return undefined;
  const key = e.key.toLowerCase();
  // A Latin letter (or a bracket) as typed wins; the physical key covers layouts that type something else there.
  const typed = /^[a-z{}]$|^tab$/.test(key);
  return DIRECT_KEYS.find((d) => d.shift === e.shiftKey && (typed ? d.key === key : d.code === e.code));
}

/** The action for a one-step shortcut, or null when `e` isn't one. */
export function directActionFor(e: KeyboardEvent): KeyAction | null {
  return directKeyFor(e)?.action ?? null;
}

/** The one-step key for an action (the first, when it has two), for labels. */
export function directKey(type: ActionType): string | undefined {
  return DIRECT_KEYS.find((d) => d.action.type === type)?.label;
}

/** The key hint for an action: its one-step key, else Ctrl+] and `chord`. */
export function shortcutLabel(type: ActionType, chord: string): string {
  return directKey(type) ?? `Ctrl+] ${chord}`;
}

/** The help list: the key after Ctrl+], the one-step key where there is one, and what it does. */
export const KEY_HELP: [string, string, string?][] = [
  ['c', 'New tab', directKey('newTab')],
  ['1–9', 'Go to tab N'],
  ['n / p', 'Next / previous tab', 'Ctrl+Shift+] / [, Ctrl+Tab'],
  ['w', 'Switch workspace'],
  ['x', 'Close the tab (stops its session or run)', directKey('close')],
  ['r', 'Rename the tab'],
  ['a', 'Next session that needs you', directKey('needsYou')],
  ['k', 'Command palette', 'Ctrl+Shift+P, ⌘K on a Mac'],
  ['l', 'Tickets (backlog)'],
  ['b', 'Tickets (board)'],
  ['i', 'Inbox (then j / k, Enter, o, e)', directKey('inbox')],
  ['m', 'Project manager', directKey('pm')],
  ['o', 'Notes'],
  ['t', 'Todo list', 'Ctrl+Shift+D, ⌘. on a Mac'],
  ['?', 'Show these keys'],
  ['Ctrl+] twice', 'Send Ctrl+] to the terminal'],
];

const MODIFIER_KEYS = new Set(['Control', 'Shift', 'Alt', 'Meta']);

/** The mounted prefix handler, so the phone's key bar (⌃] then a typed key) runs the same shortcuts. */
let current: ((a: KeyAction) => void) | null = null;

/** Runs the shortcut for `key` as if it followed the prefix; false when no shortcut has that key. */
export function runPrefixKey(key: string): boolean {
  const action = actionFor(key);
  if (!action || !current) return false;
  current(action);
  return true;
}

/**
 * Listens for the prefix, then one key, and for the one-step shortcuts (DIRECT_KEYS), on the window in the capture
 * phase, so the terminal never sees them. Pressing the prefix twice lets the second one through to whatever has focus
 * (the terminal sends it as 0x1d).
 */
export function usePrefixKeys(onAction: (a: KeyAction) => void) {
  const armed = useRef(false);
  const handler = useRef(onAction);
  handler.current = onAction;
  useEffect(() => {
    const run = (a: KeyAction) => handler.current(a);
    current = run;
    const onKey = (e: KeyboardEvent) => {
      if (armed.current) {
        if (MODIFIER_KEYS.has(e.key)) return;
        armed.current = false;
        if (isPrefix(e)) return; // second prefix: let the terminal have it
        e.preventDefault();
        e.stopPropagation();
        const action = actionFor(e.key);
        if (action) handler.current(action);
        return;
      }
      if (isPrefix(e)) {
        e.preventDefault();
        e.stopPropagation();
        armed.current = true;
        return;
      }
      const direct = directKeyFor(e);
      if (direct) {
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
