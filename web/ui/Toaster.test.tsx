import { act, fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Toaster, toast } from './Toaster';

afterEach(() => act(() => { toast.dismiss(); }));

describe('toast', () => {
  it('shows success, error and info messages', async () => {
    render(<Toaster />);
    act(() => {
      toast.success('Saved');
      toast.error('Could not stop the run');
      toast.info('Branch pushed');
    });
    expect(await screen.findByText('Saved')).toBeInTheDocument();
    expect(screen.getByText('Could not stop the run')).toBeInTheDocument();
    expect(screen.getByText('Branch pushed')).toBeInTheDocument();
  });

  it('runs the action', async () => {
    const onClick = vi.fn();
    render(<Toaster />);
    act(() => { toast.error('Push failed', { action: { label: 'Retry', onClick } }); });
    await userEvent.click(await screen.findByRole('button', { name: 'Retry' }));
    expect(onClick).toHaveBeenCalled();
  });

  it('sits on the toast layer', async () => {
    const { container } = render(<Toaster />);
    act(() => { toast.info('Hello'); });
    await screen.findByText('Hello');
    const ol = container.ownerDocument.querySelector<HTMLElement>('[data-sonner-toaster]')!;
    expect(ol.style.zIndex).toBe('var(--pdt-z-toast)');
  });

  it('sits above the bars at the bottom of a view on a desktop', async () => {
    const { container } = render(<Toaster />);
    act(() => { toast.info('Hello'); });
    await screen.findByText('Hello');
    const ol = container.ownerDocument.querySelector<HTMLElement>('[data-sonner-toaster]')!;
    expect(ol.style.getPropertyValue('--offset-bottom')).toBe('8rem');
  });

  describe('with an action', () => {
    afterEach(() => { vi.useRealTimers(); });
    const after = (ms: number) => act(() => { vi.advanceTimersByTime(ms); });
    // Sonner marks a dismissed toast on the next frame, then takes it away 200 ms later.
    const gone = (text: string) => {
      after(100);
      after(300);
      expect(screen.queryByText(text)).not.toBeInTheDocument();
    };

    it('stays at least 10 s, where one without stays the default 4 s', () => {
      vi.useFakeTimers();
      render(<Toaster />);
      act(() => {
        toast.success('Deleted filter Mine', { action: { label: 'Undo', onClick: () => {} } });
        toast.success('Saved');
      });
      after(5000);
      expect(screen.queryByText('Saved')).not.toBeInTheDocument();
      expect(screen.getByText('Deleted filter Mine')).toBeInTheDocument();
      after(4000);
      expect(screen.getByText('Deleted filter Mine')).toBeInTheDocument();
      after(1000);
      gone('Deleted filter Mine');
    });

    it('waits while focus is in it, and goes once focus leaves', () => {
      vi.useFakeTimers();
      render(<><button type="button">Elsewhere</button><Toaster /></>);
      act(() => { toast.success('Removed link Design', { action: { label: 'Undo', onClick: () => {} } }); });
      after(3000);
      act(() => { screen.getByRole('button', { name: 'Undo' }).focus(); });
      after(30_000);
      expect(screen.getByText('Removed link Design')).toBeInTheDocument();
      act(() => { screen.getByRole('button', { name: 'Elsewhere' }).focus(); });
      after(6000);
      expect(screen.getByText('Removed link Design')).toBeInTheDocument();
      after(1000);
      gone('Removed link Design');
    });

    it('runs again once the focused toast closes, with no blur (WebKit fires none when a focused button leaves the page)', () => {
      vi.useFakeTimers();
      render(<Toaster />);
      act(() => { toast.success('Removed link Design', { action: { label: 'Undo', onClick: () => {} } }); });
      after(1000);
      const undo = screen.getByRole('button', { name: 'Undo' });
      act(() => { undo.focus(); });
      // Undo pressed from the keyboard: its toast goes, and with it the focused button, without a blur.
      act(() => { toast.dismiss(); });
      gone('Removed link Design');
      act(() => { toast.success('Removed link Figma', { action: { label: 'Undo', onClick: () => {} } }); });
      after(9000);
      expect(screen.getByText('Removed link Figma')).toBeInTheDocument();
      after(1500);
      gone('Removed link Figma');
    });

    it('lets the other toasts run again once the focused one closes', async () => {
      vi.useFakeTimers();
      render(<Toaster />);
      let first: string | number = 0;
      act(() => {
        first = toast.success('Removed link Design', { action: { label: 'Undo', onClick: () => {} } });
        toast.success('Removed link Figma', { action: { label: 'Redo', onClick: () => {} } });
      });
      after(1000);
      act(() => { screen.getByRole('button', { name: 'Undo' }).focus(); });
      after(20_000);
      act(() => { toast.dismiss(first); });
      gone('Removed link Design');
      await act(async () => {});
      after(9000);
      gone('Removed link Figma');
    });

    it('waits while the pointer is over it', () => {
      vi.useFakeTimers();
      render(<Toaster />);
      act(() => { toast.success('Removed link Design', { action: { label: 'Undo', onClick: () => {} } }); });
      after(1000);
      fireEvent.pointerEnter(screen.getByText('Removed link Design'));
      after(30_000);
      expect(screen.getByText('Removed link Design')).toBeInTheDocument();
      fireEvent.pointerLeave(screen.getByText('Removed link Design'));
      after(8000);
      expect(screen.getByText('Removed link Design')).toBeInTheDocument();
      after(1000);
      gone('Removed link Design');
    });
  });
});
