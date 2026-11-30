import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { UnseenDot } from './UnseenDot';

describe('UnseenDot', () => {
  it('is an accent dot named "unseen" by default', () => {
    render(<UnseenDot />);
    expect(screen.getByRole('img', { name: 'unseen' }).className).toContain('bg-primary');
  });

  it('takes its own name', () => {
    render(<UnseenDot label="New reply" />);
    expect(screen.getByRole('img', { name: 'New reply' })).toBeInTheDocument();
  });

  it('decorative hides it from assistive technology', () => {
    const { container } = render(<UnseenDot decorative />);
    expect(screen.queryByRole('img')).not.toBeInTheDocument();
    expect(container.firstElementChild).toHaveAttribute('aria-hidden', 'true');
  });
});
