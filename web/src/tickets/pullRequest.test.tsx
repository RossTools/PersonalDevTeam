import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AttemptSummary } from '../api/gen/AttemptSummary';
import type { CiStatus } from '../api/gen/CiStatus';
import type { PullRequestStatus } from '../api/gen/PullRequestStatus';
import { fullText, renderWithQuery, stubApi } from '../test-utils';
import { BoardCard } from './Board';
import { event, project, summary, ticket } from './fixtures';
import { eventTitle } from './model';
import { inboxKeys } from '../inbox/queries';
import { ticketKeys } from './queries';
import { PrDetails, prSummary } from './PullRequest';
import { TicketView } from './TicketView';

beforeEach(() => localStorage.clear());
afterEach(() => vi.unstubAllGlobals());

const failed: CiStatus = {
  state: 'failed', url: 'https://gh/runs/2',
  runs: [{ provider: 'github_actions', id: '2', attempt: 1, name: 'ci', state: 'failed', url: 'https://gh/runs/2', failedJobs: ['test (linux)'] }],
};
const passed: CiStatus = { state: 'passed', url: 'https://gh/runs/1', runs: [] };

const pr = (over: Partial<PullRequestStatus> = {}): PullRequestStatus => ({
  number: 12, url: 'https://gh/pull/12', title: 'Fix login', state: 'open', draft: false, baseBranch: 'main', headSha: 'abc',
  mergeable: 'mergeable', behind: false, autoMerge: true, inMergeQueue: false, queuePosition: null, ci: passed, queueCi: null,
  checkedAt: 1, error: null, local: false, mergeHeld: false, ...over,
});

const attempt = (p: PullRequestStatus | null): AttemptSummary => ({
  id: 'a1', branch: 'pdt/ALP-1-fix-login', baseBranch: 'main', worktreeId: 'w1', state: 'active', createdAt: 1, endedAt: null,
  lastHead: null, workspaceId: null, ci: null, pr: p,
});

