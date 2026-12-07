import { fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { KeymapOverrides } from '../api/gen/KeymapOverrides';
import { isRecording, NO_CHANGES } from './keymap';
import { KeymapEditor } from './KeymapEditor';

let saved: KeymapOverrides[] = [];

function Harness({ start = NO_CHANGES }: { start?: KeymapOverrides }) {
  const [o, setO] = useState(start);
  return <KeymapEditor mac={false} overrides={o} onChange={(n) => { saved.push(n); setO(n); }} />;
}

afterEach(() => { saved = []; });

/** An action's row: every key it has, in one place. */
const row = (label: string) => screen.getByRole('listitem', { name: label });
/** A key's chip (click it to record another), as "<key>, change <action> (<how>)". */
const chip = (key: string, name: string, how = 'after the prefix') => screen.getByRole('button', { name: `${key}, change ${name} (${how})` });
const record = (key: string, name: string, how = 'after the prefix') => userEvent.click(chip(key, name, how));
const press = (key: string, init: KeyboardEventInit = {}) => fireEvent.keyDown(window, { key, ...init });

describe('KeymapEditor', () => {
  it('lists each action once, its keys side by side', () => {
    render(<Harness />);
    expect(screen.getAllByRole('listitem', { name: 'New tab' })).toHaveLength(1);
    expect(screen.getAllByRole('listitem', { name: 'Next tab' })).toHaveLength(1);
    const next = within(row('Next tab'));
    expect(next.getByRole('button', { name: 'Ctrl+Shift+], change Next tab (anywhere)' })).toBeInTheDocument();
    expect(next.getByRole('button', { name: 'Ctrl+Tab, change Next tab (anywhere)' })).toBeInTheDocument();
    expect(next.getByRole('button', { name: 'n, change Next tab (after the prefix)' })).toBeInTheDocument();
    expect(screen.queryByText(/second key/)).toBeNull();
    // Go to tab 1–9 is one row of nine keys.
    expect(screen.queryByRole('listitem', { name: 'Go to tab 3' })).toBeNull();
    expect(within(row('Go to tab 1–9')).getAllByRole('button', { name: /^\d, change Go to tab \d/ })).toHaveLength(9);
    // A Mac's second key (⌘K) is off elsewhere: a + adds it.
    expect(within(row('Command palette')).getByRole('button', { name: 'Add a key: Command palette (anywhere)' })).toBeInTheDocument();
    // An action with no key in a column says so.
    expect(within(row('Rename the tab')).getByLabelText('No key anywhere')).toBeInTheDocument();
  });

  it('shows the keys on touch screens too (not the hint that hides there)', () => {
    render(<Harness />);
    expect(chip('Ctrl+Shift+O', 'New tab', 'anywhere').closest('[class*="pointer-coarse:hidden"]')).toBeNull();
    expect(within(row('Prefix')).getByText('Ctrl+]').closest('[class*="pointer-coarse:hidden"]')).toBeNull();
  });

  it('records the next key pressed and saves it at once', async () => {
    render(<Harness />);
    await record('r', 'Rename the tab');
    expect(isRecording()).toBe(true);
    expect(within(row('Rename the tab')).getByText(/Press a key/)).toBeInTheDocument();
    press('Shift', { shiftKey: true });
    press('e');
    expect(isRecording()).toBe(false);
    expect(saved).toEqual([{ prefix: null, keys: { 'tab.rename.chord': 'e' } }]);
    expect(chip('e', 'Rename the tab')).toBeInTheDocument();
    expect(within(row('Rename the tab')).getByText('Changed')).toBeInTheDocument();
  });

  it('tells a screen reader it waits for a key, and what the key did', async () => {
    render(<Harness />);
    // One status region, mounted before recording starts, whose words change.
    const said = screen.getAllByRole('status').find((s) => !s.closest('li'))!;
    expect(said).toHaveTextContent('');
    await record('r', 'Rename the tab');
    expect(said).toHaveTextContent('Press the new key for Rename the tab (after the prefix). Escape cancels.');
    expect(within(row('Rename the tab')).getByRole('button', { name: 'Stop recording Rename the tab (after the prefix)' })).not.toHaveAttribute('aria-live');
    press('e');
    expect(said).toHaveTextContent('Rename the tab (after the prefix) is now Ctrl+] e');
    await record('e', 'Rename the tab');
    press('x');
    expect(said).toHaveTextContent('Ctrl+] x is already “Close the tab (stops its session or run)”. Swap or cancel.');
    await record('e', 'Rename the tab');
    press('Escape');
    expect(said).toHaveTextContent('Cancelled. Rename the tab (after the prefix) stays Ctrl+] e');
  });

  it('cancels on Esc', async () => {
    render(<Harness />);
    await record('r', 'Rename the tab');
    press('Escape');
    expect(isRecording()).toBe(false);
    expect(saved).toEqual([]);
    expect(chip('r', 'Rename the tab')).toBeInTheDocument();
  });

  it('shows a conflict inline, and swaps or cancels', async () => {
    render(<Harness />);
    await record('r', 'Rename the tab');
    press('x');
    const alert = within(row('Rename the tab')).getByRole('status');
    expect(alert).toHaveTextContent('Ctrl+] x is already “Close the tab (stops its session or run)”');
    expect(saved).toEqual([]);
    await userEvent.click(within(alert).getByRole('button', { name: 'Cancel' }));
    expect(within(row('Rename the tab')).queryByRole('status')).toBeNull();
    expect(saved).toEqual([]);

    await record('r', 'Rename the tab');
    press('x');
    await userEvent.click(within(row('Rename the tab')).getByRole('button', { name: 'Swap' }));
    expect(saved).toEqual([{ prefix: null, keys: { 'tab.rename.chord': 'x', 'tab.close.chord': 'r' } }]);
  });

  it('warns of a key the terminal needs before using it', async () => {
    render(<Harness />);
    await record('Ctrl+Shift+O', 'New tab', 'anywhere');
    press('c', { code: 'KeyC', ctrlKey: true });
    const alert = within(row('New tab')).getByRole('status');
    expect(alert).toHaveTextContent('Ctrl+C interrupts the program in the terminal');
    expect(saved).toEqual([]);
    await userEvent.click(within(alert).getByRole('button', { name: 'Use anyway' }));
    expect(saved).toEqual([{ prefix: null, keys: { 'tab.new': 'Ctrl+C' } }]);
  });

  it('refuses a one-step key without a modifier', async () => {
    render(<Harness />);
    await record('Ctrl+Shift+O', 'New tab', 'anywhere');
    press('q', { code: 'KeyQ' });
    expect(within(row('New tab')).getByRole('alert')).toHaveTextContent("Q can't be used");
    expect(within(row('New tab')).queryByRole('button', { name: 'Use anyway' })).toBeNull();
    expect(saved).toEqual([]);
  });

  it('adds a key to a shortcut that is off', async () => {
    render(<Harness />);
    await userEvent.click(screen.getByRole('button', { name: 'Add a key: Command palette (anywhere)' }));
    press('j', { code: 'KeyJ', ctrlKey: true, altKey: true });
    expect(saved).toEqual([{ prefix: null, keys: { 'palette.mac': 'Ctrl+Alt+J' } }]);
    expect(chip('Ctrl+Alt+J', 'Command palette', 'anywhere')).toBeInTheDocument();
  });

  it('turns a key off, resets the row, and resets them all', async () => {
    render(<Harness start={{ prefix: 'Ctrl+B', keys: { 'tab.close': 'Ctrl+Shift+Q' } }} />);
    expect(within(row('Prefix')).getByText('Ctrl+B')).toBeInTheDocument();
    expect(screen.getAllByText('After Ctrl+B').length).toBeGreaterThan(0);
    await userEvent.click(within(row('Notes')).getByRole('button', { name: 'More for Notes' }));
    await userEvent.click(await screen.findByRole('menuitem', { name: /Turn off Ctrl\+B o/ }));
    expect(within(row('Notes')).getByRole('button', { name: 'Add a key: Notes (after the prefix)' })).toBeInTheDocument();
    await userEvent.click(within(row('Notes')).getByRole('button', { name: 'More for Notes' }));
    await userEvent.click(await screen.findByRole('menuitem', { name: /Reset to default/ }));
    expect(chip('o', 'Notes')).toBeInTheDocument();
    expect(screen.getAllByRole('status').find((s) => !s.closest('li'))).toHaveTextContent('Notes is back to its default keys');
    await userEvent.click(screen.getByRole('button', { name: 'Reset all…' }));
    await userEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Reset all' }));
    expect(saved.at(-1)).toEqual({ prefix: null, keys: {} });
    expect(within(row('Prefix')).getByText('Ctrl+]')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Reset all…' })).toBeDisabled();
  });

  it('asks to swap or cancel when a reset would give a shortcut a key another has', async () => {
    // New tab took Close's Ctrl+Shift+X in a swap; Close got Ctrl+Shift+O.
    render(<Harness start={{ prefix: null, keys: { 'tab.new': 'Ctrl+Shift+X', 'tab.close': 'Ctrl+Shift+O' } }} />);
    const close = () => row('Close the tab (stops its session or run)');
    await userEvent.click(within(close()).getByRole('button', { name: /^More for Close the tab/ }));
    await userEvent.click(await screen.findByRole('menuitem', { name: /Reset to default/ }));
    expect(within(close()).getByRole('status')).toHaveTextContent('Ctrl+Shift+X is already “New tab”');
    // A screen reader hears it too, from the editor's status (the alert is inserted with its text).
    const said = screen.getAllByRole('status').find((s) => !s.closest('li'))!;
    expect(said).toHaveTextContent('Ctrl+Shift+X is already “New tab”. Swap or cancel.');
    expect(saved).toEqual([]);
    await userEvent.click(within(close()).getByRole('button', { name: 'Swap' }));
    expect(saved).toEqual([{ prefix: null, keys: {} }]);
  });

  it('flags two shortcuts that share a key', () => {
    // A key set before a new default took it.
    render(<Harness start={{ prefix: null, keys: { 'tab.new': 'Ctrl+Shift+X' } }} />);
    expect(within(row('New tab')).getByRole('status')).toHaveTextContent('Ctrl+Shift+X is also “Close the tab (stops its session or run)”');
    expect(within(row('Close the tab (stops its session or run)')).getByRole('status')).toHaveTextContent('Ctrl+Shift+X is also “New tab”');
    expect(within(row('Rename the tab')).queryByRole('status')).toBeNull();
  });

  it('ignores ids no shortcut has and keys no press can be, and drops them on the next save', async () => {
    render(<Harness start={{ prefix: 'Ctrl+k', keys: { 'gone.action': 'Ctrl+Shift+L', 'tab.close': 'garbage!!' } }} />);
    expect(screen.getByRole('button', { name: 'Reset all…' })).toBeDisabled();
    expect(chip('Ctrl+Shift+X', 'Close the tab (stops its session or run)', 'anywhere')).toBeInTheDocument();
    expect(within(row('Close the tab (stops its session or run)')).queryByText('Changed')).toBeNull();
    await record('r', 'Rename the tab');
    press('e');
    expect(saved).toEqual([{ prefix: null, keys: { 'tab.rename.chord': 'e' } }]);
  });

  it('filters by name, group or key', async () => {
    render(<Harness />);
    await userEvent.type(screen.getByRole('searchbox', { name: 'Search shortcuts' }), 'ctrl+shift+e');
    expect(screen.getByRole('listitem', { name: 'Inbox' })).toBeInTheDocument();
    expect(screen.queryByRole('listitem', { name: 'Notes' })).toBeNull();
    await userEvent.clear(screen.getByRole('searchbox', { name: 'Search shortcuts' }));
    await userEvent.type(screen.getByRole('searchbox', { name: 'Search shortcuts' }), 'nothing like it');
    expect(screen.getByText(/No shortcuts match/)).toBeInTheDocument();
  });
});
