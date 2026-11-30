import type { ReactNode } from 'react';
import { Check, GitMerge, Send } from 'lucide-react';
import { Badge, Button } from '@ui';
import { plural } from '../common/text';

export interface ReviewBarProps {
  drafts: number;
  onSend: () => void;
  sending: boolean;
  /** Approve and Merge… are offered for an active attempt. */
  attemptActive: boolean;
  approved: boolean;
  onApprove: () => void;
  onMerge: () => void;
  /** Before the actions (the PR badge, Uncommitted). Not shown on a phone: the page's summary row has them there. */
  leading?: ReactNode;
  /** The bar sits at the bottom of the screen, with big buttons: Approve, Merge…, and Send once there are drafts. */
  phone?: boolean;
}

/** The review's actions: "N draft comments" → Send feedback, Approve, Merge…. */
export function ReviewBar(p: ReviewBarProps) {
  return p.phone ? <PhoneReviewBar {...p} /> : (
    <div role="toolbar" aria-label="Review" className="flex min-h-10 shrink-0 flex-wrap items-center gap-2 border-b border-border px-3 py-1">
      {p.leading}
      <span className="ml-auto text-xs text-muted-foreground" aria-live="polite">
        {p.drafts === 0 ? 'No draft comments' : plural(p.drafts, 'draft comment')}
      </span>
      <Button variant="primary" size="sm" disabled={p.drafts === 0} pending={p.sending} onClick={p.onSend}>
        <Send aria-hidden /> Send feedback
      </Button>
      {p.attemptActive && (
        p.approved ? (
          <Badge tone="running"><Check aria-hidden /> Approved</Badge>
        ) : (
          <Button size="sm" onClick={p.onApprove}><Check aria-hidden /> Approve</Button>
        )
      )}
      {p.attemptActive && (
        <Button size="sm" onClick={p.onMerge}><GitMerge aria-hidden /> Merge…</Button>
      )}
    </div>
  );
}

/** A phone's review bar, in place of the ticket's own bottom bar: one row of thumb-sized buttons, none without a use. */
function PhoneReviewBar({ drafts, onSend, sending, attemptActive, approved, onApprove, onMerge }: ReviewBarProps) {
  if (!attemptActive && drafts === 0) return null;
  const big = 'min-w-0 flex-1';
  return (
    <div role="toolbar" aria-label="Review"
      className="flex shrink-0 items-center gap-2 border-t border-border bg-card px-2 pt-2 pb-[max(0.5rem,env(safe-area-inset-bottom))]">
      {attemptActive && (
        approved ? (
          <Badge tone="running" className="flex-1 justify-center self-stretch"><Check aria-hidden /> Approved</Badge>
        ) : (
          <Button size="lg" className={big} onClick={onApprove}><Check aria-hidden /> Approve</Button>
        )
      )}
      {attemptActive && <Button size="lg" className={big} onClick={onMerge}><GitMerge aria-hidden /> Merge…</Button>}
      {drafts > 0 && (
        <Button variant="primary" size="lg" className={big} pending={sending} onClick={onSend} aria-label={`Send feedback (${plural(drafts, 'draft comment')})`}>
          <Send aria-hidden /> Send ({drafts})
        </Button>
      )}
    </div>
  );
}
