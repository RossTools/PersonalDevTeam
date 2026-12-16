import { useEffect, useRef, type KeyboardEvent, type PointerEvent, type ReactNode } from 'react';
import { Badge } from './Badge';
import { focusLost } from './lib/focusLost';
import { cn } from './lib/utils';

const STEP = 16;

/**
 * A pane's draggable edge: a `separator` that drags and moves with Left/Right (16px), Home/End. `grows` is the
 * direction that widens the pane: `1` for a pane left of its divider (Right widens, Home is `min`), `-1` for one right
 * of it (Left widens, Home is `max`).
 */
export function ResizeDivider({ value, min, max, onChange, label, grows, className }: {
  value: number;
  min: number;
  max: number;
  /** Called with the new width, already clamped to `min`..`max`. */
  onChange: (width: number) => void;
  label: string;
  grows: 1 | -1;
  className?: string;
}) {
  const drag = useRef<{ x: number; value: number } | null>(null);
  const set = (n: number) => onChange(Math.min(max, Math.max(min, n)));
  const onKeyDown = (e: KeyboardEvent) => {
    const by = { ArrowLeft: -STEP, ArrowRight: STEP }[e.key];
    if (by) set(value + grows * by);
    else if (e.key === 'Home') set(grows > 0 ? min : max);
    else if (e.key === 'End') set(grows > 0 ? max : min);
    else return;
    e.preventDefault();
  };
  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    drag.current = { x: e.clientX, value };
    e.currentTarget.setPointerCapture?.(e.pointerId);
  };
  const onPointerMove = (e: PointerEvent) => {
    if (drag.current) set(drag.current.value + grows * (e.clientX - drag.current.x));
  };
  const onPointerUp = () => {
    drag.current = null;
  };
  return (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label={label}
      aria-valuenow={Math.round(value)}
      aria-valuemin={min}
      aria-valuemax={max}
      tabIndex={0}
      onKeyDown={onKeyDown}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
      className={cn('w-1 shrink-0 cursor-col-resize touch-none outline-none hover:bg-accent focus-visible:bg-primary', className)}
    />
  );
}

export interface SidePanelRail {
  icon: ReactNode;
  /** The rail button's accessible name ("Open the todo list (2 open)"). */
  label: string;
  /** Its tooltip, when it says more than `label` (a shortcut). */
  title?: string;
  /** A count under the icon; none when 0 or left out. */
  count?: number;
  onExpand: () => void;
}

export interface SidePanelProps {
  /** The panel's (`complementary`) accessible name. */
  label: string;
  /** Its width in px; the caller keeps it (and remembers it). */
  width: number;
  onWidthChange: (width: number) => void;
  min: number;
  max: number;
  /** The divider's accessible name. */
  resizeLabel: string;
  /** Shows the 40px rail instead of the panel. */
  collapsed?: boolean;
  rail: SidePanelRail;
  children: ReactNode;
}

/** Marks the collapse button in a SidePanel's header: it takes focus when the panel opens from its rail. */
export const SIDE_PANEL_COLLAPSE = { 'data-side-panel-collapse': true } as const;

/**
 * A resizable, collapsible panel on the right of the screen (the todo list, the documents beside a conversation): a
 * divider on its left edge that drags and moves with the keyboard, and, collapsed, a 40px rail with an icon and a
 * count that opens it again. The collapse button goes in the panel's own header (`PanelRightClose`, with
 * `{...SIDE_PANEL_COLLAPSE}`). Opening or collapsing it takes away the button that did it: when focus fell to the
 * page, it goes to the collapse button on opening and to the rail on collapsing.
 */
export function SidePanel({ label, width, onWidthChange, min, max, resizeLabel, collapsed = false, rail, children }: SidePanelProps) {
  const aside = useRef<HTMLElement>(null);
  const was = useRef(collapsed);
  useEffect(() => {
    if (was.current === collapsed) return;
    was.current = collapsed;
    if (!focusLost()) return;
    aside.current?.querySelector<HTMLElement>(collapsed ? 'button' : '[data-side-panel-collapse]')?.focus({ preventScroll: true });
  }, [collapsed]);
  if (collapsed) {
    const count = rail.count ?? 0;
    return (
      <aside ref={aside} aria-label={label} className="flex w-10 shrink-0 flex-col border-l border-border bg-card">
        <button
          type="button"
          aria-label={rail.label}
          aria-expanded={false}
          title={rail.title ?? rail.label}
          onClick={rail.onExpand}
          className="flex flex-1 flex-col items-center gap-1 pt-2 text-muted-foreground outline-none hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset [&_svg]:size-4"
        >
          {rail.icon}
          {count > 0 && <Badge count={count} size="sm" aria-hidden />}
        </button>
      </aside>
    );
  }
  return (
    <aside ref={aside} aria-label={label} className="flex min-h-0 shrink-0 border-l border-border bg-card" style={{ width }}>
      <ResizeDivider value={width} min={min} max={max} onChange={onWidthChange} label={resizeLabel} grows={-1} />
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">{children}</div>
    </aside>
  );
}
