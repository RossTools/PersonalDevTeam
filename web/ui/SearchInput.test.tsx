import { useState } from 'react';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { SearchInput } from './SearchInput';

function Box({ slash = false, initial = '' }: { slash?: boolean; initial?: string }) {
  const [q, setQ] = useState(initial);
  return (
    <>
      <button type="button">Elsewhere</button>
      <SearchInput label="Search notes" value={q} onChange={setQ} slashToFocus={slash}
        trailing={<button type="button">Match case</button>} />
    </>
  );
}

describe('SearchInput', () => {
  it('is a labelled search landmark with its trailing controls, unless told not to be', () => {
    const { unmount } = render(<Box />);
    const landmark = screen.getByRole('search', { name: 'Search notes' });
    expect(landmark).toContainElement(screen.getByRole('searchbox', { name: 'Search notes' }));
    expect(landmark).toContainElement(screen.getByRole('button', { name: 'Match case' }));
    expect(screen.getByPlaceholderText('Search notes')).toBeInTheDocument();
    unmount();
    render(<SearchInput label="Search" value="" onChange={() => {}} landmark={false} />);
    expect(screen.queryByRole('search')).toBeNull();
  });

  it('reports typing and clears with the Clear button, keeping focus in the field', async () => {
    const onChange = vi.fn();
    const { rerender } = render(<SearchInput label="Search" value="" onChange={onChange} />);
    expect(screen.queryByRole('button', { name: 'Clear search' })).toBeNull();
    await userEvent.type(screen.getByRole('searchbox'), 'a');
    expect(onChange).toHaveBeenLastCalledWith('a');
    rerender(<SearchInput label="Search" value="abc" onChange={onChange} />);
    await userEvent.click(screen.getByRole('button', { name: 'Clear search' }));
    expect(onChange).toHaveBeenLastCalledWith('');
    expect(screen.getByRole('searchbox')).toHaveFocus();
  });

  it('Escape clears the text without reaching what is around it, then leaves the empty field', async () => {
    const outer = vi.fn();
    render(<div onKeyDown={(e) => outer(e.key)}><Box initial="abc" /></div>);
    const box = screen.getByRole('searchbox');
    box.focus();
    await userEvent.keyboard('{Escape}');
    expect(box).toHaveValue('');
    expect(box).toHaveFocus();
    expect(outer).not.toHaveBeenCalled();
    await userEvent.keyboard('{Escape}');
    expect(box).not.toHaveFocus();
  });

  it('focuses on / only with slashToFocus, and shows the / hint while empty', async () => {
    const { unmount } = render(<Box />);
    screen.getByRole('button', { name: 'Elsewhere' }).focus();
    await userEvent.keyboard('/');
    expect(screen.getByRole('searchbox')).not.toHaveFocus();
    expect(screen.queryByText('/')).toBeNull();
    unmount();
    render(<Box slash />);
    expect(screen.getByText('/')).toBeInTheDocument();
    screen.getByRole('button', { name: 'Elsewhere' }).focus();
    await userEvent.keyboard('/');
    expect(screen.getByRole('searchbox')).toHaveFocus();
    expect(screen.getByRole('searchbox')).toHaveValue('');
  });
});
