// A gate's pull request CI as it is now (PDT-822), not as it was when the question was asked: read when the item
// shows, and again every half minute (pdtd keeps a read that long).
import { useQuery } from '@tanstack/react-query';
import { Badge, Link } from '@ui';
import { api } from '../api/client';
import { POLL } from '../common/poll';
import { CI_LABEL, CI_TONE } from '../tickets/PullRequest';
import { inboxKeys } from './queries';

/** The failed jobs of a Markdown list (`- ci: rust (windows)`). */
const jobsOf = (list: string | null) =>
  (list ?? '').split('\n').map((l) => l.replace(/^\s*[-*]\s*/, '').trim()).filter(Boolean);

export function GateCi({ itemId }: { itemId: string }) {
  const { data, isError } = useQuery({
    queryKey: inboxKeys.ci(itemId),
    queryFn: () => api.inboxCi(itemId),
    refetchInterval: POLL.pushed,
  });
  if (!data && !isError) return null;
  const error = data?.error ?? (isError ? 'PDT couldn’t read it.' : null);
  const jobs = jobsOf(data?.failedJobs ?? null);
  const state = data?.state;
  return (
    <div role="group" className="flex min-w-0 flex-wrap items-center gap-1.5 text-xs" aria-label="CI now">
      <span className="text-meta text-muted-foreground">CI now</span>
      {data?.ci
        ? <Badge tone={CI_TONE[data.ci]}>{CI_LABEL[data.ci]}</Badge>
        : !error && <Badge>{state === 'open' ? 'No CI yet' : state === 'merged' ? 'Merged' : state === 'closed' ? 'Closed' : 'Not found'}</Badge>}
      {jobs.length > 0 && <span className="text-meta text-muted-foreground">Failed: {jobs.join(', ')}</span>}
      {data?.ciUrl && <Link href={data.ciUrl} external className="text-meta">Run</Link>}
      {data?.url && <Link href={data.url} external className="text-meta">Checks</Link>}
      {state === 'open' && data?.mergeNote && <span className="text-meta text-muted-foreground">{data.mergeNote}</span>}
      {error && <span className="text-meta text-destructive">Couldn’t read CI: {error}</span>}
    </div>
  );
}
