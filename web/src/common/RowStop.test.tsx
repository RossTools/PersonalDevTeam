import { fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { RowStop } from './RowStop';

describe('RowStop', () => {
  it('keeps keys, presses and clicks away from the row around it', async () => {
    const row = vi.fn();
    render(
      <div onKeyDown={row} onKeyUp={row} onPointerDown={row} onPointerUp={row} onMouseDown={row} onClick={row} onDoubleClick={row}>
        <RowStop><input aria-label="Name" /></RowStop>
      </div>,
    );
    const input = screen.getByRole('textbox', { name: 'Name' });
    await userEvent.dblClick(input);
    await userEvent.type(input, 'a');
    fireEvent.pointerUp(input);
    expect(row).not.toHaveBeenCalled();
  });

  it('still runs its own onClick', async () => {
    const click = vi.fn();
    const row = vi.fn();
    render(<div onClick={row}><RowStop onClick={click}>chip</RowStop></div>);
    await userEvent.click(screen.getByText('chip'));
    expect(click).toHaveBeenCalledTimes(1);
    expect(row).not.toHaveBeenCalled();
  });
});
