import { memo, useEffect, useRef, useState, type DragEvent, type ReactNode, type Ref } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { FileDiff, LayoutGrid, Plus, Ticket } from 'lucide-react';
import { cn } from '@ui/lib/utils';
import { CLOSE_TAB_KEYS, ContextMenu, IconButton, Kbd, TabClose, closeTabKeyDown, tabIndexOf, tabListKeyDown, useCoarsePointer } from '@ui';
import { api } from '../api/client';
import type { Tab } from '../api/gen/Tab';
import { AgentDot, itemState } from '../common/AgentState';
import { SessionKindIcon } from '../common/SessionKindIcon';
import { InlineRename } from '../common/InlineRename';
import { runAction } from '../common/useAction';
import { accepts, dragTab, dropped, type Dropped } from './dnd';
import { tabMenu, ticketOf } from './menus';
import { shortcutLabel, useKeymap } from '../keymap/keymap';
import { SessionTicketChip } from './SessionTicketChip';
import { useOpenTicket } from '../common/open';
import { itemOf } from './model';
import { tabTitle } from './tabTitle';
import type { ItemInfo, WorkspacesApi } from './useWorkspaces';
import { invalidateSessions, sessionKeys } from '../sessions/queries';


/** Applies something dropped on a workspace's tab strip (at `index`) or on the workspace itself (the end). */
export async function applyDrop(ws: WorkspacesApi, d: Dropped, workspaceId: string, index?: number) {
  if (!d) return;
  if ('tabId' in d) {
    const t = ws.workspaces.flatMap((w) => w.tabs).find((x) => x.id === d.tabId);
    if (t) await ws.moveTab(t, workspaceId, index);
  } else {
    await ws.openIn(d.item, workspaceId, index);
  }
}

/** Scrolls the tab strip's selected tab into view. */
function showCurrent(strip: HTMLElement | null) {
  strip?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
}

/** The id of a workspace tab's button, which labels the tab's panel. */
export const workspaceTabId = (tabId: string) => `workspace-tab-${tabId}`;

function TabButton({ ws, tab, info, workspaceTicketId, selected, tabIndex, renaming, setRenaming, onDrop }: {
  ws: WorkspacesApi;
  tab: Tab;
  info: ItemInfo | null;
  /** The workspace's ticket, whose key its name already shows. */
  workspaceTicketId: string | undefined;
  selected: boolean;
  tabIndex: 0 | -1;
  renaming: boolean;
  setRenaming: (id: string | null) => void;
  onDrop: (e: DragEvent, index: number) => void;
}) {
  const qc = useQueryClient();
  const coarse = useCoarsePointer();
  const openTicket = useOpenTicket();
  const title = info?.title ?? (tab.sessionId ? 'Session' : tab.ticketId ? 'Ticket' : tab.worktreeId ? 'Changes' : 'Run');
  const shown = info ? tabTitle(info, workspaceTicketId) : { title, chip: true };
  const close = () => runAction(() => ws.closeTab(tab));
  const rename = (t: string) =>
    void runAction(async () => {
      try {
        await api.renameSession(tab.sessionId!, t);
      } finally {
        if (info) void invalidateSessions(qc, info.projectId);
        void qc.invalidateQueries({ queryKey: sessionKeys.one(tab.sessionId!) });
      }
    });
  return (
    <div
      className={cn(
        'relative flex shrink-0 items-center gap-1 rounded-md py-0.5 pr-0.5 pl-2',
        selected ? 'bg-accent text-foreground' : 'text-muted-foreground hover:bg-muted',
      )}
      onDragOver={(e) => { if (accepts(e)) e.preventDefault(); }}
      onDrop={(e) => onDrop(e, tab.position)}
    >
      {renaming && tab.sessionId ? (
        <InlineRename
          label="Tab name"
          initial={title}
          size="sm"
          className="w-32 text-xs"
          onCommit={(t) => { setRenaming(null); rename(t); }}
          onCancel={() => setRenaming(null)}
          returnFocus={() => document.getElementById(workspaceTabId(tab.id))}
        />
      ) : (
        <ContextMenu label={`Tab ${title}`} entries={() => tabMenu(ws, tab, () => setRenaming(tab.id), ticketOf(info, openTicket))}>
          <button
            type="button"
            role="tab"
            id={workspaceTabId(tab.id)}
            aria-selected={selected}
            tabIndex={tabIndex}
            aria-keyshortcuts={CLOSE_TAB_KEYS}
            onKeyDown={closeTabKeyDown(close)}
            // Touch screens move tabs from the long-press menu: a natively draggable element turns
            // Android's long press into a drag, so the menu would never open.
            draggable={!coarse}
            onDragStart={(e) => dragTab(e, tab.id)}
            onClick={() => ws.selectTab(tab)}
            onDoubleClick={() => tab.sessionId && setRenaming(tab.id)}
            className="flex items-center gap-1.5 rounded-md text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            {tab.ticketId ? (
              <Ticket aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
            ) : tab.worktreeId ? (
              <FileDiff aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
            ) : (
              info && <AgentDot state={itemState(info)} />
            )}
            <SessionKindIcon session={info?.session} />
            <span className={cn('max-w-48 truncate', info?.unseen && 'font-semibold')} title={shown.full}>{shown.title}</span>
          </button>
        </ContextMenu>
      )}
      {shown.chip && <SessionTicketChip session={info?.session} className="flex" pointerOnly />}
      <TabClose title={title} onClose={() => void close()} />
    </div>
  );
}

