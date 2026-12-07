import { useState } from 'react';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { GitBranch } from 'lucide-react';
import { Chip } from './Chip';
import { MenuButton } from './Menu';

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

  it('with onClick is a button, from the pointer and the keyboard', async () => {
    const onClick = vi.fn();
    render(<Chip onClick={onClick} title="Fix login" data-slot="ticket-key">PDT-42</Chip>);
    const button = screen.getByRole('button', { name: 'PDT-42' });
    expect(button).toHaveAttribute('data-slot', 'ticket-key');
    expect(button.className).toContain('touch-hit');
    await userEvent.click(button);
    await userEvent.tab();
    await userEvent.tab({ shift: true });
    expect(await screen.findByRole('tooltip')).toHaveTextContent('Fix login');
    await userEvent.keyboard('{Enter}');
    expect(onClick).toHaveBeenCalledTimes(2);
  });

  it("pressable opens a MenuButton's menu", async () => {
    const onSelect = vi.fn();
    render(
      <MenuButton label="Branch main" entries={() => [{ label: 'Copy branch name', onSelect }]}>
        <Chip pressable aria-label="Branch main">main</Chip>
      </MenuButton>,
    );
    await userEvent.click(screen.getByRole('button', { name: 'Branch main' }));
    await userEvent.click(await screen.findByRole('menuitem', { name: 'Copy branch name' }));
    expect(onSelect).toHaveBeenCalledOnce();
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
