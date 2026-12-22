import type { Session } from '../api/gen/Session';
import { RowStop } from '../common/RowStop';
import { TicketKey } from '../common/TicketKey';
import { useOpenTicket } from '../common/open';

/**
 * The ticket key of a session or workspace started from a ticket (sidebar rows, tab titles); a click opens it.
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
      <RowStop aria-hidden className={className} onClick={go}>
        <TicketKey ticketKey={t.key} title={`Open ${t.key}`} className="cursor-default hover:bg-accent hover:text-link" />
      </RowStop>
    );
  }
  return (
    <RowStop className={className}>
      <TicketKey ticketKey={t.key} title={`Open ${t.key}`} onClick={go} />
    </RowStop>
  );
}