/**
 * The current workspace's name and tab strip; a sideways swipe moves to the next or previous tab. `hideName` leaves
 * the name out (phones: the top bar shows it); `plusRef` is the "+" button, which the new-tab chooser anchors to;
 * `onOverview` adds ⧉, the tab overview (phones).
 */
export const WorkspaceBar = memo(function WorkspaceBar({ ws, renamingTabId, setRenamingTabId, onNewTab, onOverview, trailing, hideName = false, plusRef }: {
  ws: WorkspacesApi;
  renamingTabId: string | null;
  setRenamingTabId: (id: string | null) => void;
  onNewTab: () => void;
  onOverview?: () => void;
  trailing?: ReactNode;
  hideName?: boolean;
  plusRef?: Ref<HTMLButtonElement>;
}) {
  const w = ws.workspace;
  const newTabKey = shortcutLabel('newTab', useKeymap());
  // Keep the current tab in view when it changes from elsewhere (sidebar, palette, keys): on a phone the strip
  // shows about one tab. Also when the tabs change size (below): on opening, the tabs before it widen as their titles
  // load and would push it out of sight.
  const strip = useRef<HTMLDivElement>(null);
  const currentTabId = ws.tab?.id;
  const tabCount = w?.tabs.length ?? 0;
  useEffect(() => { showCurrent(strip.current); }, [currentTabId, tabCount]);
  // Fade the strip's right edge while more tabs lie past it, so it reads as scrollable.
  const [more, setMore] = useState(false);
  useEffect(() => {
    const el = strip.current;
    if (!el) return;
    const measure = () => setMore(el.scrollLeft + el.clientWidth < el.scrollWidth - 1);
    measure();
    el.addEventListener('scroll', measure, { passive: true });
    // The strip's box and each tab's: a tab widens when its title loads, which leaves the strip's own box alone.
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(() => { measure(); showCurrent(el); });
    ro?.observe(el);
    for (const child of Array.from(el.children)) ro?.observe(child);
    return () => { el.removeEventListener('scroll', measure); ro?.disconnect(); };
  }, [tabCount]);
  const touch = useRef<{ x: number; y: number } | null>(null);
  const step = (by: number) => {
    if (!w || !ws.tab) return;
    const next = w.tabs[(ws.tab.position + by + w.tabs.length) % w.tabs.length];
    if (next) ws.selectTab(next);
  };
  const drop = (e: DragEvent, index?: number) => {
    e.preventDefault();
    e.stopPropagation();
    const d = dropped(e);
    if (w) void runAction(() => applyDrop(ws, d, w.id, index));
  };

  return (
    <div
      className="flex min-w-0 items-center gap-1 border-b border-border px-2 py-1"
      onTouchStart={(e) => { const t = e.touches[0]; touch.current = { x: t.clientX, y: t.clientY }; }}
      onTouchEnd={(e) => {
        const start = touch.current;
        touch.current = null;
        const t = e.changedTouches[0];
        if (!start || !t) return;
        const dx = t.clientX - start.x;
        if (Math.abs(dx) > 60 && Math.abs(t.clientY - start.y) < 40) step(dx < 0 ? 1 : -1);
      }}
    >
      {!hideName && <span className="max-w-32 shrink-0 truncate px-1 text-sm font-medium" title="Workspace">{w?.name ?? (ws.workspacesLoaded ? 'No workspace' : '')}</span>}
      <div
        ref={strip}
        role="tablist"
        aria-label="Tabs"
        onKeyDown={tabListKeyDown}
        data-more={more || undefined}
        className={cn('flex min-w-0 flex-1 items-center gap-1 overflow-x-auto', more && 'mask-r-from-[calc(100%-2rem)]')}
        onDragOver={(e) => { if (accepts(e)) e.preventDefault(); }}
        onDrop={(e) => drop(e)}
      >
        {w?.tabs.map((t, i) => (
          <TabButton
            key={t.id}
            ws={ws}
            tab={t}
            info={ws.info(itemOf(t))}
            workspaceTicketId={w.ticket?.id}
            selected={t.id === ws.tab?.id}
            tabIndex={tabIndexOf(t.id === ws.tab?.id, i, !!ws.tab)}
            renaming={renamingTabId === t.id}
            setRenaming={setRenamingTabId}
            onDrop={drop}
          />
        ))}
      </div>
      {/* Outside the scrolling strip, so it stays in sight however many tabs there are. */}
      <IconButton ref={plusRef} label="New tab" size="sm" shortcut={newTabKey ? <Kbd>{newTabKey}</Kbd> : undefined} disabled={!w} onClick={onNewTab}>
        <Plus aria-hidden />
      </IconButton>
      {onOverview && <IconButton label="Tab overview" noTooltip disabled={!w} onClick={onOverview}><LayoutGrid aria-hidden /></IconButton>}
      {trailing}
    </div>
  );
});
