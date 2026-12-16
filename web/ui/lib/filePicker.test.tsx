import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { useFilePicker } from './filePicker';

function Picker({ onFiles }: { onFiles: (files: File[]) => void }) {
  const picker = useFilePicker({ accept: '.md', multiple: true, onFiles });
  return (
    <>
      {picker.input}
      <button type="button" onClick={picker.open}>Choose</button>
    </>
  );
}

describe('useFilePicker', () => {
  it('opens a hidden picker from a button and takes the same file twice', async () => {
    const onFiles = vi.fn();
    const { container } = render(<Picker onFiles={onFiles} />);
    const input = container.querySelector('input[type=file]') as HTMLInputElement;
    expect(input).not.toBeVisible();
    expect(input).toHaveAttribute('accept', '.md');
    const click = vi.spyOn(input, 'click');
    await userEvent.click(screen.getByRole('button', { name: 'Choose' }));
    expect(click).toHaveBeenCalled();
    const file = new File(['# hi'], 'a.md', { type: 'text/markdown' });
    await userEvent.upload(input, file);
    await userEvent.upload(input, file);
    expect(onFiles).toHaveBeenCalledTimes(2);
    expect(onFiles).toHaveBeenLastCalledWith([file]);
    expect(input.value).toBe('');
  });
});
