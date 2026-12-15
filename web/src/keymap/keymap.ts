// The keymap in force (PDT-805): PDT's shortcuts (shortcuts.ts) with the user's changes over them (saved on the host,
// `/api/keymap`), for this platform. Key handlers read it on every press and labels re-render when it changes, so a
// change in Settings applies at once. Also what Settings checks a new key against: conflicts, and keys the terminal
// or agent CLIs need.
import { useSyncExternalStore } from 'react';
import type { KeymapOverrides } from '../api/gen/KeymapOverrides';
import { combosOf, formatChordKey, formatCombo, hasCommandModifier, isChordKey, isCombo, parseCombo } from './combo';
import { isMac } from './platform';
import { DEFAULT_PREFIX, SHORTCUTS, SHORTCUT_GROUPS, type ActionType, type InboxKey, type KeyAction, type Shortcut, type ShortcutGroup } from './shortcuts';

export interface Keymap {
  mac: boolean;
  prefix: string;
  /** Each shortcut's key in force, by id; null when it is off. */
  keys: ReadonlyMap<string, string | null>;
}

export const NO_CHANGES: KeymapOverrides = { prefix: null, keys: {} };

/** A shortcut's default on this platform. */
export function defaultKey(s: Shortcut, mac: boolean): string | null {
  return mac ? s.mac : s.other;
}

/** The keymap `o` makes: each shortcut's key, the change where there is one (and it can apply), else its default. */
export function resolve(o: KeymapOverrides, mac: boolean): Keymap {
  const c = cleaned(o);
  const keys = new Map<string, string | null>();
  for (const s of SHORTCUTS) keys.set(s.id, s.id in c.keys ? c.keys[s.id] ?? null : defaultKey(s, mac));
  return { mac, prefix: c.prefix ?? DEFAULT_PREFIX, keys };
}

/**
 * `o` without what can't apply: ids no shortcut has any more, and keys no press can be (saved before PDT checked
 * them, or through the API). Those shortcuts keep their defaults, and the next save drops them.
 */
export function cleaned(o: KeymapOverrides): KeymapOverrides {
  const keys: Record<string, string | null> = {};
  for (const [id, key] of Object.entries(o.keys)) {
    const s = byId.get(id);
    if (s && (key == null || keyError(s, key) === null)) keys[id] = key ?? null;
  }
  return { prefix: o.prefix != null && keyError('prefix', o.prefix) === null ? o.prefix : null, keys };
}

// The keymap in force, for handlers and labels.
let overrides: KeymapOverrides = NO_CHANGES;
let cached: Keymap | null = null;
const listeners = new Set<() => void>();

/** The keymap in force now. */
export function getKeymap(): Keymap {
  const mac = isMac();
  if (!cached || cached.mac !== mac) cached = resolve(overrides, mac);
  return cached;
}

/** The user's changes, as saved: the keymap in force follows them, and every label with it. */
export function setOverrides(o: KeymapOverrides) {
  if (JSON.stringify(o) === JSON.stringify(overrides)) return;
  overrides = o;
  cached = null;
  for (const l of listeners) l();
}

function subscribe(l: () => void) {
  listeners.add(l);
  return () => { listeners.delete(l); };
}

/** The keymap in force, re-rendering when the user changes it. */
export function useKeymap(): Keymap {
  return useSyncExternalStore(subscribe, getKeymap);
}

// Settings records a key: until it's done, no shortcut runs (the key it records is the one wanted, not its action).
let recording = false;
export function setRecording(on: boolean) { recording = on; }
export function isRecording(): boolean { return recording; }

const byId = new Map(SHORTCUTS.map((s) => [s.id, s]));
export function shortcutById(id: string): Shortcut | undefined {
  return byId.get(id);
}

/** Whether a press is the prefix. */
export function isPrefixPress(km: Keymap, e: KeyboardEvent): boolean {
  return combosOf(e).includes(km.prefix);
}

/** The shortcut a chord key (pressed after the prefix) runs. */
export function chordShortcut(km: Keymap, key: string): Shortcut | undefined {
  return SHORTCUTS.find((s) => s.kind === 'chord' && km.keys.get(s.id) === key);
}

