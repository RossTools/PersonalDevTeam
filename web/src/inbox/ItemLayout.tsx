// One layout for every Inbox item (PDT-361): the header (kind, ticket, persona, time, title and links), the line on
// why it waits, its content, and the action bar fixed at the bottom.
import { useEffect, useRef, type ReactNode } from 'react';
import { Info } from 'lucide-react';
import { ActionBar, Avatar, Button, Kbd, RelativeTime, Textarea } from '@ui';
import { cn } from '@ui/lib/utils';
import type { InboxItem } from '../api/gen/InboxItem';
import { TicketPill } from '../common/TicketPill';
import { ItemLinks } from './ItemLinks';
import type { ItemAction, ItemSpec } from './itemView';
import { KindChip } from './kinds';
import { longTitle, otherTicketTitle } from './model';
import { SnoozeMenu, snoozedLine, UnsnoozeButton } from './snooze';

/**
 * Focus was lost with the item before (the button pressed went with it, or Undo's toast had it): not on something the
 * user still works in, like the list's row or a field.
 */
function focusLost(): boolean {
  const a = document.activeElement;
  return !a || a === document.body || !!a.closest('[data-sonner-toaster]');
}

/**
 * The kind, the ticket's key and title, the persona and the age; then the title and the links row. A new item takes
 * the focus on its title when the last one had it (PDT-667: after an answer, Snooze or Undo), so Tab goes on from here;
 * so does one snoozed or unsnoozed in place, whose Snooze button gives way to Unsnooze (or back) with the focus on it.
 */
export function ItemHeader({ item, spec, className }: { item: InboxItem; spec: ItemSpec; className?: string }) {
  const title = useRef<HTMLHeadingElement>(null);
  const snoozed = !!item.snooze;
  useEffect(() => {
    if (focusLost()) title.current?.focus({ preventScroll: true });
  }, [snoozed]);
  const ticketTitle = otherTicketTitle(item);
  const parts: ReactNode[] = [
    item.ticketKey ? (
      <span key="t" className="flex min-w-0 items-center gap-1.5">
        <TicketPill ticketKey={item.ticketKey} />
        {ticketTitle && <span className="truncate">{ticketTitle}</span>}
      </span>
    ) : null,
    item.personaName ? (
      <span key="p" className="flex items-center gap-1.5"><Avatar name={item.personaName} size="sm" />{item.personaName}</span>
    ) : typeof item.body.workflow === 'string' ? <span key="w">{item.body.workflow}</span> : null,
    <RelativeTime key="a" time={item.createdAt} />,
  ].filter(Boolean);
  return (
    <header className={cn('flex flex-col gap-1.5 border-b border-border', className)}>
      <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
        <KindChip item={item} />
        {/* Each separator ends the part before it, so a wrapped line never starts with one. */}
        {parts.map((p, n) => n === parts.length - 1 ? p : (
          <span key={n} className="flex min-w-0 items-center gap-2 whitespace-nowrap">
            {p}
            <span aria-hidden className="shrink-0">·</span>
          </span>
        ))}
        <span className="ml-auto">{item.snooze ? <UnsnoozeButton item={item} /> : <SnoozeMenu item={item} />}</span>
      </div>
      {/* A long old-style question (the card below has it whole) is clamped, so it shows once. */}
      <h2 ref={title} tabIndex={-1} className={cn('text-base leading-snug font-semibold break-words outline-none', longTitle(item) && 'line-clamp-2')} title={longTitle(item) ? item.title : undefined}>
        {item.title}
      </h2>
      <ItemLinks item={item} extra={spec.links} />
    </header>
  );
}

/**
 * A snoozed item's content (PDT-686): to be read, not answered. The line says until when it is away; its controls are
 * disabled until Unsnooze.
 */
export function SnoozedContent({ item, children }: { item: InboxItem; children: ReactNode }) {
  return (
    <>
      <Why>Snoozed {snoozedLine(item)}. Unsnooze it to answer.</Why>
      <fieldset disabled aria-label="Snoozed: read-only" className="flex min-w-0 flex-col gap-4">{children}</fieldset>
    </>
  );
}

/** The one line on why the item waits on the user. */
export function Why({ children }: { children: ReactNode }) {
  return (
    <p className="flex items-start gap-2 text-xs text-muted-foreground">
      <Info aria-hidden className="mt-0.5 size-3.5 shrink-0" />
      <span className="min-w-0">{children}</span>
    </p>
  );
}

export function ActionButton({ a, enter }: { a: ItemAction; enter: boolean }) {
  const key = a.kbd ?? (a.primary && enter ? '↵' : null);
  return (
    <Button
      variant={a.confirming ? 'danger' : a.primary ? 'primary' : a.danger ? 'danger' : a.end ? 'ghost' : 'secondary'}
      pending={a.pending}
      disabled={a.disabled}
      aria-expanded={a.expanded}
      onClick={a.run}
    >
      {a.title}
      {key && <span aria-hidden className="pointer-coarse:hidden"><Kbd>{key}</Kbd></span>}
    </Button>
  );
}

/**
 * The desktop's item: the header, then (scrolling) the line on why and the content, then the action bar: the note
 * box, the primary action first, the rest, and Dismiss, Stop and Won't do on the right. Take over's outcomes open
 * under it.
 */
export function ItemLayout({ item, spec, note, onNote }: { item: InboxItem; spec: ItemSpec; note: string; onNote: (s: string) => void }) {
  const main = [...spec.actions.filter((a) => a.primary && !a.end), ...spec.actions.filter((a) => !a.primary && !a.end)];
  const end = spec.actions.filter((a) => a.end);
  // A snoozed item opens read-only: no action bar.
  const hasBar = !item.snooze && (spec.actions.length > 0 || !!spec.note);
  const body = <>
    {spec.why && <Why>{spec.why}</Why>}
    {spec.content}
  </>;
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <ItemHeader item={item} spec={spec} className="px-gutter pt-4 pb-3" />
      <div className="min-h-0 flex-1 overflow-auto px-gutter py-5">
        <div className="flex max-w-3xl flex-col gap-4">
          <section aria-label={spec.region} className="flex flex-col gap-4">
            {item.snooze ? <SnoozedContent item={item}>{body}</SnoozedContent> : body}
          </section>
        </div>
      </div>
      {hasBar && (
        <ActionBar
          aria-label="Your choice"
          note={spec.note && (
            <div className="flex flex-col gap-1">
              <Textarea aria-label={spec.note.label} placeholder={spec.note.placeholder} value={note} rows={1}
                className="min-h-9" onChange={(e) => onNote(e.target.value)} />
              {spec.note.hint && <p className="text-meta text-muted-foreground">{spec.note.hint}</p>}
            </div>
          )}
          hint={spec.hint}
          end={end.length > 0 && end.map((a) => <ActionButton key={a.id} a={a} enter={spec.enter} />)}
          below={spec.takeOver?.open && (
            <div role="group" aria-label="Pick the outcome" className="flex flex-wrap items-center gap-2">
              <span className="text-sm text-muted-foreground">The step ends with:</span>
              {spec.takeOver.outcomes.map((o) => (
                <Button key={o.id} variant="secondary" onClick={() => spec.takeOver!.pick(o.id)}>{o.title}</Button>
              ))}
            </div>
          )}
        >
          {main.map((a) => <ActionButton key={a.id} a={a} enter={spec.enter} />)}
        </ActionBar>
      )}
    </div>
  );
}
