import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { Meter, ProgressBar } from './ProgressBar';

describe('ProgressBar and Meter', () => {
  it('names the bar and says how far along it is', () => {
    render(<ProgressBar label="Setup progress" value={3} max={5} tone="running" />);
    const bar = screen.getByRole('progressbar', { name: 'Setup progress' });
    expect(bar).toHaveAttribute('aria-valuenow', '3');
    expect(bar).toHaveAttribute('aria-valuemax', '5');
    const fill = bar.firstElementChild as HTMLElement;
    expect(fill.style.width).toBe('60%');
    expect(fill).toHaveClass('bg-running');
  });

  it('is a meter for a level, clamped to its track', () => {
    render(<Meter label="Disk used" value={120} max={100} tone="failed" />);
    const meter = screen.getByRole('meter', { name: 'Disk used' });
    expect((meter.firstElementChild as HTMLElement).style.width).toBe('100%');
  });
});
