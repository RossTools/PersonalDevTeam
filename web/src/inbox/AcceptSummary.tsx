// What the work came to, for a Ready to accept gate (PDT-1012): its pull request and CI, each step's latest outcome
// and the size of its changes, so the merge is decided without opening the ticket, sessions or changes first.
import { Button, DiffStat, PassList, SectionLabel } from '@ui';
import type { InboxItem } from '../api/gen/InboxItem';
import { useOpenChanges } from '../common/open';
import { CiDetails, PrDetails } from '../tickets/PullRequest';
import { useChangeSize, useItemAttempt } from './itemAttempt';
import { outcomeTone, passesOf } from './model';

export function AcceptSummary({ item }: { item: InboxItem }) {
  const { attempt } = useItemAttempt(item);
  const openChanges = useOpenChanges();
  const worktreeId = item.ticketId ? attempt?.worktreeId ?? null : null;
  const size = useChangeSize(worktreeId);
  const passes = passesOf(item);
  const pr = attempt?.pr ?? null;
  const ci = !pr ? attempt?.ci ?? null : null;
  return (
    <div className="flex flex-col gap-3">
      {(pr || ci) && (
        <section aria-label="CI" className="flex flex-col gap-1">
          <SectionLabel>CI</SectionLabel>
          {pr
            ? <PrDetails pr={pr} attemptMerged={attempt?.state === 'merged'} mergeUpdate={attempt?.mergeUpdate ?? null} ticketId={item.ticketId} />
            : ci && <CiDetails ci={ci} />}
        </section>
      )}
      {passes.length > 0 && (
        <PassList aria-label="Outcomes" passes={passes.map((p) => ({
          name: p.persona, outcome: p.outcome, tone: outcomeTone(p.outcome), summary: p.summary,
        }))} />
      )}
      {worktreeId && size.known && (
        <section aria-label="Changes" className="flex flex-wrap items-center gap-1.5 text-xs">
          <SectionLabel>Changes</SectionLabel>
          <span className="text-muted-foreground">{size.files === 1 ? '1 file' : `${size.files} files`}</span>
          {size.files > 0 && <DiffStat added={size.added} removed={size.removed} />}
          <Button size="xs" variant="ghost" onClick={() => openChanges({ id: worktreeId, projectId: item.projectId ?? '' }, { ticketId: item.ticketId! })}>
            Review changes
          </Button>
        </section>
      )}
    </div>
  );
}
