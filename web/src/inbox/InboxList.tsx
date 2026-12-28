import { X } from 'lucide-react';
import { Badge, Button, EmptyState, IconButton, List, ListHeading, ListRow, RelativeTime } from '@ui';
import { listRows, useKeepFocus } from '@ui/lib/focusLost';
import { cn } from '@ui/lib/utils';
import type { InboxItem } from '../api/gen/InboxItem';
import type { Notification } from '../api/gen/Notification';
import { ListColumnHeader } from '../common/ListColumnHeader';
import { TicketKey } from '../common/TicketKey';
import { grouped, selectedUpdate, updateSelection } from './model';
import { KindIcon } from './kinds';
import { CollapsibleListSection } from './ListSection';
import { RecentlyAnswered } from './RecentlyAnswered';
import { context, RowTitle, useRowContext } from './rows';
import { Snoozed } from './snooze';

/** Rows a Needs-you section shows before its Show all. */
const GROUP_ROWS = 50;

/** An empty list's line: what it says when empty, or that `what` (the start of a sentence) could not be loaded. */
function EmptyLine({ failed, what, children }: { failed?: boolean; what: string; children: string }) {
  return (
    <EmptyState size="inline" tone={failed ? 'error' : 'muted'} className="px-3 py-2">
      {failed ? `${what} could not be loaded.` : children}
    </EmptyState>
  );
}

/**
 * Needs you: the items under their sections, most urgent first. Each row: the kind's icon in its colour, the title,
 * then the ticket's key and who asks; the age on the right.
 */
