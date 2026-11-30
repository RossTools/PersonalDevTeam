import { act, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { InstanceChip } from './InstanceChip';

describe('InstanceChip', () => {
  afterEach(() => vi.useRealTimers());

  it('names the instance, and says it is offline with when it was last seen', () => {
    const { rerender } = render(<InstanceChip instance={{ id: 'w', name: 'win-box', lastSeenAt: Date.now() - 1000 }} />);
    expect(screen.getByText('on win-box').closest('[title]')).toHaveAttribute('title', 'Runs on win-box · last seen just now');
    rerender(<InstanceChip instance={{ id: 'w', name: 'win-box', lastSeenAt: Date.now() - 5.5 * 60_000 }} />);
    expect(screen.getByText('on win-box · offline').closest('[title]')).toHaveAttribute('title', 'win-box is offline · last seen 5m ago');
    rerender(<InstanceChip instance={null} />);
    expect(screen.queryByText(/win-box/)).toBeNull();
  });

  it('goes offline as time passes, though its data stays the same', () => {
    vi.useFakeTimers();
    render(<InstanceChip instance={{ id: 'w', name: 'win-box', lastSeenAt: Date.now() }} />);
    expect(screen.getByText('on win-box')).toBeInTheDocument();
    act(() => vi.advanceTimersByTime(2 * 60_000));
    expect(screen.getByText('on win-box · offline').closest('[title]')).toHaveAttribute('title', 'win-box is offline · last seen 2m ago');
  });
});
