import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { CLOSE_TAB_KEYS, closeTabKeyDown, tabIndexOf, tabListKeyDown } from './tabList';
import { TabClose } from './TabClose';

function Tabs({ disabled }: { disabled?: string }) {
  const [value, setValue] = useState('b');
  const ids = ['a', 'b', 'c', 'd'];
  return (
    <div role="tablist" aria-label="Sections" onKeyDown={tabListKeyDown}>
      {ids.map((id, i) => (
        <button
          key={id}
          type="button"
          role="tab"
          aria-selected={id === value}
          disabled={id === disabled}
          tabIndex={tabIndexOf(id === value, i, true)}
          onClick={() => setValue(id)}
        >
          {id}
        </button>
      ))}
      <input aria-label="Rename" />
    </div>
  );
}

const tab = (name: string) => screen.getByRole('tab', { name });

describe('tabListKeyDown', () => {
  it('moves focus and selection with the arrow keys, wrapping', () => {
    render(<Tabs />);
    tab('b').focus();
    fireEvent.keyDown(tab('b'), { key: 'ArrowRight' });
    expect(tab('c')).toHaveFocus();
    expect(tab('c')).toHaveAttribute('aria-selected', 'true');
    fireEvent.keyDown(tab('c'), { key: 'ArrowRight' });
    fireEvent.keyDown(tab('d'), { key: 'ArrowRight' });
    expect(tab('a')).toHaveFocus();
    fireEvent.keyDown(tab('a'), { key: 'ArrowLeft' });
    expect(tab('d')).toHaveAttribute('aria-selected', 'true');
  });

  it('goes to the ends with Home and End', () => {
    render(<Tabs />);
    fireEvent.keyDown(tab('b'), { key: 'End' });
    expect(tab('d')).toHaveFocus();
    fireEvent.keyDown(tab('d'), { key: 'Home' });
    expect(tab('a')).toHaveAttribute('aria-selected', 'true');
  });

  it('skips disabled tabs', () => {
    render(<Tabs disabled="c" />);
    fireEvent.keyDown(tab('b'), { key: 'ArrowRight' });
    expect(tab('d')).toHaveFocus();
  });

  it('leaves keys alone off a tab, and with a modifier', () => {
    render(<Tabs />);
    fireEvent.keyDown(screen.getByRole('textbox', { name: 'Rename' }), { key: 'ArrowRight' });
    fireEvent.keyDown(tab('b'), { key: 'ArrowRight', ctrlKey: true });
    expect(tab('b')).toHaveAttribute('aria-selected', 'true');
  });

  it('makes the selected tab the one Tab stop', () => {
    render(<Tabs />);
    expect(tab('b')).toHaveAttribute('tabindex', '0');
    expect(tab('a')).toHaveAttribute('tabindex', '-1');
    expect(tabIndexOf(false, 0, false)).toBe(0);
    expect(tabIndexOf(false, 1, false)).toBe(-1);
  });
});

function Closable({ ask = () => true }: { ask?: (id: string) => boolean }) {
  const [ids, setIds] = useState(['a', 'b', 'c']);
  const [value, setValue] = useState('b');
  const close = (id: string) => {
    if (!ask(id)) return;
    const at = ids.indexOf(id);
    const rest = ids.filter((x) => x !== id);
    setIds(rest);
    if (value === id) setValue(rest[at] ?? rest[at - 1] ?? '');
  };
  return (
    <div role="tablist" aria-label="Open" onKeyDown={tabListKeyDown}>
      {ids.map((id, i) => (
        <div key={id}>
          <button
            type="button"
            role="tab"
            aria-selected={id === value}
            aria-keyshortcuts={CLOSE_TAB_KEYS}
            tabIndex={tabIndexOf(id === value, i, ids.includes(value))}
            onKeyDown={closeTabKeyDown(() => close(id))}
            onClick={() => setValue(id)}
          >
            {id}
          </button>
          <TabClose title={id} onClose={() => close(id)} />
        </div>
      ))}
    </div>
  );
}

describe('closable tabs', () => {
  it('keeps the × out of the list and out of the Tab order', async () => {
    render(<><Closable /><button type="button">After</button></>);
    const list = screen.getByRole('tablist', { name: 'Open' });
    expect(screen.queryAllByRole('button', { name: /Close/ })).toEqual([]);
    expect([...list.querySelectorAll('[role="tab"]')]).toHaveLength(3);
    tab('b').focus();
    await userEvent.tab();
    expect(screen.getByRole('button', { name: 'After' })).toHaveFocus();
    await userEvent.click(screen.getByTitle('Close a'));
    expect(screen.queryByRole('tab', { name: 'a' })).toBeNull();
  });

  it('closes the focused tab with Delete or Backspace and focuses the one shown next', async () => {
    render(<Closable />);
    tab('b').focus();
    fireEvent.keyDown(tab('b'), { key: 'Delete' });
    await waitFor(() => expect(tab('c')).toHaveFocus());
    expect(screen.queryByRole('tab', { name: 'b' })).toBeNull();
    expect(tab('c')).toHaveAttribute('aria-selected', 'true');
    fireEvent.keyDown(tab('c'), { key: 'Backspace' });
    await waitFor(() => expect(tab('a')).toHaveFocus());
  });

  it('focuses the tab shown next after a confirm that hands focus back to the closed tab before it goes', async () => {
    // Like the workspace strip: selection moves at once, the closed tab's button stays until the next refresh.
    function Confirmed() {
      const [ids, setIds] = useState(['a', 'b', 'c']);
      const [value, setValue] = useState('b');
      const [asking, setAsking] = useState<null | ((ok: boolean) => void)>(null);
      const close = (id: string) =>
        new Promise<boolean>((resolve) => setAsking(() => resolve)).then((ok) => {
          setAsking(null);
          document.getElementById(`tab-${id}`)?.focus();
          if (!ok) return;
          setValue('c');
          setTimeout(() => setIds((x) => x.filter((y) => y !== id)), 50);
        });
      return (
        <>
          <div role="tablist" aria-label="Open" onKeyDown={tabListKeyDown}>
            {ids.map((id, i) => (
              <button key={id} id={`tab-${id}`} type="button" role="tab" aria-selected={id === value}
                tabIndex={tabIndexOf(id === value, i, true)} onKeyDown={closeTabKeyDown(() => close(id))}>
                {id}
              </button>
            ))}
          </div>
          {asking && <button type="button" autoFocus onClick={() => asking(true)}>Close and remove</button>}
        </>
      );
    }
    render(<Confirmed />);
    tab('b').focus();
    fireEvent.keyDown(tab('b'), { key: 'Delete' });
    await userEvent.click(await screen.findByRole('button', { name: 'Close and remove' }));
    await waitFor(() => expect(screen.queryByRole('tab', { name: 'b' })).toBeNull());
    await waitFor(() => expect(tab('c')).toHaveFocus());
  });

  it('leaves other keys, modified ones and a refused close alone', async () => {
    const ask = vi.fn(() => false);
    render(<Closable ask={ask} />);
    tab('b').focus();
    fireEvent.keyDown(tab('b'), { key: 'Delete', metaKey: true });
    fireEvent.keyDown(tab('b'), { key: 'x' });
    expect(ask).not.toHaveBeenCalled();
    fireEvent.keyDown(tab('b'), { key: 'Delete' });
    await waitFor(() => expect(ask).toHaveBeenCalledWith('b'));
    expect(tab('b')).toHaveFocus();
  });
});
