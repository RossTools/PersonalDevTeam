import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { PillStrip } from './PillStrip';

const options = [
  { value: 'todo', label: 'To do', count: 2 },
  { value: 'doing', label: 'In progress', count: 1 },
  { value: 'done', label: 'Done' },
];

function Host({ onChange }: { onChange: (v: string) => void }) {
  const [v, setV] = useState('todo');
  return <PillStrip aria-label="Board column" options={options} value={v} onChange={(next) => { setV(next); onChange(next); }} />;
}

describe('PillStrip', () => {
  it('is a single-selection group; a count joins the name', () => {
    render(<Host onChange={() => {}} />);
    expect(screen.getByRole('radiogroup', { name: 'Board column' })).toBeInTheDocument();
    expect(screen.getByRole('radio', { name: 'To do (2)' })).toBeChecked();
    expect(screen.getByRole('radio', { name: 'In progress (1)' })).not.toBeChecked();
    expect(screen.getByRole('radio', { name: 'Done' })).toBeInTheDocument();
  });

  it('click selects; clicking the selected one keeps it', async () => {
    const onChange = vi.fn();
    render(<Host onChange={onChange} />);
    await userEvent.click(screen.getByRole('radio', { name: 'Done' }));
    expect(onChange).toHaveBeenLastCalledWith('done');
    await userEvent.click(screen.getByRole('radio', { name: 'Done' }));
    expect(screen.getByRole('radio', { name: 'Done' })).toBeChecked();
    expect(onChange).toHaveBeenCalledTimes(1);
  });

  it('one tab stop; arrow keys move focus, Space selects', async () => {
    const onChange = vi.fn();
    render(<><Host onChange={onChange} /><button>after</button></>);
    await userEvent.tab();
    expect(screen.getByRole('radio', { name: 'To do (2)' })).toHaveFocus();
    await userEvent.keyboard('{ArrowRight}');
    expect(screen.getByRole('radio', { name: 'In progress (1)' })).toHaveFocus();
    await userEvent.keyboard(' ');
    expect(onChange).toHaveBeenLastCalledWith('doing');
    await userEvent.tab();
    expect(screen.getByRole('button', { name: 'after' })).toHaveFocus();
  });

  it('keeps the selected pill in view', async () => {
    const scroll = vi.fn();
    const was = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = scroll;
    try {
      render(<Host onChange={() => {}} />);
      await userEvent.click(screen.getByRole('radio', { name: 'Done' }));
      expect(scroll.mock.contexts.at(-1)).toBe(screen.getByRole('radio', { name: 'Done' }));
    } finally {
      HTMLElement.prototype.scrollIntoView = was;
    }
  });

  it('hands its strip to `ref`', () => {
    let el: HTMLDivElement | null = null;
    render(<PillStrip ref={(e) => { el = e; }} aria-label="Pick" options={options} value="todo" onChange={() => {}} />);
    expect(el).toBe(screen.getByRole('radiogroup', { name: 'Pick' }));
  });
});
