// The right panel (PDT-125): the user's todo list beside the work (Todos only since PDT-143; notes have a view of their
// own). Open, it is ~320px and can be dragged wider; collapsed, a 40px strip with the open todos' count. Desktop only:
// phones open the same list in a sheet from the top bar.
import { Suspense, useState, type ReactNode } from 'react';
import { ListChecks, PanelRightClose } from 'lucide-react';
import { IconButton, SIDE_PANEL_COLLAPSE, SidePanel, Skeleton } from '@ui';
import type { Project } from '../api/gen/Project';
import { shortcutLabel, useKeymap } from '../keymap/keymap';
import type { TodoFocus } from '../todos/TodoList';
import { useOpenTodoCount } from '../todos/useTodos';
import { TodoList } from './screens';

export const RIGHT_PANEL_OPEN_KEY = 'pdt.rightPanel.open';
export const RIGHT_PANEL_WIDTH_KEY = 'pdt.rightPanel.width';
export const RIGHT_PANEL_WIDTH = { default: 320, min: 240, max: 640 };

function read<T>(key: string, parse: (v: string | null) => T): T {
  try {
    return parse(localStorage.getItem(key));
  } catch {
    return parse(null);
  }
}

function write(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Private window or blocked storage: the panel keeps its state for this visit only.
  }
}

const clamp = (n: number) => Math.min(RIGHT_PANEL_WIDTH.max, Math.max(RIGHT_PANEL_WIDTH.min, n));

function readRightPanelOpen(): boolean {
  return read(RIGHT_PANEL_OPEN_KEY, (v) => v === 'true');
}

function readWidth(): number {
  return read(RIGHT_PANEL_WIDTH_KEY, (v) => {
    const n = Number(v);
    return v && Number.isFinite(n) && n > 0 ? clamp(n) : RIGHT_PANEL_WIDTH.default;
  });
}

/** Open/closed, kept per browser. */
export function useRightPanelOpen(): [boolean, (open: boolean | ((o: boolean) => boolean)) => void] {
  const [open, setOpen] = useState(readRightPanelOpen);
  const set = (next: boolean | ((o: boolean) => boolean)) =>
    setOpen((o) => {
      const v = typeof next === 'function' ? next(o) : next;
      write(RIGHT_PANEL_OPEN_KEY, String(v));
      return v;
    });
  return [open, set];
}

/** The right panel's content (the todo list), shared by the desktop panel and the phone's sheet. */
export function RightPanelContent({ projectId, projects, focusTodo, onTodoFocused, focusAddSeq, trailing, onTodoOpen }: {
  projectId: string | null;
  projects: readonly Project[];
  /** A todo to show (a due reminder was opened). */
  focusTodo?: TodoFocus | null;
  /** The list has shown `focusTodo`: drop it, so reopening the panel doesn't show it again. */
  onTodoFocused?: () => void;
  /** Changes when the add box should take focus (opened with Ctrl+] t). */
  focusAddSeq?: number;
  /** At the end of the header (the desktop's collapse button). */
  trailing?: ReactNode;
  /** A todo was opened, or the list is back (a phone's sheet goes full screen for an open todo). */
  onTodoOpen?: (open: boolean) => void;
}) {
  // The list loads the first time the panel opens (it starts collapsed, and phones open it in a sheet).
  return (
    <Suspense fallback={<Skeleton lines={4} className="p-3" />}>
      <TodoList projectId={projectId} projects={projects} focus={focusTodo} onFocused={onTodoFocused} focusAddSeq={focusAddSeq} trailing={trailing} onOpenChange={onTodoOpen} />
    </Suspense>
  );
}

export function RightPanel({ open, onOpenChange, projectId, projects, focusTodo, onTodoFocused, focusAddSeq }: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** The project on screen (the todo filter's "current project"). */
  projectId: string | null;
  projects: readonly Project[];
  focusTodo?: TodoFocus | null;
  onTodoFocused?: () => void;
  focusAddSeq?: number;
}) {
  const count = useOpenTodoCount();
  // The todo list's key in labels: ⌘. on a Mac, else its one-step key (the user's, from Settings).
  const todosKey = shortcutLabel('todos', useKeymap());
  const [width, setWidth] = useState(readWidth);
  const set = (n: number) => {
    setWidth(n);
    write(RIGHT_PANEL_WIDTH_KEY, String(Math.round(n)));
  };
  const label = count > 0 ? `Open the todo list (${count} open)` : 'Open the todo list';
  return (
    <SidePanel
      label="Right panel"
      width={width}
      onWidthChange={set}
      min={RIGHT_PANEL_WIDTH.min}
      max={RIGHT_PANEL_WIDTH.max}
      resizeLabel="Resize the right panel"
      collapsed={!open}
      rail={{ icon: <ListChecks aria-hidden />, label, title: todosKey ? `${label} (${todosKey})` : label, count, onExpand: () => onOpenChange(true) }}
    >
      <RightPanelContent
        projectId={projectId}
        projects={projects}
        focusTodo={focusTodo}
        onTodoFocused={onTodoFocused}
        focusAddSeq={focusAddSeq}
        trailing={
          <IconButton label="Collapse the right panel" shortcut={todosKey} aria-expanded {...SIDE_PANEL_COLLAPSE} size="sm" onClick={() => onOpenChange(false)} className="text-muted-foreground">
            <PanelRightClose aria-hidden />
          </IconButton>
        }
      />
    </SidePanel>
  );
}