export function NeedsYouGroups({ items, selectedId, onSelect, loading, failed, sayEmpty = true }: {
  items: InboxItem[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  loading?: boolean;
  /** The Inbox can't be loaded (or the host reached): an empty list says so rather than that nothing waits. */
  failed?: boolean;
  /** Says that nothing waits when the list is empty (off where the detail pane says it instead). */
  sayEmpty?: boolean;
}) {
  const groups = grouped(items);
  const rowContext = useRowContext();
  return (
    <>
      {groups.length === 0 && (failed || (!loading && sayEmpty)) && <EmptyLine failed={failed} what="The Inbox">Nothing waits on you.</EmptyLine>}
      {groups.map((g) => (
        // A long section shows its first rows (and the selected one's, wherever it is) until Show all.
        <CollapsibleListSection
          key={g.id}
          label={g.title}
          heading={<>{g.title} <Badge count={g.items.length} size="sm" /></>}
          items={g.items}
          rowId={(i) => i.id}
          limit={GROUP_ROWS}
          open={g.items.slice(GROUP_ROWS).some((i) => i.id === selectedId)}
          onAction={onSelect}
        >
          {(i) => (
            <ListRow
              key={i.id}
              id={i.id}
              title={<RowTitle>{i.title}</RowTitle>}
              textValue={i.title}
              current={i.id === selectedId}
              className="items-start py-1.5"
              leading={<KindIcon item={i} className="mt-0.5" />}
              trailing={<RelativeTime short time={i.createdAt} className="text-meta text-muted-foreground" />}
              secondary={
                <span className="flex min-w-0 items-center gap-1.5">
                  {i.ticketKey && <TicketKey ticketKey={i.ticketKey} />}
                  <span className="truncate">{context(i, rowContext(i))}</span>
                </span>
              }
            />
          )}
        </CollapsibleListSection>
      ))}
    </>
  );
}

/**
 * Updates: notifications that wait on nothing, newest first: unread in bold, resolved ones dimmed. With `onClear`, each
 * row has a Clear button (on hover, always on touch).
 */
export function UpdatesList({ updates, selectedId, onSelect, onClear, loading, failed }: {
  updates: Notification[];
  selectedId: string | null;
  onSelect: (selection: string) => void;
  onClear?: (id: string) => void;
  loading?: boolean;
  /** The Updates can't be loaded (or the host reached): an empty list says so rather than that there are none. */
  failed?: boolean;
}) {
  const update = selectedUpdate(selectedId);
  return (
    <>
      {updates.length === 0 && (failed || !loading) && <EmptyLine failed={failed} what="Updates">No updates.</EmptyLine>}
      {updates.length > 0 && (
        <List aria-label="Updates" onAction={(id) => onSelect(updateSelection(id))}>
          {updates.map((u) => (
            <ListRow
              key={u.id}
              id={u.id}
              title={u.title}
              textValue={u.title}
              current={u.id === update}
              bold={u.readAt === null && u.clearedAt === null}
              className={u.clearedAt !== null ? 'text-muted-foreground' : undefined}
              secondary={<>{u.body && `${u.body} · `}<RelativeTime time={u.createdAt} /></>}
              trailing={onClear && (
                <IconButton label={`Clear ${u.title}`} size="sm" onClick={() => onClear(u.id)}
                  className="text-muted-foreground opacity-0 group-data-hovered/row:opacity-100 group-data-focus-visible/row:opacity-100 data-focus-visible:opacity-100 pointer-coarse:opacity-100">
                  <X size={12} aria-hidden />
                </IconButton>
              )}
            />
          ))}
        </List>
      )}
    </>
  );
}

/** The Updates header's first button that is there, else its heading (focusable by script). */
function updatesHeaderFocus(): HTMLElement | null {
  const header = document.querySelector('[data-updates-header]');
  return header?.querySelector<HTMLElement>('button') ?? header?.querySelector<HTMLElement>('h2') ?? null;
}

/**
 * For `useKeepFocus`, when an Update's own view clears it: the Updates row that takes its place (the one before, when
 * it was the last), else the Updates header.
 */
export function updateInPlaceOf(id: string): () => HTMLElement | null {
  const rows = () => listRows(document.querySelector('[role="grid"][aria-label="Updates"]'));
  const at = Math.max(0, rows().findIndex((r) => r.dataset.key === id));
  return () => {
    const left = rows().filter((r) => r.dataset.key !== id);
    return left[Math.min(at, left.length - 1)] ?? updatesHeaderFocus();
  };
}

/**
 * The Updates heading with Mark all read, Clear all and Settings. Mark all read and Clear all each hide themselves
 * once done (PDT-1005): focus goes on to the header's next button that stays, else the heading.
 */
export function UpdatesHeader({ size, className, unread, any, onReadAll, onClearAll, onSettings }: {
  size: 'xs' | 'sm';
  className?: string;
  unread: boolean;
  any: boolean;
  onReadAll?: () => void;
  onClearAll?: () => void;
  onSettings?: () => void;
}) {
  const keep = useKeepFocus();
  const act = (run: () => void) => (e: { target: EventTarget }) => {
    keep(e.target as Element, updatesHeaderFocus);
    run();
  };
  return (
    <div data-updates-header className={cn('flex items-center gap-1 pr-2', className)}>
      <ListHeading group tabIndex={-1} className="flex-1">Updates</ListHeading>
      {onReadAll && unread && <Button size={size} variant="ghost" onClick={act(onReadAll)}>Mark all read</Button>}
      {onClearAll && any && <Button size={size} variant="ghost" onClick={act(onClearAll)}>Clear all</Button>}
      {onSettings && <Button size={size} variant="ghost" onClick={onSettings}>Settings</Button>}
    </div>
  );
}

/**
 * The Inbox's list column (PDT-108): **Needs you** (empty, just its heading: the detail pane says nothing waits), **Snoozed** (PDT-641), **Recently answered** (PDT-623), then **Updates**, with Mark all read, Clear all
 * (and Clear on each Update) and a way to the notification settings.
 */
export function InboxList({ items, updates = [], selectedId, onSelect, onReadAll, onClear, onClearAll, onSettings, loading, failed, updatesFailed }: {
  items: InboxItem[];
  updates?: Notification[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  onReadAll?: () => void;
  onClear?: (id: string) => void;
  onClearAll?: () => void;
  onSettings?: () => void;
  loading?: boolean;
  failed?: boolean;
  updatesFailed?: boolean;
}) {
  const unread = updates.some((u) => u.readAt === null && u.clearedAt === null);
  return (
    <nav aria-label="Inbox items" className="flex flex-col gap-0.5 pb-1">
      <ListColumnHeader title="Inbox" />
      <ListHeading group>Needs you</ListHeading>
      <NeedsYouGroups items={items} selectedId={selectedId} onSelect={onSelect} loading={loading} failed={failed} sayEmpty={false} />
      <Snoozed selectedId={selectedId} onSelect={onSelect} />
      <RecentlyAnswered />
      <section aria-label="Updates">
        <UpdatesHeader size="xs" className="pt-1" unread={unread} any={updates.length > 0} onReadAll={onReadAll} onClearAll={onClearAll} onSettings={onSettings} />
        <UpdatesList updates={updates} selectedId={selectedId} onSelect={onSelect} onClear={onClear} loading={loading} failed={updatesFailed} />
      </section>
    </nav>
  );
}
