import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { SaveStatus } from './SaveStatus';

describe('SaveStatus', () => {
  it('shows nothing while idle or saving', () => {
    const { container, rerender } = render(<SaveStatus state={{ kind: 'idle' }} />);
    expect(container).toBeEmptyDOMElement();
    rerender(<SaveStatus state={{ kind: 'saving' }} />);
    expect(container).toBeEmptyDOMElement();
  });

  it('announces Saved as a status and an error as an alert', () => {
    const { rerender } = render(<SaveStatus state={{ kind: 'saved' }} />);
    expect(screen.getByRole('status')).toHaveTextContent('Saved');
    rerender(<SaveStatus state={{ kind: 'error', message: 'Not a branch name' }} />);
    expect(screen.getByRole('alert')).toHaveTextContent('Not a branch name');
  });
});
