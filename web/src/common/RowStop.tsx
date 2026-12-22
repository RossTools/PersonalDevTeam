import type { MouseEvent, ReactNode } from 'react';

const stop = (e: { stopPropagation: () => void }) => e.stopPropagation();

/**
 * Keeps keys, presses and clicks on what it wraps (an in-row text field, a ticket chip) away from the row or tab around
 * it (typeahead, selection, drag, open on double-click). `onClick` still runs, after the click is stopped.
 */
export function RowStop({ children, className = 'block', onClick, 'aria-hidden': ariaHidden }: {
  children: ReactNode;
  className?: string;
  onClick?: (e: MouseEvent) => void;
  'aria-hidden'?: boolean;
}) {
  return (
    <span
      aria-hidden={ariaHidden}
      className={className}
      onKeyDown={stop}
      onKeyUp={stop}
      onPointerDown={stop}
      onPointerUp={stop}
      onMouseDown={stop}
      onClick={(e) => { e.stopPropagation(); onClick?.(e); }}
      onDoubleClick={stop}
    >
      {children}
    </span>
  );
}