/** The one-step shortcut a press runs, anywhere. */
export function directShortcut(km: Keymap, e: KeyboardEvent): Shortcut | undefined {
  for (const c of combosOf(e)) {
    const s = SHORTCUTS.find((x) => x.kind === 'direct' && km.keys.get(x.id) === c);
    if (s) return s;
  }
  return undefined;
}

/** The Inbox key a press is. */
export function inboxKeyOf(km: Keymap, e: KeyboardEvent): InboxKey | null {
  for (const c of combosOf(e)) {
    const s = SHORTCUTS.find((x) => x.kind === 'inbox' && km.keys.get(x.id) === c);
    if (s && s.action.type === 'inboxKey') return s.action.key;
  }
  return null;
}

/** How a shortcut's key reads ("Ctrl+Shift+P", "Ctrl+] c", "j"), or null when it is off. */
export function keyText(km: Keymap, s: Shortcut | 'prefix', key: string | null = s === 'prefix' ? km.prefix : km.keys.get(s.id) ?? null): string | null {
  if (key === null) return null;
  if (s !== 'prefix' && s.kind === 'chord') return `${formatCombo(km.prefix, km.mac)} ${formatChordKey(key)}`;
  // A plain letter in the Inbox reads as typed: "j".
  if (s !== 'prefix' && s.kind === 'inbox' && /^[A-Z]$/.test(key)) return key.toLowerCase();
  return formatCombo(key, km.mac);
}

const sameAction = (a: Shortcut['action'], b: KeyAction) => a.type === b.type && (a.type !== 'tab' || (b.type === 'tab' && a.index === b.index));

/** The key hint for an action: its first one-step key on, else its chord, else none (all off). */
export function shortcutLabel(type: ActionType, km: Keymap = getKeymap()): string | undefined {
  const of = SHORTCUTS.filter((s) => s.action.type === type && km.keys.get(s.id) != null);
  const s = of.find((x) => x.kind === 'direct') ?? of.find((x) => x.kind === 'chord');
  return s ? keyText(km, s) ?? undefined : undefined;
}

/** An Inbox key's hint ("e"), or undefined when it is off. */
export function inboxKeyLabel(key: InboxKey, km: Keymap = getKeymap()): string | undefined {
  const s = byId.get(`inbox.${key}`);
  return s ? keyText(km, s) ?? undefined : undefined;
}

/** The help list: each group's actions, with every key on for each. */
export function keyHelp(km: Keymap): { group: ShortcutGroup; rows: { label: string; keys: string[] }[] }[] {
  return SHORTCUT_GROUPS.map((group) => {
    const rows: { label: string; keys: string[]; action: Shortcut['action'] }[] = [];
    for (const s of SHORTCUTS) {
      if (s.group !== group) continue;
      const text = keyText(km, s);
      if (text === null) continue;
      const row = rows.find((r) => r.action.type === s.action.type && (s.action.type === 'inboxKey' ? r.action.type === 'inboxKey' && r.action.key === s.action.key : sameAction(s.action, r.action as KeyAction)));
      if (row) row.keys.push(text);
      else rows.push({ label: s.label.replace(/ \(second key\)$/, ''), keys: [text], action: s.action });
    }
    const fixed = group === 'Tabs' ? [closeFocusedTab(km)] : [];
    return { group, rows: [...tabsByNumber(km, rows.map(({ label, keys }) => ({ label, keys }))), ...fixed] };
  }).filter((g) => g.rows.length > 0);
}

/** Delete on a focused tab in a tab strip closes it (`closeTabKeyDown`): fixed, so not in the keymap. A Mac's Delete key is Backspace. */
const closeFocusedTab = (km: Keymap) => ({ label: 'Close the focused tab in a tab strip', keys: km.mac ? ['Delete'] : ['Delete', 'Backspace'] });

