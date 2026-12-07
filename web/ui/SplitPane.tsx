import { useState, type ReactNode } from 'react';
import { cn } from './lib/utils';
import { ResizeDivider } from './SidePanel';

export interface SplitPaneProps {
  /** Remembers the size per browser under this id. */
  id: string;
  /** The left pane, whose width the divider sets. */
  start: ReactNode;
  end: ReactNode;
  /** The start pane's width in px. */
  defaultSize?: number;
  min?: number;
  max?: number;
  /** The divider's accessible name. */
  label?: string;
  /** Hides the start pane and the divider; `end` stays mounted where it is (its scroll and state are kept). */
  hideStart?: boolean;
  className?: string;
}

const key = (id: string) => `pdt.split.${id}`;

function stored(id: string): number | null {
  try {
    const n = Number(localStorage.getItem(key(id)));
    return Number.isFinite(n) && n > 0 ? n : null;
  } catch {
    return null;
  }
}

function store(id: string, n: number) {
  try {
    localStorage.setItem(key(id), String(Math.round(n)));
  } catch {
    // Storage blocked: the size lasts for this page.
  }
}

/**
 * Two panes side by side with a draggable divider (a `separator` that also moves with Left/Right, Home/End). The start
 * pane's width is kept per browser.
 */
export function SplitPane({ id, start, end, defaultSize = 280, min = 160, max = 640, label = 'Resize', hideStart = false, className }: SplitPaneProps) {
  const clamp = (n: number) => Math.min(max, Math.max(min, n));
  const [size, setSize] = useState(() => clamp(stored(id) ?? defaultSize));
  const set = (n: number) => {
    setSize(n);
    store(id, n);
  };
  return (
    <div className={cn('flex min-h-0 min-w-0 flex-1', className)}>
      {!hideStart && (
        <>
          <div className="flex min-h-0 shrink-0 flex-col overflow-hidden" style={{ width: size }}>
            {start}
          </div>
          <ResizeDivider value={size} min={min} max={max} onChange={set} label={label} grows={1} className="border-l border-border" />
        </>
      )}
      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">{end}</div>
    </div>
  );
}
