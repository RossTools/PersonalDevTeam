import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { DraftSaveStatus } from './DraftSaveStatus';

describe('DraftSaveStatus', () => {
  it('says Saving… while pending or saving, and Saved with when once saved', () => {
    const { rerender } = render(<DraftSaveStatus state="pending" />);
    expect(screen.getByRole('status')).toHaveTextContent('Saving…');
    rerender(<DraftSaveStatus state="saving" />);
    expect(screen.getByRole('status')).toHaveTextContent('Saving…');
    rerender(<DraftSaveStatus state="saved" savedAt={Date.now() - 5 * 60_000} />);
    expect(screen.getByRole('status')).toHaveTextContent(/^Saved$/);
    expect(screen.getByText(/edited/)).toHaveTextContent('5m ago');
  });

  it('says nothing for a draft never saved', () => {
    render(<DraftSaveStatus state="saved" savedAt={null} />);
    expect(screen.getByRole('status')).toBeEmptyDOMElement();
  });

  it('a failed save says Not saved, with Retry only when given', async () => {
    const retry = vi.fn();
    const { rerender } = render(<DraftSaveStatus state="error" onRetry={retry} />);
    expect(screen.getByRole('status')).toHaveTextContent('Not saved');
    await userEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(retry).toHaveBeenCalledOnce();
    rerender(<DraftSaveStatus state="error" />);
    expect(screen.queryByRole('button', { name: 'Retry' })).not.toBeInTheDocument();
  });
});
