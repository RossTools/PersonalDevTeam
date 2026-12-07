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

const esc = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
/** A shortcut's row: `how` is "after the prefix", "anywhere" or "in the Inbox". */
const row = (name: string, how = 'after the prefix') => {
  const full = name === 'Prefix' ? name : `${name} (${how})`;
  return screen.getByRole('button', { name: new RegExp(`^(Record|Stop recording) ${esc(full)}$`) }).closest('li')!;
};
const record = (name: string, how = 'after the prefix') => userEvent.click(screen.getByRole('button', { name: `Record ${name} (${how})` }));
const press = (key: string, init: KeyboardEventInit = {}) => fireEvent.keyDown(window, { key, ...init });

describe('KeymapEditor', () => {
  it('records the next key pressed and saves it at once', async () => {
    render(<Harness />);
    expect(within(row('Rename the tab')).getByText('Ctrl+] r')).toBeInTheDocument();
    await record('Rename the tab');
    expect(isRecording()).toBe(true);
    expect(within(row('Rename the tab')).getByText(/Press the new key/)).toBeInTheDocument();
    press('Shift', { shiftKey: true });
    press('e');
    expect(isRecording()).toBe(false);
    expect(saved).toEqual([{ prefix: null, keys: { 'tab.rename.chord': 'e' } }]);
    expect(within(row('Rename the tab')).getByText('Ctrl+] e')).toBeInTheDocument();
    expect(within(row('Rename the tab')).getByText('Changed')).toBeInTheDocument();
  });

  it('cancels on Esc', async () => {
    render(<Harness />);
    await record('Rename the tab');
    press('Escape');
    expect(isRecording()).toBe(false);
    expect(saved).toEqual([]);
    expect(within(row('Rename the tab')).getByText('Ctrl+] r')).toBeInTheDocument();
  });

  it('shows a conflict inline, and swaps or cancels', async () => {
    render(<Harness />);
    await record('Rename the tab');
    press('x');
    const alert = within(row('Rename the tab')).getByRole('status');
    expect(alert).toHaveTextContent('Ctrl+] x is already “Close the tab (stops its session or run)”');
    expect(saved).toEqual([]);
    await userEvent.click(within(alert).getByRole('button', { name: 'Cancel' }));
    expect(within(row('Rename the tab')).queryByRole('status')).toBeNull();
    expect(saved).toEqual([]);

    await record('Rename the tab');
    press('x');
    await userEvent.click(within(row('Rename the tab')).getByRole('button', { name: 'Swap' }));
    expect(saved).toEqual([{ prefix: null, keys: { 'tab.rename.chord': 'x', 'tab.close.chord': 'r' } }]);
  });

  it('warns of a key the terminal needs before using it', async () => {
    render(<Harness />);
    await record('New tab', 'anywhere');
    press('c', { code: 'KeyC', ctrlKey: true });
    const alert = within(row('New tab', 'anywhere')).getByRole('status');
    expect(alert).toHaveTextContent('Ctrl+C interrupts the program in the terminal');
    expect(saved).toEqual([]);
    await userEvent.click(within(alert).getByRole('button', { name: 'Use anyway' }));
    expect(saved).toEqual([{ prefix: null, keys: { 'tab.new': 'Ctrl+C' } }]);
  });

  it('refuses a one-step key without a modifier', async () => {
    render(<Harness />);
    await record('New tab', 'anywhere');
    press('q', { code: 'KeyQ' });
    expect(within(row('New tab', 'anywhere')).getByRole('alert')).toHaveTextContent("Q can't be used");
    expect(within(row('New tab', 'anywhere')).queryByRole('button', { name: 'Use anyway' })).toBeNull();
    expect(saved).toEqual([]);
  });

  it('turns a shortcut off, resets it, and resets them all', async () => {
    render(<Harness start={{ prefix: 'Ctrl+B', keys: { 'tab.close': 'Ctrl+Shift+Q' } }} />);
    expect(within(row('Prefix')).getByText('Ctrl+B')).toBeInTheDocument();
    expect(within(row('Rename the tab')).getByText('Ctrl+B r')).toBeInTheDocument();
    await userEvent.click(within(row('Notes')).getByRole('button', { name: 'More for Notes (after the prefix)' }));
    await userEvent.click(await screen.findByRole('menuitem', { name: /Turn off/ }));
    expect(within(row('Notes')).getByText('Off')).toBeInTheDocument();
    await userEvent.click(within(row('Notes')).getByRole('button', { name: 'More for Notes (after the prefix)' }));
    await userEvent.click(await screen.findByRole('menuitem', { name: /Reset to default/ }));
    expect(within(row('Notes')).getByText('Ctrl+B o')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Reset all…' }));
    await userEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Reset all' }));
    expect(saved.at(-1)).toEqual({ prefix: null, keys: {} });
    expect(within(row('Prefix')).getByText('Ctrl+]')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Reset all…' })).toBeDisabled();
  });

  it('asks to swap or cancel when a reset would give a shortcut a key another has', async () => {
    // New tab took Close's Ctrl+Shift+X in a swap; Close got Ctrl+Shift+O.
    render(<Harness start={{ prefix: null, keys: { 'tab.new': 'Ctrl+Shift+X', 'tab.close': 'Ctrl+Shift+O' } }} />);
    const close = () => row('Close the tab (stops its session or run)', 'anywhere');
    await userEvent.click(within(close()).getByRole('button', { name: /^More for Close the tab/ }));
    await userEvent.click(await screen.findByRole('menuitem', { name: /Reset to default/ }));
    expect(within(close()).getByRole('status')).toHaveTextContent('Ctrl+Shift+X is already “New tab”');
    expect(saved).toEqual([]);
    await userEvent.click(within(close()).getByRole('button', { name: 'Swap' }));
    expect(saved).toEqual([{ prefix: null, keys: {} }]);
  });

  it('flags two shortcuts that share a key', () => {
    // A key set before a new default took it.
    render(<Harness start={{ prefix: null, keys: { 'tab.new': 'Ctrl+Shift+X' } }} />);
    expect(within(row('New tab', 'anywhere')).getByRole('status')).toHaveTextContent('Ctrl+Shift+X is also “Close the tab (stops its session or run)”');
    expect(within(row('Close the tab (stops its session or run)', 'anywhere')).getByRole('status')).toHaveTextContent('Ctrl+Shift+X is also “New tab”');
    expect(within(row('Rename the tab')).queryByRole('status')).toBeNull();
  });

  it('ignores ids no shortcut has and keys no press can be, and drops them on the next save', async () => {
    render(<Harness start={{ prefix: 'Ctrl+k', keys: { 'gone.action': 'Ctrl+Shift+L', 'tab.close': 'garbage!!' } }} />);
    expect(screen.getByRole('button', { name: 'Reset all…' })).toBeDisabled();
    expect(within(row('Close the tab (stops its session or run)', 'anywhere')).getByText('Ctrl+Shift+X')).toBeInTheDocument();
    expect(within(row('Close the tab (stops its session or run)', 'anywhere')).queryByText('Changed')).toBeNull();
    await record('Rename the tab');
    press('e');
    expect(saved).toEqual([{ prefix: null, keys: { 'tab.rename.chord': 'e' } }]);
  });

  it('filters by name, group or key', async () => {
    render(<Harness />);
    await userEvent.type(screen.getByRole('searchbox', { name: 'Search shortcuts' }), 'ctrl+shift+e');
    expect(screen.getByRole('button', { name: 'Record Inbox (anywhere)' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Record Notes (after the prefix)' })).toBeNull();
    await userEvent.clear(screen.getByRole('searchbox', { name: 'Search shortcuts' }));
    await userEvent.type(screen.getByRole('searchbox', { name: 'Search shortcuts' }), 'nothing like it');
    expect(screen.getByText(/No shortcuts match/)).toBeInTheDocument();
  });
});
