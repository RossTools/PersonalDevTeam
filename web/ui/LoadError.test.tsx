import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { LoadError } from './LoadError';

describe('LoadError', () => {
  it('renders nothing without an error', () => {
    const { container } = render(<LoadError what="Notes" error={null} />);
    expect(container).toBeEmptyDOMElement();
  });

  it('says what could not be loaded and why, with Retry when given', async () => {
    const retry = vi.fn();
    render(<LoadError what="Secrets" error={new Error('Gone')} onRetry={retry} />);
    expect(screen.getByRole('alert')).toHaveTextContent('Secrets could not be loaded: Gone');
    await userEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(retry).toHaveBeenCalled();
  });

  it('has no Retry without onRetry, and a generic reason for an unknown error', () => {
    render(<LoadError what="The run" error={{}} />);
    expect(screen.getByRole('alert')).toHaveTextContent('The run could not be loaded: Something went wrong');
    expect(screen.queryByRole('button')).toBeNull();
  });
});
