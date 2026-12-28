// What a write marks stale (PDT-451): the views that show what it changed, not only the one it was made from.
import { QueryClient, QueryObserver } from '@tanstack/react-query';
import { describe, expect, it, vi } from 'vitest';
import type { FoundFiles } from '../api/gen/FoundFiles';
import { documentKeys, invalidateDocuments, markImported } from '../documents/queries';
import { hostKeys } from '../host/queries';
import { invalidateMcpServers, mcpServersKey } from '../mcp/queries';
import { NOTIFICATION_RULES } from '../notifications/queries';
import { pmKeys } from '../pm/queries';
import { invalidateTickets, ticketKeys } from '../tickets/queries';
import type { WorkflowDetail } from '../api/gen/WorkflowDetail';
import { invalidateProjects, projectKeys } from '../projects/queries';
import { sessionKeys } from '../sessions/queries';
import { invalidateWorkflow, savedWorkflow, workflowKeys } from '../workflows/queries';
import { workspaceKeys } from '../workspaces/queries';
import { ticketTabPoll } from '../workspaces/useWorkspaces';
import { invalidateWorktrees, worktreeKeys } from './worktrees';

const stale = (qc: QueryClient, key: readonly unknown[]) => qc.getQueryState(key)?.isInvalidated;

function cached(...keys: (readonly unknown[])[]) {
  const qc = new QueryClient();
  for (const k of keys) qc.setQueryData(k, {});
  return qc;
}

