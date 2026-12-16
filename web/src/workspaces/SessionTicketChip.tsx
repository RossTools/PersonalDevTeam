import type { SyntheticEvent } from 'react';
import type { Session } from '../api/gen/Session';
import { TicketKey } from '../common/TicketKey';
import { useOpenTicket } from '../common/open';

const stop = (e: SyntheticEvent) => e.stopPropagation();

/**
 * The ticket key of a session started from a ticket (sidebar agent rows, tab titles); clicking it opens the ticket.
 * Presses stay on the chip, so the row or tab around it doesn't also act. `pointerOnly` (in a tab strip, where a tab
 * list holds only tabs) makes it no Tab stop and hides it from screen readers, like the tab's ×: the tab's menu has
 * "Open <key>" for the keyboard.
 */
export function SessionTicketChip({ session, className, pointerOnly = false }: {
  session: Pick<Session, 'projectId' | 'ticket'> | undefined;
  className?: string;
  pointerOnly?: boolean;
}) {
  const open = useOpenTicket();
  const t = session?.ticket;
  if (!session || !t) return null;
  const go = () => open({ id: t.id, projectId: session.projectId });
  if (pointerOnly) {
    return (
      <span
        aria-hidden
        className={className}
        onPointerDown={stop}
        onPointerUp={stop}
        onMouseDown={stop}
        onDoubleClick={stop}
        onClick={(e) => { e.stopPropagation(); go(); }}
      >
        <TicketKey ticketKey={t.key} title={`Open ${t.key}`} className="cursor-default hover:bg-accent hover:text-link" />
      </span>
    );
  }
  return (
    <span className={className} onPointerDown={stop} onPointerUp={stop} onMouseDown={stop} onKeyDown={stop} onClick={stop} onDoubleClick={stop}>
      <TicketKey ticketKey={t.key} title={`Open ${t.key}`} onClick={go} />
    </span>
  );
}