/** "Go to tab 1–9" in one row while the nine keep the digits (the prefix, then 1–9): nine rows say no more. */
function tabsByNumber(km: Keymap, rows: { label: string; keys: string[] }[]): { label: string; keys: string[] }[] {
  const tabs = /^Go to tab [1-9]$/;
  const digits = Array.from({ length: 9 }, (_, i) => i + 1).every((n) => km.keys.get(`tab.go${n}.chord`) === String(n));
  const first = rows.findIndex((r) => tabs.test(r.label));
  if (!digits || first < 0 || rows.some((r) => tabs.test(r.label) && r.keys.length !== 1)) return rows;
  const rest = rows.filter((r) => !tabs.test(r.label));
  rest.splice(first, 0, { label: 'Go to tab 1–9', keys: [`${formatCombo(km.prefix, km.mac)} 1–9`] });
  return rest;
}

// Checking a new key before it is saved.

/** What a shortcut (or the prefix) is checked as: chords among chords, every other key among the rest. */
type Target = Shortcut | 'prefix';

export type KeyIssue =
  /** Can't be used. */
  | { kind: 'error'; message: string }
  /** Another shortcut has it: swap, or cancel. */
  | { kind: 'conflict'; with: Target; label: string }
  /** It may be used, once the user says so. */
  | { kind: 'warning'; message: string };

const space = (t: Target) => (t !== 'prefix' && t.kind === 'chord' ? 'chord' : 'key');

/**
 * Why `key` would be a problem for `t`: it can't be one, another shortcut has it, or it takes a key others need.
 * The changes apply on every platform: given the keymap on the other one (`other`), what it would clash with there
 * is a warning too.
 */
export function checkKey(km: Keymap, t: Target, key: string, other?: Keymap): KeyIssue[] {
  const issues: KeyIssue[] = [];
  const error = keyError(t, key);
  if (error) issues.push({ kind: 'error', message: error });
  if (space(t) === 'key' && t !== 'prefix' && km.prefix === key) {
    issues.push({ kind: 'conflict', with: 'prefix', label: 'the prefix' });
  }
  for (const s of SHORTCUTS) {
    if (s === t || space(s) !== space(t) || km.keys.get(s.id) !== key) continue;
    issues.push({ kind: 'conflict', with: s, label: s.label });
  }
  const oneStep = t === 'prefix' || t.kind === 'direct';
  const warning = oneStep ? terminalClash(key, km.mac) : t.kind === 'inbox' ? inboxClash(key) : null;
  if (warning) issues.push({ kind: 'warning', message: warning });
  if (other && !error) {
    const where = other.mac ? 'On a Mac' : 'On Windows and Linux';
    for (const s of SHORTCUTS) {
      if (s === t || space(s) !== space(t) || other.keys.get(s.id) !== key || km.keys.get(s.id) === key) continue;
      issues.push({ kind: 'warning', message: `${where}, ${keyText(other, s, key)} is “${s.label}” too, and only one of them would run.` });
    }
    const there = oneStep && !warning ? terminalClash(key, other.mac) : null;
    if (there) issues.push({ kind: 'warning', message: `${where}: ${there}` });
  }
  return issues;
}

function keyError(t: Target, key: string): string | null {
  if (t !== 'prefix' && t.kind === 'chord') return isChordKey(key) ? null : 'After the prefix, press a letter, a digit or a mark.';
  if (!isCombo(key)) return "PDT can't tell this key apart from others.";
  if (t !== 'prefix' && t.kind === 'inbox') return hasCommandModifier(key) ? 'An Inbox key is a key on its own, or with Shift.' : null;
  const { key: k } = parseCombo(key);
  if (hasCommandModifier(key) || (t !== 'prefix' && /^F\d+$/.test(k))) return null;
  return t === 'prefix'
    ? 'The prefix needs Ctrl, Alt or ⌘ with its key.'
    : 'A key on its own (or with Shift) would stop you typing it. Add Ctrl, Alt or ⌘.';
}

/** What Ctrl+ a letter does in a shell or an agent CLI. */
const CONTROL_KEYS: Record<string, string> = {
  C: 'interrupts the program in the terminal',
  D: 'ends input in the terminal (it closes a shell or an agent)',
  K: 'deletes to the end of the line in the terminal',
  R: "searches the shell's history",
  Z: 'suspends the program in the terminal',
  L: 'clears the terminal',
  A: 'moves to the start of the line in the terminal',
  E: 'moves to the end of the line in the terminal',
  U: 'deletes the line in the terminal',
  W: 'deletes the word before the cursor in the terminal',
  P: "steps back through the shell's history",
  N: "steps forward through the shell's history",
  '[': 'is Escape in the terminal',
};

