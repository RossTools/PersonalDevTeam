import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { PathText, splitPath, tildePath } from './PathText';

afterEach(() => vi.unstubAllGlobals());

describe('PathText', () => {
  it('writes the home folder as ~ on macOS, Linux and Windows, and leaves other paths alone', () => {
    expect(tildePath('/Users/me/work/app')).toBe('~/work/app');
    expect(tildePath('/home/me/work/app')).toBe('~/work/app');
    expect(tildePath('C:\\Users\\me\\work\\app')).toBe('~\\work\\app');
    expect(tildePath('/Users/me')).toBe('~');
    expect(tildePath('/Users/menu-not-home/x')).toBe('~/x');
    expect(tildePath('/private/var/folders/xc/app')).toBe('/private/var/folders/xc/app');
    expect(tildePath('/Usersx/me/app')).toBe('/Usersx/me/app');
  });

  it('splits before the last part, with either separator', () => {
    expect(splitPath('~/work/app')).toEqual(['~/work', '/app']);
    expect(splitPath('~/work/app/')).toEqual(['~/work', '/app/']);
    expect(splitPath('~\\work\\app')).toEqual(['~\\work', '\\app']);
    expect(splitPath('app')).toEqual(['', 'app']);
  });

  it('keeps the last part whole and cuts the folders, with the full path in the tooltip', () => {
    render(<PathText path="/Users/me/work/app/.worktrees/feature-login" />);
    const shown = screen.getByTitle('/Users/me/work/app/.worktrees/feature-login');
    expect(shown).toHaveTextContent('~/work/app/.worktrees/feature-login');
    expect(within(shown).getByText('/feature-login')).toHaveClass('shrink-0', 'max-w-full', 'truncate');
    expect(within(shown).getByText('~/work/app/.worktrees')).toHaveClass('truncate');
    expect(screen.queryByRole('button')).not.toBeInTheDocument();
  });

  it('copies the full path', async () => {
    const writeText = vi.fn(() => Promise.resolve());
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    render(<PathText copy path="/Users/me/work/app" />);
    await userEvent.click(screen.getByRole('button', { name: 'Copy the path' }));
    expect(writeText).toHaveBeenCalledWith('/Users/me/work/app');
  });
});
