import { useState } from 'react';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { GitBranch } from 'lucide-react';
import { Chip } from './Chip';

describe('Chip', () => {
  it('is a mono neutral label', () => {
    render(<Chip icon={<GitBranch aria-hidden />}>main</Chip>);
    const chip = screen.getByText('main').parentElement!;
    expect(chip.tagName).toBe('SPAN');
    expect(chip.className).toContain('font-mono');
    expect(chip.querySelector('svg')).not.toBeNull();
  });

  it('with an external href is a link that opens in a new tab', () => {
    render(<Chip href="https://github.com/o/r/tree/main">main</Chip>);
    const link = screen.getByRole('link', { name: 'main' });
    expect(link).toHaveAttribute('href', 'https://github.com/o/r/tree/main');
    expect(link).toHaveAttribute('target', '_blank');
    expect(link).toHaveAttribute('rel', 'noreferrer');
  });

  it('as a link grows its hit area on touch screens', () => {
    render(<Chip href="/tickets/PDT-42">PDT-42</Chip>);
    expect(screen.getByRole('link', { name: 'PDT-42' }).className).toMatch(/\brelative\b.*\btouch-hit\b/);
  });

  it('internal links stay in the tab', () => {
    render(<Chip href="/tickets/PDT-42">PDT-42</Chip>);
    expect(screen.getByRole('link', { name: 'PDT-42' })).not.toHaveAttribute('target');
  });

  it('with onRemove has an × button named by removeLabel', async () => {
    const onRemove = vi.fn();
    render(<Chip onRemove={onRemove} removeLabel="Clear the filter Stage: Review">Stage: Review</Chip>);
    expect(screen.getByText('Stage: Review').className).toContain('truncate');
    await userEvent.click(screen.getByRole('button', { name: 'Clear the filter Stage: Review' }));
    expect(onRemove).toHaveBeenCalledOnce();
  });

  describe('once removed, hands focus on', () => {
    function Chips({ initial }: { initial: string[] }) {
      const [chips, setChips] = useState(initial);
      return (
        <div>
          <button type="button">Filter</button>
          {chips.map((c) => (
            <Chip key={c} onRemove={() => setChips((was) => was.filter((x) => x !== c))} removeLabel={`Clear ${c}`}>{c}</Chip>
          ))}
          <button type="button">Add</button>
        </div>
      );
    }

    it("to the next chip's ×", async () => {
      render(<Chips initial={['a', 'b', 'c']} />);
      await userEvent.click(screen.getByRole('button', { name: 'Clear b' }));
      await waitFor(() => expect(screen.getByRole('button', { name: 'Clear c' })).toHaveFocus());
    });

    it("to the one before's, when it was the last", async () => {
      render(<Chips initial={['a', 'b']} />);
      await userEvent.click(screen.getByRole('button', { name: 'Clear b' }));
      await waitFor(() => expect(screen.getByRole('button', { name: 'Clear a' })).toHaveFocus());
    });

    it('to the control beside it, when it was the only one', async () => {
      render(<Chips initial={['a']} />);
      await userEvent.click(screen.getByRole('button', { name: 'Clear a' }));
      await waitFor(() => expect(screen.getByRole('button', { name: 'Add' })).toHaveFocus());
    });
  });
});
