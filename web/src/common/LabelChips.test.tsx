import { render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { LabelChips } from './LabelChips';

describe('LabelChips', () => {
  afterEach(() => vi.restoreAllMocks());

  it('fit shows the whole chips that fit, then +N naming the rest', () => {
    // Chips 60px wide with 4px gaps in an 80px row: the first fits, the second runs past the edge.
    const left = new Map([['agentic', 0], ['checkout', 64], ['ux', 128]]);
    vi.spyOn(HTMLElement.prototype, 'offsetTop', 'get').mockReturnValue(0);
    vi.spyOn(HTMLElement.prototype, 'offsetLeft', 'get').mockImplementation(function (this: HTMLElement) { return left.get(this.textContent ?? '') ?? 0; });
    vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(60);
    vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(80);
    render(<LabelChips labels={['agentic', 'checkout', 'ux']} fit />);
    expect(screen.getByText('agentic').closest('.invisible')).toBeNull();
    expect(screen.getByText('checkout').closest('.invisible')).not.toBeNull();
    expect(screen.getByText('+2')).toBeInTheDocument();
    expect(screen.getByLabelText('2 more labels: checkout, ux')).toHaveAttribute('title', 'checkout, ux');
  });

  it('fit shows every chip and no +N when they all fit', () => {
    render(<LabelChips labels={['agentic', 'ux']} fit />);
    expect(screen.queryByText(/^\+/)).toBeNull();
    expect(screen.getByText('ux').closest('.invisible')).toBeNull();
  });
});
