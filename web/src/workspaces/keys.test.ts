import { renderHook } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { actionFor, directActionFor, directKey, KEY_HELP, runPrefixKey, shortcutLabel, usePrefixKeys } from './keys';

const press = (key: string, init: KeyboardEventInit = {}) => {
  const e = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init });
  document.body.dispatchEvent(e);
  return e;
};

describe('prefix keys', () => {
  it('maps keys to actions', () => {
    expect(actionFor('c')).toEqual({ type: 'newTab' });
    expect(actionFor('3')).toEqual({ type: 'tab', index: 2 });
    expect(actionFor('0')).toBeNull();
    expect(actionFor('w')).toEqual({ type: 'switcher' });
    expect(actionFor('z')).toBeNull();
  });

  it('opens the command palette with k, and lists it in the help', () => {
    expect(actionFor('k')).toEqual({ type: 'palette' });
    expect(KEY_HELP.find(([k]) => k === 'k')?.[1]).toMatch(/Command palette/);
  });

  it('opens the backlog with l, and lists it in the help', () => {
    expect(actionFor('l')).toEqual({ type: 'backlog' });
    expect(KEY_HELP.find(([k]) => k === 'l')?.[1]).toMatch(/Tickets/);
  });

  it('opens the board with b, and lists it in the help', () => {
    expect(actionFor('b')).toEqual({ type: 'board' });
    expect(KEY_HELP.find(([k]) => k === 'b')?.[1]).toMatch(/board/);
    expect(actionFor('i')).toEqual({ type: 'inbox' });
    expect(KEY_HELP.find(([k]) => k === 'i')?.[1]).toMatch(/Inbox/);
  });

  it('opens the notes with o, and lists it in the help', () => {
    expect(actionFor('o')).toEqual({ type: 'notes' });
    expect(KEY_HELP.find(([k]) => k === 'o')?.[1]).toBe('Notes');
  });

  it('runs the action for the key after the prefix and hides both from the page', () => {
    const onAction = vi.fn();
    const seen = vi.fn();
    document.body.addEventListener('keydown', seen);
    renderHook(() => usePrefixKeys(onAction));
    expect(press(']', { ctrlKey: true }).defaultPrevented).toBe(true);
    press('Control');
    expect(press('n').defaultPrevented).toBe(true);
    expect(onAction).toHaveBeenCalledWith({ type: 'next' });
    expect(seen).not.toHaveBeenCalledWith(expect.objectContaining({ key: 'n' }));
    // Without the prefix, keys pass through untouched.
    expect(press('n').defaultPrevented).toBe(false);
    expect(onAction).toHaveBeenCalledTimes(1);
    document.body.removeEventListener('keydown', seen);
  });

  it('lets a second prefix through to the terminal, and swallows unbound keys', () => {
    const onAction = vi.fn();
    renderHook(() => usePrefixKeys(onAction));
    press(']', { ctrlKey: true });
    expect(press(']', { ctrlKey: true }).defaultPrevented).toBe(false);
    press(']', { ctrlKey: true });
    expect(press('z').defaultPrevented).toBe(true);
    expect(onAction).not.toHaveBeenCalled();
  });

  it('runs a shortcut by key for the key bar, while the hook is mounted', () => {
    const onAction = vi.fn();
    const { unmount } = renderHook(() => usePrefixKeys(onAction));
    expect(runPrefixKey('n')).toBe(true);
    expect(onAction).toHaveBeenCalledWith({ type: 'next' });
    expect(runPrefixKey('z')).toBe(false);
    unmount();
    expect(runPrefixKey('n')).toBe(false);
    expect(onAction).toHaveBeenCalledTimes(1);
  });
});

const ev = (key: string, init: KeyboardEventInit = {}) => new KeyboardEvent('keydown', { key, ctrlKey: true, shiftKey: true, ...init });

