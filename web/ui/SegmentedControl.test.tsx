import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { Field } from './Field';
import { SegmentedControl } from './SegmentedControl';

const options = [
  { value: 'folder', label: 'Folder' },
  { value: 'clone', label: 'Clone URL' },
  { value: 'other', label: 'Other', disabled: true },
] as const;

function Host({ onChange }: { onChange: (v: string) => void }) {
  const [v, setV] = useState<string>('folder');
  return (
    <SegmentedControl
      aria-label="Source"
      options={[...options]}
      value={v}
      onChange={(next) => {
        setV(next);
        onChange(next);
      }}
    />
  );
}

describe('SegmentedControl', () => {
  it('is a single-selection group with the value selected', () => {
    render(<Host onChange={() => {}} />);
    const group = screen.getByRole('radiogroup', { name: 'Source' });
    expect(group).toBeInTheDocument();
    expect(screen.getByRole('radio', { name: 'Folder' })).toBeChecked();
    expect(screen.getByRole('radio', { name: 'Clone URL' })).not.toBeChecked();
  });

  it('click selects; clicking the selected one keeps it', async () => {
    const onChange = vi.fn();
    render(<Host onChange={onChange} />);
    await userEvent.click(screen.getByRole('radio', { name: 'Clone URL' }));
    expect(onChange).toHaveBeenLastCalledWith('clone');
    expect(screen.getByRole('radio', { name: 'Clone URL' })).toBeChecked();
    await userEvent.click(screen.getByRole('radio', { name: 'Clone URL' }));
    expect(screen.getByRole('radio', { name: 'Clone URL' })).toBeChecked();
    expect(onChange).toHaveBeenCalledTimes(1);
  });

  it('one tab stop; arrow keys move focus, Space/Enter select', async () => {
    const onChange = vi.fn();
    render(
      <>
        <Host onChange={onChange} />
        <button>after</button>
      </>,
    );
    await userEvent.tab();
    expect(screen.getByRole('radio', { name: 'Folder' })).toHaveFocus();
    await userEvent.keyboard('{ArrowRight}');
    expect(screen.getByRole('radio', { name: 'Clone URL' })).toHaveFocus();
    await userEvent.keyboard(' ');
    expect(onChange).toHaveBeenLastCalledWith('clone');
    await userEvent.keyboard('{ArrowLeft}');
    expect(screen.getByRole('radio', { name: 'Folder' })).toHaveFocus();
    await userEvent.keyboard('{Enter}');
    expect(onChange).toHaveBeenLastCalledWith('folder');
    await userEvent.tab();
    expect(screen.getByRole('button', { name: 'after' })).toHaveFocus();
  });

  it('stacks its segments when vertical, moving with Up and Down', async () => {
    const onChange = vi.fn();
    render(<SegmentedControl aria-label="Source" orientation="vertical" options={[...options]} value="folder" onChange={onChange} />);
    expect(screen.getByRole('radiogroup', { name: 'Source' })).toHaveAttribute('data-orientation', 'vertical');
    await userEvent.tab();
    await userEvent.keyboard('{ArrowDown}');
    expect(screen.getByRole('radio', { name: 'Clone URL' })).toHaveFocus();
  });

  it('inside a Field, is named by its label and described by its hint', () => {
    render(
      <Field label="Who gets it" hint="Agents that start after you save.">
        <SegmentedControl options={[...options]} value="folder" onChange={() => {}} />
      </Field>,
    );
    const group = screen.getByRole('radiogroup', { name: 'Who gets it' });
    expect(group).toHaveAccessibleDescription('Agents that start after you save.');
  });

  it('keeps its own aria-label inside a Field', () => {
    render(
      <Field label="Ports">
        <SegmentedControl aria-label="Source" options={[...options]} value="folder" onChange={() => {}} />
      </Field>,
    );
    expect(screen.getByRole('radiogroup', { name: 'Source' })).toBeInTheDocument();
  });
});
