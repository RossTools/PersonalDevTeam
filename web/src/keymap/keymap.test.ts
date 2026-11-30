import { describe, expect, it } from 'vitest';
import { comboOf, formatCombo } from './combo';
import { checkKey, keyHelp, NO_CHANGES, resolve, shortcutById, swapped, withDefault, withKey } from './keymap';

const ev = (key: string, init: KeyboardEventInit = {}) => new KeyboardEvent('keydown', { key, ...init });
const km = resolve(NO_CHANGES, false);
const s = (id: string) => shortcutById(id)!;

describe('key combinations', () => {
  it('reads a press as typed, Shift back to its key, and the physical key on a non-Latin layout', () => {
    expect(comboOf(ev('P', { code: 'KeyP', ctrlKey: true, shiftKey: true }))).toBe('Ctrl+Shift+P');
    expect(comboOf(ev('}', { code: 'BracketRight', ctrlKey: true, shiftKey: true }))).toBe('Ctrl+Shift+]');
    expect(comboOf(ev('З', { code: 'KeyP', ctrlKey: true }))).toBe('Ctrl+P');
    expect(comboOf(ev(' ', { code: 'Space', altKey: true }))).toBe('Alt+Space');
    expect(comboOf(ev('Control', { code: 'ControlLeft', ctrlKey: true }))).toBeNull();
  });

  it('shows ⌘ and ⌥ on a Mac', () => {
    expect(formatCombo('Meta+K', true)).toBe('⌘K');
    expect(formatCombo('Alt+Meta+P', true)).toBe('⌥⌘P');
    expect(formatCombo('Ctrl+Shift+P', true)).toBe('Ctrl+Shift+P');
    expect(formatCombo('Meta+K', false)).toBe('Meta+K');
  });
});

describe('checking a new key', () => {
  it('finds the shortcut that has it, among chords or among one-step keys', () => {
    expect(checkKey(km, s('tab.rename.chord'), 'x')).toEqual([{ kind: 'conflict', with: s('tab.close.chord'), label: 'Close the tab (stops its session or run)' }]);
    // A chord's "p" and Ctrl+Shift+P are different keys.
    expect(checkKey(km, s('notes.chord'), 'P')).toEqual([]);
    expect(checkKey(km, s('notes.chord'), 'z')).toEqual([]);
    expect(checkKey(km, s('tab.close'), 'Ctrl+]')).toEqual([{ kind: 'conflict', with: 'prefix', label: 'the prefix' }]);
    expect(checkKey(km, 'prefix', 'Ctrl+Shift+P')).toContainEqual({ kind: 'conflict', with: s('palette'), label: 'Command palette' });
  });

  it("warns of keys the terminal, agent CLIs or the browser need", () => {
    for (const key of ['Ctrl+C', 'Ctrl+K', 'Ctrl+R', 'Ctrl+D', 'Ctrl+Shift+C', 'Ctrl+Shift+T', 'Alt+B']) {
      const issues = checkKey(km, s('tab.close'), key);
      expect(issues.map((i) => i.kind), key).toEqual(['warning']);
    }
    expect(checkKey(km, s('tab.close'), 'Ctrl+K')).toEqual([{ kind: 'warning', message: "Ctrl+K deletes to the end of the line in the terminal; the terminal won't get it." }]);
    expect(checkKey(km, 'prefix', 'Ctrl+C').map((i) => i.kind)).toEqual(['warning']);
    expect(checkKey(km, s('tab.close'), 'Ctrl+Shift+L')).toEqual([]);
    expect(checkKey(km, s('tab.close'), 'Ctrl+Shift+Q').map((i) => i.kind)).toEqual(['warning']);
    // A Mac's copy and paste.
    expect(checkKey(resolve(NO_CHANGES, true), s('tab.close'), 'Meta+C').map((i) => i.kind)).toEqual(['warning']);
  });

  it('refuses a one-step key or prefix without Ctrl, Alt or ⌘, and an Inbox key with one', () => {
    expect(checkKey(km, s('tab.close'), 'X').map((i) => i.kind)).toEqual(['error']);
    expect(checkKey(km, s('tab.close'), 'Shift+X').map((i) => i.kind)).toEqual(['error']);
    expect(checkKey(km, s('tab.close'), 'F7')).toEqual([]);
    expect(checkKey(km, 'prefix', 'F7').map((i) => i.kind)).toEqual(['error']);
    expect(checkKey(km, s('inbox.next'), 'Ctrl+J').map((i) => i.kind)).toEqual(['error']);
    expect(checkKey(km, s('inbox.next'), 'Y').map((i) => i.kind)).toEqual(['warning']);
  });
});

describe('changing keys', () => {
  it('keeps only changes, and a reset drops them', () => {
    const o = withKey(NO_CHANGES, s('tab.close'), 'Ctrl+Shift+Q', false);
    expect(o.keys).toEqual({ 'tab.close': 'Ctrl+Shift+Q' });
    expect(withKey(o, s('tab.close'), 'Ctrl+Shift+X', false).keys).toEqual({});
    expect(withDefault(withKey(o, s('notes.chord'), null, false), s('notes.chord')).keys).toEqual({ 'tab.close': 'Ctrl+Shift+Q' });
    expect(resolve(withKey(o, s('notes.chord'), null, false), false).keys.get('notes.chord')).toBeNull();
    expect(withKey(NO_CHANGES, 'prefix', 'Ctrl+]', false).prefix).toBeNull();
    expect(withDefault({ prefix: 'Ctrl+B', keys: {} }, 'prefix').prefix).toBeNull();
  });

  it('swaps keys with the shortcut that had it', () => {
    const o = swapped(NO_CHANGES, km, s('tab.rename.chord'), 'x', s('tab.close.chord'))!;
    const after = resolve(o, false);
    expect(after.keys.get('tab.rename.chord')).toBe('x');
    expect(after.keys.get('tab.close.chord')).toBe('r');
    // The prefix can't take a key without Ctrl (an Inbox key's "j").
    expect(swapped(NO_CHANGES, km, s('inbox.next'), 'Ctrl+]', 'prefix')).toBeNull();
  });

  it('lists the keys in force by group for the help', () => {
    const help = keyHelp(resolve(withKey(NO_CHANGES, s('notes.chord'), null, false), false));
    const goTo = help.find((g) => g.group === 'Go to')!.rows;
    expect(goTo.find((r) => r.label === 'Command palette')?.keys).toEqual(['Ctrl+Shift+P', 'Ctrl+] k']);
    expect(goTo.find((r) => r.label === 'Notes')).toBeUndefined();
    expect(help.find((g) => g.group === 'Inbox')!.rows[0]).toEqual({ label: 'Next item', keys: ['j'] });
    // The tab numbers are one row, until one of them changes.
    const tabs = (h: ReturnType<typeof keyHelp>) => h.find((g) => g.group === 'Tabs')!.rows.filter((r) => r.label.startsWith('Go to tab'));
    expect(tabs(help)).toEqual([{ label: 'Go to tab 1–9', keys: ['Ctrl+] 1–9'] }]);
    expect(tabs(keyHelp(resolve(withKey(NO_CHANGES, s('tab.go3.chord'), 'z', false), false)))).toHaveLength(9);
  });
});
