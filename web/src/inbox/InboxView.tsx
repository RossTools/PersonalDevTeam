import { useEffect, useRef } from 'react';
import { Inbox } from 'lucide-react';
import { Button, EmptyState, Link, RelativeTime, Skeleton, useLatest, ViewHeader, LoadError } from '@ui';
import { useKeepFocus } from '@ui/lib/focusLost';
import type { InboxItem } from '../api/gen/InboxItem';
import type { Notification } from '../api/gen/Notification';
import type { NotificationTarget } from '../api/gen/NotificationTarget';
import { EmptyPane } from '../common/EmptyPane';
import { useOpenTicket } from '../common/open';
import { after, selectedUpdate, step } from './model';
import { updateInPlaceOf } from './InboxList';
import { useClearUpdate, useReadItemNotifications, useReadNotification } from '../notifications/queries';
import { useAnswer } from './useAnswer';
import { undoLast } from './held';
import { useItemView } from './itemView';
import { ItemLayout } from './ItemLayout';
import { getKeymap, inboxKeyOf } from '../keymap/keymap';

/**
 * Keys typed into a field, or with a dialog or menu open, are not the Inbox's; nor is Enter on a focused button or
 * link, which presses that (Reject, Dismiss, …), not the primary decision.
 */
function foreign(e: KeyboardEvent): boolean {
  const t = e.target as HTMLElement | null;
  if (e.ctrlKey || e.metaKey || e.altKey) return true;
  if (t && (t.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(t.tagName))) return true;
  if (e.key === 'Enter' && t?.closest?.('button, a[href], [role=button], [role=link], [role=radio], [role=checkbox], [role=switch], [role=option], [role=menuitem], [role=tab]')) return true;
  return !!document.querySelector('[role=dialog], [role=menu], [role=listbox]');
}

/**
 * The Inbox's work area: the selected item in the one item layout (PDT-361). Triage keys (the user's, from the
 * keymap; these are the defaults): `j`/`k` move, Enter takes the primary action, `o` opens the ticket, `e` dismisses
 * where that makes sense, number keys pick a question's choices, `y`/`n` answer an approval; answering moves to the
 * next item, and `u` undoes the last answer while it is held (PDT-667), showing its item again. An Update (PDT-108) shows what
 * it says and opens what it is about.
 */
export function InboxView({ items, snoozed = [], updates = [], selectedId, onSelect, onOpenTarget, onSettings, loading, failed, error, onRetry }: {
  items: InboxItem[];
  /** Snoozed items: one opens read-only, with Unsnooze (PDT-686). */
  snoozed?: InboxItem[];
  /** The Inbox hasn't loaded yet: a placeholder, not that nothing waits. */
  loading?: boolean;
  /** The Inbox can't be loaded (or the host reached): no item says so rather than that nothing waits. */
  failed?: boolean;
  /** Why it failed, when the query says; else the host isn't answering. */
  error?: unknown;
  /** Loads the Inbox again (Retry on its failure). */
  onRetry?: () => void;
  updates?: Notification[];
  selectedId: string | null;
  onSelect: (id: string | null) => void;
  onOpenTarget?: (t: NotificationTarget) => void;
  /** Opens the notification settings (linked from the empty Inbox). */
  onSettings?: () => void;
}) {
  const updateId = selectedUpdate(selectedId);
  const update = updateId ? updates.find((u) => u.id === updateId) ?? null : null;
  const item = updateId ? null : items.find((i) => i.id === selectedId) ?? snoozed.find((i) => i.id === selectedId) ?? null;

  // `u` undoes the last answer still held, with or without an item on screen (the last one answered).
  const select = useLatest(onSelect);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (foreign(e) || inboxKeyOf(getKeymap(), e) !== 'undo') return;
      const id = undoLast();
      if (!id) return;
      e.preventDefault();
      select(id);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);
  // An item that went away (answered elsewhere): show the first one left.
  useEffect(() => {
    if (!item && !updateId && items.length > 0) onSelect(step(items, null, 1));
  }, [item, updateId, items, onSelect]);
  // Opening an item reads its notifications.
  const itemId = item && !item.id.startsWith('session:') ? item.id : null;
  const { mutate: readItem } = useReadItemNotifications();
  useEffect(() => {
    if (itemId) readItem(itemId);
  }, [itemId, readItem]);

  if (updateId) {
    return update ? <UpdateView update={update} onOpenTarget={onOpenTarget} onCleared={() => onSelect(null)} /> : <EmptyState>This update is gone.</EmptyState>;
  }
  if (!item) {
    if (items.length === 0 && failed) {
      return <LoadError what="The Inbox" error={error || "the host isn't answering; it shows again once it does"} onRetry={onRetry} className="m-4" />;
    }
    if (items.length === 0 && loading) return <Skeleton lines={6} label="Loading the Inbox" className="p-4" />;
    if (items.length > 0) return <EmptyState>Choose an item.</EmptyState>;
    return (
      <EmptyPane icon={<Inbox />} action={onSettings && <Link onClick={onSettings}>Notification settings</Link>}>
        Nothing waits on you. Questions, approvals and gates from agents and workflows show up here.
      </EmptyPane>
    );
  }
  return <ItemPane key={item.id} item={item} items={items} onSelect={onSelect} />;
}

