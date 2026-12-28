import { act, render, screen, waitFor } from '@testing-library/react';
import { useState } from 'react';
import { describe, expect, it } from 'vitest';
import { itemInPlaceOf, useKeepFocus } from './focusLost';

/** Two rows; the stand-in for a confirm dialog that is closing takes the first away while it holds focus. */
function Rows() {
  const keep = useKeepFocus();
  const [rows, setRows] = useState(['a', 'b']);
  const [dialog, setDialog] = useState(true);
  return (
    <>
      <ul>
        {rows.map((r) => <li key={r} data-row={r}><button type="button">Edit {r}</button></li>)}
      </ul>
      {dialog && (
        <div data-exiting="true">
          <button
            type="button"
            onClick={() => {
              const li = document.querySelector('[data-row="a"]');
              keep(li, itemInPlaceOf(li));
              setRows(['b']);
            }}
          >
            Delete
          </button>
        </div>
      )}
      <button type="button" onClick={() => setDialog(false)}>Close dialog</button>
    </>
  );
}

describe('useKeepFocus', () => {
  it('waits for a closing dialog to let go of focus before moving it to the next row', async () => {
    render(<Rows />);
    const del = screen.getByRole('button', { name: 'Delete' });
    act(() => del.focus());
    act(() => del.click());
    // The row has gone while the dialog still holds focus: nothing moves yet.
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.queryByRole('button', { name: 'Edit a' })).toBeNull();
    expect(del).toHaveFocus();
    // The dialog unmounts and focus falls to the body: it goes on to the next row.
    act(() => screen.getByRole('button', { name: 'Close dialog' }).click());
    act(() => (document.activeElement as HTMLElement | null)?.blur());
    await waitFor(() => expect(screen.getByRole('button', { name: 'Edit b' })).toHaveFocus());
  });
});
