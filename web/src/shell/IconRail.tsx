import { useState, type ReactNode } from 'react';
import { PanelLeftClose, PanelLeftOpen, Search } from 'lucide-react';
import { cn } from '@ui/lib/utils';
import { Badge, Button, IconButton, Kbd, type ThemePref } from '@ui';
import { shortcutLabel, useKeymap } from '../keymap/keymap';
import { ThemeSwitch } from './ThemeSwitch';
import { VIEWS, type ViewId } from './views';

const item = 'size-9 pointer-coarse:size-control-touch';
const wide = 'h-9 w-full justify-start gap-2 px-2.5 font-normal pointer-coarse:h-control-touch';

/** Whether the desktop rail shows each view's name, in this browser (localStorage; any failure reads as collapsed). */
export const RAIL_EXPANDED_KEY = 'pdt.rail.expanded';

function readExpanded(): boolean {
  try {
    return localStorage.getItem(RAIL_EXPANDED_KEY) === 'true';
  } catch {
    return false;
  }
}

function writeExpanded(expanded: boolean) {
  try {
    localStorage.setItem(RAIL_EXPANDED_KEY, String(expanded));
  } catch {
    // Private window or blocked storage: the rail keeps its state for this visit only.
  }
}

/**
 * The views in a column on the left (desktop; phones have the drawer, PDT-112). `top` sits above the views (the DEV
 * badge), then Search (with `onSearch`: the command palette, as the phone's top bar has it). At the bottom, the theme switch (with `theme`), and a toggle that expands the column to show each view's name
 * beside its icon.
 */
export function IconRail({ active, onSelect, top, counts, dots, theme, onSearch }: {
  active: ViewId;
  onSelect: (v: ViewId) => void;
  top?: ReactNode;
  /** A count badge on a view's item (the Inbox's open items). */
  counts?: Partial<Record<ViewId, number>>;
  /** A dot on a view's item with no count to show (the Inbox's unread Updates, the PM's unread reply). */
  dots?: Partial<Record<ViewId, boolean>>;
  /** The theme choice and its setter (AppShell's `useThemePref`, shared with the command palette). */
  theme?: { value: ThemePref; onChange: (pref: ThemePref) => void };
  /** Opens the command palette. */
  onSearch?: () => void;
}) {
  const [expandedPref, setExpandedPref] = useState(readExpanded);
  // The views with a key of their own, shown in their tooltips: the user's keys (Settings › Keyboard shortcuts).
  const km = useKeymap();
  const viewKeys: Partial<Record<ViewId, string | undefined>> = { inbox: shortcutLabel('inbox', km), pm: shortcutLabel('pm', km) };
  const expanded = expandedPref;
  const toggle = () => {
    setExpandedPref(!expandedPref);
    writeExpanded(!expandedPref);
  };
  // Beside the column, so it never covers the next button.
  const tooltipPlacement = 'right';
  const view = ({ id, label, icon: Icon, dot: dotName }: (typeof VIEWS)[number]) => {
    const n = counts?.[id] ?? 0;
    const dot = n === 0 && !!dots?.[id];
    const name = n > 0 ? `${label} (${n})` : dot ? `${label} (${dotName ?? 'new'})` : label;
    const current = active === id ? 'page' : undefined;
    const tone = active === id ? 'bg-accent text-foreground' : 'text-muted-foreground';
    if (expanded) {
      return (
        <Button key={id} variant="ghost" aria-label={name} aria-current={current} onClick={() => onSelect(id)} className={cn(wide, tone)}>
          <Icon aria-hidden />
          <span className="min-w-0 flex-1 truncate text-left">{label}</span>
          {n > 0 && <Badge aria-hidden tone="solid" size="sm" count={n} />}
          {dot && <span aria-hidden className="size-2 rounded-full bg-primary" />}
        </Button>
      );
    }
    return (
      <IconButton
        key={id}
        label={name}
        shortcut={viewKeys[id] ? <Kbd>{viewKeys[id]}</Kbd> : undefined}
        tooltipPlacement={tooltipPlacement}
        aria-current={current}
        onClick={() => onSelect(id)}
        className={cn('relative', item, tone)}
      >
        <Icon aria-hidden />
        {n > 0 && <Badge aria-hidden tone="solid" size="sm" count={n} className="absolute -top-0.5 -right-0.5" />}
        {dot && <span aria-hidden className="absolute top-1 right-1 size-2 rounded-full bg-primary" />}
      </IconButton>
    );
  };
  // ⌘K on a Mac (first in the keymap); elsewhere Ctrl+K is the terminal's kill-line, so the palette is Ctrl+Shift+P.
  const paletteKey = shortcutLabel('palette', km);
  const searchKeys = paletteKey ? <Kbd>{paletteKey}</Kbd> : undefined;
  const settings = VIEWS.find((v) => v.id === 'settings')!;
  return (
    <nav
      aria-label="Views"
      className={cn(
        'flex flex-col items-center gap-1 border-r border-border bg-card p-1.5',
        expanded && 'w-44 shrink-0 items-stretch',
      )}
    >
      {top && <div className="flex justify-center pb-1">{top}</div>}
      {onSearch && (expanded ? (
        <Button variant="ghost" aria-label="Search" onClick={onSearch} className={cn(wide, 'text-muted-foreground')}>
          <Search aria-hidden />
          <span className="min-w-0 flex-1 truncate text-left">Search</span>
          {searchKeys}
        </Button>
      ) : (
        <IconButton label="Search" shortcut={searchKeys} tooltipPlacement={tooltipPlacement} onClick={onSearch} className={cn(item, 'text-muted-foreground')}>
          <Search aria-hidden />
        </IconButton>
      ))}
      {VIEWS.filter((v) => v !== settings).map(view)}
      {view(settings)}
      <div className="mt-auto flex flex-col items-stretch gap-1 pt-1">
        {theme && <ThemeSwitch {...theme} layout={expanded ? 'icons' : 'column'} />}
        {expanded ? (
          <Button variant="ghost" aria-label="Collapse side rail" aria-expanded onClick={toggle} className={cn(wide, 'text-muted-foreground')}>
            <PanelLeftClose aria-hidden />
            <span className="min-w-0 flex-1 truncate text-left">Collapse</span>
          </Button>
        ) : (
          <IconButton label="Expand side rail" aria-expanded={false} tooltipPlacement={tooltipPlacement} onClick={toggle} className={cn(item, 'text-muted-foreground')}>
            <PanelLeftOpen aria-hidden />
          </IconButton>
        )}
      </div>
    </nav>
  );
}
