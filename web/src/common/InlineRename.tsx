import { useRef, useState } from 'react';
import { Input } from '@ui/Input';
import { useKeepFocus } from '@ui/lib/focusLost';

export interface InlineRenameProps {
  /** Accessible name ("Tab name", "Workspace name", "New workspace name"). */
  label: string;
  /** The current name ('' for a new one). */
  initial?: string;
  /** The text to start with, when not `initial` (e.g. what was typed before a failed save). */
  draft?: string;
  placeholder?: string;
  maxLength?: number;
  /** Called with the trimmed name on Enter or blur, when it is non-empty and differs from `initial`. */
  onCommit: (value: string) => void;
  /** Called on Escape, or when Enter/blur leaves nothing to save (empty or unchanged). */
  onCancel: () => void;
  /**
   * Where keyboard focus goes once the field has gone after Enter or Escape: what opened it (the pencil, the tab, the
   * row, the menu's button). Leaving it by clicking elsewhere keeps focus where the click put it.
   */
  returnFocus: () => HTMLElement | null | undefined;
  size?: 'sm' | 'md';
  className?: string;
}

/**
 * A text field that edits a name in place: focused with its text selected; Enter or blur commits, Escape cancels.
 * Finishes once (blur after Enter does nothing). Finished by keyboard, focus goes to `returnFocus` once the caller has
 * taken the field away.
 */
export function InlineRename({ label, initial = '', draft, placeholder, maxLength = 100, onCommit, onCancel, returnFocus, size = 'sm', className }: InlineRenameProps) {
  const [value, setValue] = useState(draft ?? initial);
  const done = useRef(false);
  const keep = useKeepFocus();
  const finish = (save: boolean, from?: Element) => {
    if (done.current) return;
    done.current = true;
    if (from) keep(from, returnFocus);
    const v = value.trim();
    if (save && v && v !== initial) onCommit(v);
    else onCancel();
  };
  return (
    <Input
      autoFocus
      aria-label={label}
      value={value}
      placeholder={placeholder}
      maxLength={maxLength}
      autoComplete="off"
      size={size}
      onChange={(e) => setValue(e.target.value)}
      onFocus={(e) => e.currentTarget.select()}
      onBlur={() => finish(true)}
      onKeyDown={(e) => {
        if (e.key === 'Enter') {
          e.preventDefault();
          finish(true, e.currentTarget);
        } else if (e.key === 'Escape') {
          e.preventDefault();
          e.stopPropagation();
          finish(false, e.currentTarget);
        }
      }}
      className={className}
    />
  );
}