describe('pull request status', () => {
  it('sums a PR up by its most urgent state', () => {
    expect(prSummary(pr({ state: 'merged', mergeable: 'conflicting' })).label).toBe('Merged');
    expect(prSummary(pr({ mergeable: 'conflicting', ci: failed }))).toEqual({ label: 'Conflict', tone: 'failed' });
    expect(prSummary(pr({ ci: failed }))).toEqual({ label: 'CI failed', tone: 'failed' });
    expect(prSummary(pr({ queueCi: failed }))).toEqual({ label: 'Queue failed', tone: 'failed' });
    expect(prSummary(pr({ inMergeQueue: true, queueCi: failed })).label).toBe('In queue');
    expect(prSummary(pr({ ci: { ...passed, state: 'running' } })).label).toBe('CI running');
    expect(prSummary(pr({ draft: true })).label).toBe('Draft');
    expect(prSummary(pr()).label).toBe('Auto-merge');
    expect(prSummary(pr({ autoMerge: false })).label).toBe('CI passed');
    expect(prSummary(pr({ autoMerge: false, ci: null })).label).toBe('Open');
    // Held by PDT where the repository has no auto-merge (PDT-297).
    expect(prSummary(pr({ autoMerge: false, mergeHeld: true })).label).toBe('Merging');
    expect(prSummary(pr({ autoMerge: false, mergeHeld: true, ci: null })).label).toBe('Set to merge');
  });

  it('shows a conflict left for merge time, and the update at merge time (PDT-328)', () => {
    const conflicting = pr({ mergeable: 'conflicting' });
    expect(prSummary(conflicting, false, 'deferred')).toEqual({ label: 'Conflict (deferred)', tone: 'neutral' });
    expect(prSummary(conflicting, false, 'resolving')).toEqual({ label: 'Resolving conflicts', tone: 'waiting' });
    expect(prSummary(pr(), false, 'updating')).toEqual({ label: 'Updating', tone: 'waiting' });
    expect(prSummary(pr({ state: 'merged' }), false, 'updating').label).toBe('Merged');
    const { rerender } = render(<PrDetails pr={conflicting} mergeUpdate="deferred" />);
    expect(screen.getByText('Conflicts with main (deferred)')).toBeInTheDocument();
    expect(screen.queryByText('Conflicts with main')).not.toBeInTheDocument();
    rerender(<PrDetails pr={pr()} mergeUpdate="updating" />);
    expect(screen.getByText('Updating with main…')).toBeInTheDocument();
    rerender(<PrDetails pr={conflicting} mergeUpdate="resolving" />);
    expect(screen.getByText('Resolving conflicts (agent)')).toBeInTheDocument();
  });

  it('names an agent’s document change made without asking (PDT-618)', () => {
    const e = event('e1', { kind: 'document', data: { title: 'Spec', summary: 'Edited (2 edits)', tool: 'doc_edit' } });
    expect(eventTitle(e)).toBe('Edited (2 edits) · “Spec”, without asking');
  });

  it('names the user’s restore of a document (PDT-783)', () => {
    const e = event('e1', { kind: 'document', actor: 'user', data: { title: 'Spec', summary: 'Restored to before “Edited (2 edits)”', tool: 'restore' } });
    expect(eventTitle(e)).toBe('Restored to before “Edited (2 edits)” · “Spec”');
  });

  it('names an agent’s CI retry and the head it ran on (PDT-629)', () => {
    const data = { provider: 'buildkite', providerLabel: 'Buildkite', head: '1a2b3c4d5e', jobs: ['test (windows)'] };
    const agent = { sessionId: 's1', projectId: null, persona: 'Coder', fromTicket: null, fromTicketId: null };
    expect(eventTitle(event('e1', { kind: 'ci_retry', data, agent }))).toBe('Coder retried Buildkite step “test (windows)” on 1a2b3c4');
    const gh = { provider: 'github_actions', providerLabel: 'GitHub Actions', jobs: ['lint', 'test'] };
    expect(eventTitle(event('e1', { kind: 'ci_retry', data: gh }))).toBe('An agent retried GitHub Actions jobs “lint”, “test”');
  });

  it('names how each update with the base went on the timeline (PDT-328)', () => {
    const title = (data: Record<string, unknown>) => eventTitle(event('e1', { kind: 'merge_update', data }));
    expect(title({ how: 'deferred', pr: 12 })).toBe('Conflicts with the base branch (PR #12) · resolved at merge time');
    expect(title({ how: 'clean', base: 'origin/main' })).toBe('Updated with origin/main · merged cleanly, no agent');
    expect(title({ how: 'regenerated', base: 'main', regenerated: ['Cargo.lock'] })).toBe('Updated with main · regenerated Cargo.lock, no agent');
    expect(title({ how: 'conflict', base: 'main', files: ['a.rs', 'b.rs'] })).toBe('Conflicts with main in 2 files · sent to the agent');
    expect(title({ how: 'agent', base: 'main' })).toBe('Conflicts with main resolved by the agent');
  });

  it('says PDT merges a held pull request once CI passes (PDT-297)', () => {
    render(<PrDetails pr={pr({ autoMerge: false, mergeHeld: true, ci: { ...passed, state: 'running' } })} />);
    expect(screen.getByText('Merging when CI passes')).toBeInTheDocument();
    expect(screen.queryByText('Auto-merge on')).not.toBeInTheDocument();
  });

  it('shows a merged attempt\'s PR as merged while the last look still saw it queued (PDT-59)', () => {
    expect(prSummary(pr({ inMergeQueue: true }), true)).toEqual({ label: 'Merged', tone: 'accent' });
    expect(prSummary(pr({ state: 'closed' }), true).label).toBe('Closed');
    render(<PrDetails pr={pr({ inMergeQueue: true, queuePosition: 1 })} attemptMerged />);
    expect(screen.getByText('Merged')).toBeInTheDocument();
    expect(screen.queryByText(/In merge queue/)).not.toBeInTheDocument();
  });

  it('shows the details: link, CI, conflict, queue, and what failed', () => {
    const { rerender } = render(<PrDetails pr={pr({ ci: failed, mergeable: 'conflicting' })} />);
    const box = screen.getByLabelText('Pull request');
    expect(within(box).getByRole('link', { name: /PR #12/ })).toHaveAttribute('href', 'https://gh/pull/12');
    expect(within(box).getByText('CI failed')).toBeInTheDocument();
    expect(within(box).getByText('Conflicts with main')).toBeInTheDocument();
    expect(within(box).getByText(/Failed: test \(linux\)/)).toBeInTheDocument();
    expect(within(box).getByRole('link', { name: /Run/ })).toHaveAttribute('href', 'https://gh/runs/2');
    rerender(<PrDetails pr={pr({ inMergeQueue: true, queuePosition: 2 })} />);
    expect(screen.getByText('In merge queue · #2')).toBeInTheDocument();
    expect(screen.queryByText('Auto-merge on')).toBeNull();
    rerender(<PrDetails pr={pr({ autoMerge: false, queueCi: failed })} />);
    expect(screen.getByText('Left the merge queue')).toBeInTheDocument();
    expect(screen.getByText(/Merge queue: failed/)).toBeInTheDocument();
  });

  it('shows a local change request (PDT-178) with its CI log on this origin', () => {
    const log = 'http://127.0.0.1:7420/api/local-ci/runs/7/log';
    const ci: CiStatus = { state: 'failed', url: log, runs: [{ provider: 'local', id: '7', attempt: 1, name: 'ci', state: 'failed', url: log, failedJobs: ['cargo test'] }] };
    renderWithQuery(<PrDetails pr={pr({ local: true, number: 3, url: log, ci })} />);
    expect(screen.getByRole('link', { name: /Change #3/ })).toHaveAttribute('href', '/api/local-ci/runs/7/log');
    expect(screen.getByText(/Merges when CI passes/)).toBeInTheDocument();
    expect(screen.getByText(/Failed: cargo test/)).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Log' })).toHaveAttribute('href', '/api/local-ci/runs/7/log');
  });

  it('stops a running local CI run, and runs a failed one again (PDT-921)', async () => {
    const calls = stubApi({ 'POST /api/local-ci/runs/7/rerun': null, 'POST /api/local-ci/runs/8/stop': null });
    const log = (id: string) => `http://127.0.0.1:7420/api/local-ci/runs/${id}/log`;
    const ci = (id: string, state: CiStatus['state']): CiStatus => ({ state, url: log(id), runs: [{ provider: 'local', id, attempt: 1, name: 'ci', state, url: log(id), failedJobs: [] }] });
    const { rerender, qc } = renderWithQuery(<PrDetails pr={pr({ local: true, ci: ci('7', 'failed') })} ticketId="t1" />);
    qc.setQueryData(ticketKeys.one('t1'), {});
    qc.setQueryData(inboxKeys.ci('i1'), {});
    expect(screen.queryByRole('button', { name: 'Stop' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Re-run' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path === '/api/local-ci/runs/7/rerun')).toBe(true));
    // The ticket and the Inbox's CI lines read it again at once (PDT-949).
    await waitFor(() => expect(qc.getQueryState(ticketKeys.one('t1'))?.isInvalidated).toBe(true));
    expect(qc.getQueryState(inboxKeys.ci('i1'))?.isInvalidated).toBe(true);
    rerender(<PrDetails pr={pr({ local: true, ci: ci('8', 'running') })} ticketId="t1" />);
    expect(screen.queryByRole('button', { name: 'Re-run' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Stop' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path === '/api/local-ci/runs/8/stop')).toBe(true));
  });

  it('has no Stop or Re-run for a forge’s CI', () => {
    render(<PrDetails pr={pr({ ci: failed })} />);
    expect(screen.queryByRole('button', { name: 'Re-run' })).not.toBeInTheDocument();
  });

  it('says when the PR was last read, and why it is stale when reading it fails', () => {
    const now = Date.now();
    const { rerender } = render(<PrDetails pr={pr({ checkedAt: now - 3 * 60_000 })} />);
    expect(screen.getByText(fullText('Last checked 3m ago'))).toBeInTheDocument();
    rerender(<PrDetails pr={pr({ checkedAt: now - 3 * 60_000, error: 'gh failed: HTTP 401' })} />);
    expect(screen.getByText(fullText('Not updated: gh failed: HTTP 401 (last checked 3m ago)'))).toHaveClass('text-destructive');
    stubApi({ 'GET /api/watches': [] });
    renderWithQuery(
      <ul>
        <BoardCard ticket={summary(1, { stage: 'in_progress', attempt: attempt(pr({ ci: { ...passed, state: 'running' }, error: 'gh failed' })) })}
          onOpen={() => {}} entries={() => []} />
      </ul>,
    );
    const badge = screen.getByText(/#12 · CI running/).closest('[data-slot=badge]') as HTMLElement;
    expect(within(badge).getByLabelText('Not updated')).toBeInTheDocument();
    expect(badge.getAttribute('title')).toContain('Not updated: gh failed');
  });

  it('puts the PR on the board card and in the ticket Attempt section', async () => {
    stubApi({ 'GET /api/watches': [] });
    renderWithQuery(
      <ul>
        <BoardCard ticket={summary(1, { stage: 'in_progress', attempt: attempt(pr({ ci: failed })) })} onOpen={() => {}} entries={() => []} />
      </ul>,
    );
    expect(screen.getByText(/#12 · CI failed/).closest('[data-slot=badge]')).toHaveAttribute('title', expect.stringMatching(/^PR #12: Fix login — failed: test \(linux\)\nLast checked /));

    const t = ticket(1, { stage: 'in_progress', attempt: attempt(pr()), attempts: [attempt(pr())] });
    stubApi({
      'GET /api/tickets/t1': t,
      'GET /api/tickets/t1/events': { items: [], nextCursor: null },
      'POST /api/tickets/t1/check-merge': t,
      [`GET /api/projects/${project.id}/labels`]: [],
      'GET /api/projects': [project],
      [`GET /api/projects/${project.id}/sessions`]: [],
    });
    renderWithQuery(<TicketView ticketId="t1" />);
    expect(await screen.findByRole('link', { name: /PR #12/ })).toBeInTheDocument();
    expect(screen.getByText('Auto-merge on')).toBeInTheDocument();
  });

  it('names pr events on the timeline', () => {
    const e = (data: unknown) => event('e', { kind: 'pr', actor: 'system', data });
    expect(eventTitle(e({ notice: 'ci_failed', pr: 12, jobs: ['test (linux)'], told: true })))
      .toBe('CI failed (PR #12): test (linux) · told the agent');
    expect(eventTitle(e({ notice: 'merged', pr: null, jobs: [], told: false }))).toBe('Merged · no agent running to tell');
    expect(eventTitle(e({ notice: 'queue_left', pr: 3, jobs: [], told: true }))).toBe('Left the merge queue (PR #3) · told the agent');
  });
});