describe('invalidation', () => {
  it('a ticket write refreshes its hover card', () => {
    const qc = cached(ticketKeys.card('pdt-1'));
    invalidateTickets(qc);
    expect(stale(qc, ['tickets', 'card', 'PDT-1'])).toBe(true);
  });

  it('turning a workflow on or off refreshes the Settings sections that show a built-in', () => {
    const keys = [['workflows'], ['workflow', 'w1'], ['stuck-agents'], ['notifications', 'rules'], ['install-updates'], ['workflow', 'w2']];
    const qc = cached(...keys);
    invalidateWorkflow(qc, 'w1');
    expect(keys.map((k) => stale(qc, k))).toEqual([true, true, true, true, true, false]);
  });

  it('saving a workflow keeps the saved one and refreshes the list, its versions and the built-in sections', () => {
    const qc = cached(workflowKeys.all, workflowKeys.versions('w1'), ['stuck-agents'], workflowKeys.versions('w2'));
    savedWorkflow(qc, { id: 'w1', version: 3 } as WorkflowDetail);
    expect(qc.getQueryData(workflowKeys.one('w1'))).toEqual({ id: 'w1', version: 3 });
    expect([workflowKeys.all, workflowKeys.versions('w1'), ['stuck-agents'], workflowKeys.versions('w2')].map((k) => stale(qc, k))).toEqual([true, true, true, false]);
  });

  it("an MCP server write refreshes the servers and the workflow editor's node catalog", () => {
    const qc = cached(mcpServersKey, workflowKeys.catalog, workflowKeys.all);
    invalidateMcpServers(qc);
    expect([mcpServersKey, workflowKeys.catalog, workflowKeys.all].map((k) => stale(qc, k))).toEqual([true, true, false]);
  });

  it('a project write refreshes the projects and the workspaces', () => {
    const qc = cached(projectKeys.all, workspaceKeys.all);
    void invalidateProjects(qc);
    expect([stale(qc, projectKeys.all), stale(qc, workspaceKeys.all)]).toEqual([true, true]);
  });

  it('a worktree write refreshes the sessions and workspaces in it', () => {
    const qc = cached(sessionKeys.project('p1'), workspaceKeys.all);
    invalidateWorktrees(qc, 'p1');
    expect([stale(qc, sessionKeys.project('p1')), stale(qc, workspaceKeys.all)]).toEqual([true, true]);
  });

  it("a worktree write refreshes the project's list, or every list", () => {
    const qc = cached(worktreeKeys.project('p1'), worktreeKeys.project('p2'));
    invalidateWorktrees(qc, 'p1');
    expect([stale(qc, ['worktrees', 'p1']), stale(qc, ['worktrees', 'p2'])]).toEqual([true, false]);
    invalidateWorktrees(qc);
    expect(stale(qc, ['worktrees', 'p2'])).toBe(true);
  });

  it("a document write refreshes the lists, the panels beside sessions and its document, never what a provider reads", () => {
    const keys = [
      documentKeys.list({ project: 'p1' }), documentKeys.beside('s1'), documentKeys.one('d1'),
      documentKeys.one('d2'), documentKeys.content('d1'), documentKeys.version('d1'), documentKeys.comments('d1'),
      documentKeys.charts('d1'), documentKeys.providers(null),
    ];
    const qc = cached(...keys);
    invalidateDocuments(qc, ['d1']);
    expect(keys.map((k) => stale(qc, k))).toEqual([true, true, true, false, false, false, false, false, false]);
  });

  it("a document write marks a provider's searches stale without searching again (PDT-949)", async () => {
    const qc = new QueryClient();
    let searched = 0;
    const search = new QueryObserver(qc, {
      queryKey: documentKeys.providerFiles('drive', 'plan'),
      queryFn: () => { searched += 1; return { files: [], cutShort: false, capped: false }; },
      staleTime: 30_000,
    });
    const unsub = search.subscribe(() => {});
    await vi.waitFor(() => expect(searched).toBe(1));
    invalidateDocuments(qc);
    expect(stale(qc, documentKeys.providerFiles('drive', 'plan'))).toBe(true);
    await new Promise((r) => setTimeout(r, 0));
    expect(searched).toBe(1);
    unsub();
  });

  it('an import shows the found file in PDT and on the ticket at once (PDT-949)', () => {
    const file = (reference: string) => ({ reference, title: reference, kind: 'doc' as const, url: null, modified: null, documentId: null, ticketIds: ['t0'] });
    const qc = new QueryClient();
    qc.setQueryData(documentKeys.providerFiles('drive', ''), { files: [file('a'), file('b')], cutShort: false, capped: false });
    qc.setQueryData(documentKeys.providerFiles('drive', 'pl'), { files: [file('a')], cutShort: false, capped: false });
    qc.setQueryData(documentKeys.providerFiles('local', ''), { files: [file('a')], cutShort: false, capped: false });
    markImported(qc, 'drive', 'a', 'd1', 't1');
    const found = (provider: string, q: string) =>
      qc.getQueryData<FoundFiles>(documentKeys.providerFiles(provider, q))!.files.map((f) => [f.reference, f.documentId, f.ticketIds]);
    expect(found('drive', '')).toEqual([['a', 'd1', ['t0', 't1']], ['b', null, ['t0']]]);
    expect(found('drive', 'pl')).toEqual([['a', 'd1', ['t0', 't1']]]);
    expect(found('local', '')).toEqual([['a', null, ['t0']]]);
  });

  it('turning a workflow on or off refreshes every built-in section by its own key', () => {
    const keys = [hostKeys.stuckAgents, NOTIFICATION_RULES, hostKeys.installUpdates, hostKeys.storageCleanup, pmKeys.checkpoint];
    const qc = cached(...keys);
    invalidateWorkflow(qc, 'w1');
    expect(keys.map((k) => stale(qc, k))).toEqual([true, true, true, true, true]);
  });

  it("a ticket tab doesn't poll while the ticket's own view does", () => {
    const qc = cached(ticketKeys.one('t1'));
    const query = qc.getQueryCache().find({ queryKey: ticketKeys.one('t1') })!;
    const tab = new QueryObserver(qc, { queryKey: ticketKeys.one('t1'), enabled: false });
    const unsubTab = tab.subscribe(() => {});
    expect(ticketTabPoll(query)).toBe(5000);
    const view = new QueryObserver(qc, { queryKey: ticketKeys.one('t1'), enabled: false });
    const unsubView = view.subscribe(() => {});
    expect(ticketTabPoll(query)).toBe(false);
    unsubView();
    expect(ticketTabPoll(query)).toBe(5000);
    unsubTab();
  });
});
