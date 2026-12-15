import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { TabClose } from './TabClose';

describe('TabClose', () => {
  it('closes on a click, and is neither a Tab stop nor announced', async () => {
    const onClose = vi.fn();
    render(<TabClose title="Spec" onClose={onClose} />);
    const x = screen.getByTitle('Close Spec');
    expect(x).toHaveAttribute('tabindex', '-1');
    expect(screen.queryByRole('button')).toBeNull();
    await userEvent.click(x);
    expect(onClose).toHaveBeenCalledOnce();
  });
});