/** Why a key anywhere would take something the terminal, an agent CLI or the browser needs; null when it doesn't. */
function terminalClash(key: string, mac: boolean): string | null {
  const { mods, key: k } = parseCombo(key);
  const only = (...m: string[]) => mods.size === m.length && m.every((x) => mods.has(x as never));
  const shown = formatCombo(key, mac);
  if (only('Ctrl')) {
    const what = CONTROL_KEYS[k] ?? (/^[A-Z]$/.test(k) ? 'is a control key the terminal and agent CLIs use' : null);
    if (what) return `${shown} ${what}; the terminal won't get it.`;
    if (k === 'Tab' && !mac) return `${shown}: the browser keeps it in a tab, so it may never reach PDT.`;
  }
  if (only('Ctrl', 'Shift') && (k === 'C' || k === 'V')) return `${shown} copies or pastes in the terminal.`;
  if (only('Ctrl', 'Shift') && ['T', 'W', 'N', 'Q'].includes(k)) return `${shown}: the browser keeps it, so it may never reach PDT.`;
  if (only('Ctrl', 'Shift') && (k === 'I' || k === 'J')) return `${shown} opens the browser's developer tools.`;
  if (only('Alt') && ['B', 'F', 'D'].includes(k)) return `${shown} moves or deletes by word in the terminal.`;
  if (mac && only('Meta')) {
    if (['C', 'V', 'X', 'A', 'Z'].includes(k)) return `${shown} copies, pastes, cuts, selects all or undoes.`;
    if (['Q', 'W', 'T', 'N', 'R', 'L', 'H', 'M'].includes(k)) return `${shown}: macOS or the browser keeps it, so it may never reach PDT.`;
  }
  return null;
}

/** Why a key in the Inbox would take one an item answers with (Allow, Deny, a choice's number). */
function inboxClash(key: string): string | null {
  if (key === 'Y' || key === 'N') return `${key.toLowerCase()} allows or denies an item; it would do this instead.`;
  if (/^[0-9]$/.test(key)) return `${key} picks a question's answer; it would do this instead.`;
  if (key === 'Enter') return "Enter takes an item's main action; it would do this instead.";
  return null;
}

// Changing the keymap.

/** `o` with `t` given `key` (null: off). The default isn't kept as a change. */
export function withKey(o: KeymapOverrides, t: Target, key: string | null, mac: boolean): KeymapOverrides {
  if (t === 'prefix') return { ...o, prefix: key === null || key === DEFAULT_PREFIX ? null : key };
  const keys = { ...o.keys };
  if (key === defaultKey(t, mac)) delete keys[t.id];
  else keys[t.id] = key;
  return { ...o, keys };
}

/** `o` with `t` back to its default. */
export function withDefault(o: KeymapOverrides, t: Target): KeymapOverrides {
  if (t === 'prefix') return { ...o, prefix: null };
  const keys = { ...o.keys };
  delete keys[t.id];
  return { ...o, keys };
}

/** Whether `t`'s key is a change. */
export function isChanged(o: KeymapOverrides, t: Target): boolean {
  return t === 'prefix' ? o.prefix != null : t.id in o.keys;
}

/** Whether `other` can take `t`'s key in a swap (a chord's key can't be the prefix; no key can't be). */
export function canSwap(km: Keymap, t: Target, other: Target): boolean {
  const old = t === 'prefix' ? km.prefix : km.keys.get(t.id) ?? null;
  return old === null ? other !== 'prefix' : keyError(other, old) === null;
}

/** `t` takes `key` from `other`, which takes `t`'s key; null when it can't (`canSwap`). */
export function swapped(o: KeymapOverrides, km: Keymap, t: Target, key: string, other: Target): KeymapOverrides | null {
  if (!canSwap(km, t, other)) return null;
  const old = t === 'prefix' ? km.prefix : km.keys.get(t.id) ?? null;
  return withKey(withKey(o, other, old, km.mac), t, key, km.mac);
}