describe('one-step keys', () => {
  it('maps Ctrl+Shift+ a key to its action', () => {
    expect(directActionFor(ev('P', { code: 'KeyP' }))).toEqual({ type: 'palette' });
    expect(directActionFor(ev('O', { code: 'KeyO' }))).toEqual({ type: 'newTab' });
    expect(directActionFor(ev('X', { code: 'KeyX' }))).toEqual({ type: 'close' });
    expect(directActionFor(ev('}', { code: 'BracketRight' }))).toEqual({ type: 'next' });
    expect(directActionFor(ev('{', { code: 'BracketLeft' }))).toEqual({ type: 'prev' });
    expect(directActionFor(ev('Tab', { code: 'Tab', shiftKey: false }))).toEqual({ type: 'next' });
    expect(directActionFor(ev('Tab', { code: 'Tab' }))).toEqual({ type: 'prev' });
    expect(directActionFor(ev('A', { code: 'KeyA' }))).toEqual({ type: 'needsYou' });
    expect(directActionFor(ev('E', { code: 'KeyE' }))).toEqual({ type: 'inbox' });
    expect(directActionFor(ev('M', { code: 'KeyM' }))).toEqual({ type: 'pm' });
    expect(directActionFor(ev('D', { code: 'KeyD' }))).toEqual({ type: 'todos' });
  });

  it('leaves the terminal its keys: plain Ctrl+letter, Ctrl+K, copy and paste, and AltGr', () => {
    expect(directActionFor(ev('p', { code: 'KeyP', shiftKey: false }))).toBeNull();
    expect(directActionFor(ev('k', { code: 'KeyK', shiftKey: false }))).toBeNull();
    expect(directActionFor(ev('K', { code: 'KeyK' }))).toBeNull();
    expect(directActionFor(ev('C', { code: 'KeyC' }))).toBeNull();
    expect(directActionFor(ev('V', { code: 'KeyV' }))).toBeNull();
    expect(directActionFor(ev('P', { code: 'KeyP', altKey: true }))).toBeNull();
    expect(directActionFor(ev('P', { code: 'KeyP', ctrlKey: false }))).toBeNull();
    expect(directActionFor(ev('P', { code: 'KeyP', metaKey: true }))).toBeNull();
  });

  it('goes by the letter typed, and by the physical key on a non-Latin layout', () => {
    // Dvorak: the key typed wins over where it sits.
    expect(directActionFor(ev('P', { code: 'KeyR' }))).toEqual({ type: 'palette' });
    // Russian: З sits on P.
    expect(directActionFor(ev('З', { code: 'KeyP' }))).toEqual({ type: 'palette' });
  });

  it('labels actions with their one-step key, else the chord', () => {
    expect(directKey('palette')).toBe('Ctrl+Shift+P');
    expect(shortcutLabel('close', 'x')).toBe('Ctrl+Shift+X');
    expect(shortcutLabel('rename', 'r')).toBe('Ctrl+] r');
    expect(KEY_HELP.find(([k]) => k === 'k')?.[2]).toMatch(/Ctrl\+Shift\+P/);
    expect(KEY_HELP.find(([k]) => k === 'x')?.[2]).toBe('Ctrl+Shift+X');
  });

  it('runs on the window before the focused element sees the key', () => {
    const onAction = vi.fn();
    const terminal = document.createElement('textarea');
    document.body.append(terminal);
    const seen = vi.fn();
    terminal.addEventListener('keydown', seen);
    renderHook(() => usePrefixKeys(onAction));
    const e = new KeyboardEvent('keydown', { key: 'P', code: 'KeyP', ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true });
    terminal.dispatchEvent(e);
    expect(e.defaultPrevented).toBe(true);
    expect(onAction).toHaveBeenCalledWith({ type: 'palette' });
    expect(seen).not.toHaveBeenCalled();
    // Plain Ctrl+P still reaches the terminal.
    const plain = new KeyboardEvent('keydown', { key: 'p', code: 'KeyP', ctrlKey: true, bubbles: true, cancelable: true });
    terminal.dispatchEvent(plain);
    expect(plain.defaultPrevented).toBe(false);
    expect(seen).toHaveBeenCalledTimes(1);
    terminal.remove();
  });

  it('keeps the Ctrl+] chords: Ctrl+Shift+] is next tab, not the prefix', () => {
    const onAction = vi.fn();
    renderHook(() => usePrefixKeys(onAction));
    press('}', { code: 'BracketRight', ctrlKey: true, shiftKey: true });
    expect(onAction).toHaveBeenLastCalledWith({ type: 'next' });
    // Not armed: the next key passes through.
    expect(press('x').defaultPrevented).toBe(false);
    press(']', { code: 'BracketRight', ctrlKey: true });
    press('x');
    expect(onAction).toHaveBeenLastCalledWith({ type: 'close' });
    // After the prefix, a one-step key is just an unbound key.
    press(']', { code: 'BracketRight', ctrlKey: true });
    expect(press('P', { code: 'KeyP', ctrlKey: true, shiftKey: true }).defaultPrevented).toBe(true);
    expect(onAction).toHaveBeenCalledTimes(2);
  });

  it('runs close and new tab once while held, but keeps stepping through tabs', () => {
    const onAction = vi.fn();
    renderHook(() => usePrefixKeys(onAction));
    const held = (key: string, code: string, shiftKey = true) => {
      press(key, { code, ctrlKey: true, shiftKey });
      return [1, 2, 3].map(() => press(key, { code, ctrlKey: true, shiftKey, repeat: true }).defaultPrevented);
    };
    // The repeats are still hidden from the terminal.
    expect(held('X', 'KeyX')).toEqual([true, true, true]);
    expect(held('O', 'KeyO')).toEqual([true, true, true]);
    expect(onAction.mock.calls).toEqual([[{ type: 'close' }], [{ type: 'newTab' }]]);
    onAction.mockClear();
    held('}', 'BracketRight');
    held('Tab', 'Tab', false);
    expect(onAction).toHaveBeenCalledTimes(8);
  });
});