/** One item, keyed by it: its note, answers and Take over are its own. */
function ItemPane({ item, items, onSelect }: { item: InboxItem; items: InboxItem[]; onSelect: (id: string | null) => void }) {
  const openTicket = useOpenTicket();
  // Undo shows the item again (PDT-623).
  const { busy, answer, dismiss } = useAnswer(item, (done) => onSelect(after(items, done.id)), { onUndo: (i) => onSelect(i.id) });
  const { spec, note, setNote } = useItemView({
    item, busy, answer, dismiss: () => void dismiss(),
    onApproved: () => onSelect(after(items, item.id)),
    onUndo: () => onSelect(item.id),
  });

  // The handlers change every render; the listener reads the latest through a ref.
  const keys = useRef({ spec, dismiss, item, items, onSelect, openTicket });
  keys.current = { spec, dismiss, item, items, onSelect, openTicket };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (foreign(e)) return;
      const k = keys.current;
      const key = inboxKeyOf(getKeymap(), e);
      // Undo is InboxView's, with or without an item.
      if (key === 'undo') return;
      // A snoozed item is read, not answered: only moving and opening its ticket.
      if (k.item.snooze && key !== 'next' && key !== 'prev' && key !== 'open') return;
      switch (key) {
        case 'next': k.onSelect(step(k.items, k.item.id, 1)); break;
        case 'prev': k.onSelect(step(k.items, k.item.id, -1)); break;
        case 'open':
          if (k.item.ticketId && k.item.projectId) k.openTicket({ id: k.item.ticketId, projectId: k.item.projectId });
          break;
        case 'dismiss': {
          // The item's own Dismiss, where it has one (an agent's question answers the agent); else PDT's.
          const d = k.spec.actions.find((a) => a.dismisses);
          if (d) { if (!d.disabled && !d.pending) d.run(); } else void k.dismiss();
          break;
        }
        default:
          if (e.key === 'Enter') {
            const p = k.spec.enter ? k.spec.actions.find((a) => a.primary) : undefined;
            if (p && !p.disabled && !p.pending) p.run();
          } else if (!k.spec.onKey?.(e.key)) return;
      }
      e.preventDefault();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  return <ItemLayout item={item} spec={spec} note={note} onNote={setNote} />;
}

/** An Update: what it says, read once it is open, a way to what it is about, and Clear (then `onCleared`). */
export function UpdateView({ update, onOpenTarget, onCleared }: {
  update: Notification;
  onOpenTarget?: (t: NotificationTarget) => void;
  onCleared?: () => void;
}) {
  const read = useReadNotification();
  const clear = useClearUpdate();
  const keep = useKeepFocus();
  const unread = update.readAt === null;
  const { mutate } = read;
  useEffect(() => {
    if (unread) mutate(update.id);
  }, [unread, update.id, mutate]);
  const open = update.target.kind !== 'none' && onOpenTarget ? () => onOpenTarget(update.target) : null;
  const severity = update.severity === 'error' ? 'Error' : update.severity === 'warning' ? 'Warning' : null;
  const meta = <>
    {severity && `${severity} · `}<RelativeTime time={update.createdAt} />{update.clearedAt !== null && ' · resolved'}
  </>;
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <ViewHeader
        gutter
        title={update.title}
        titleTooltip={update.title}
        meta={meta}
        actions={<>
          {open && <Button variant="ghost" size="sm" onClick={open}>Open</Button>}
          <Button variant="ghost" size="sm" onClick={(e) => {
            // The view goes with it: focus goes on to the Updates row in its place, else the Updates header (PDT-1005).
            keep(e.target as Element, updateInPlaceOf(update.id));
            clear.mutate(update.id);
            onCleared?.();
          }}>Clear</Button>
        </>}
      />
      <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-auto p-gutter">
        {update.body && <p className="text-sm whitespace-pre-wrap">{update.body}</p>}
        {open && <div><Button variant="primary" onClick={open}>Open</Button></div>}
      </div>
    </div>
  );
}

