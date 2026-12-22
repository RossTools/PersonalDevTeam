// Workflows: their query keys, and what a write to one marks stale.
import { useQuery, type QueryClient } from '@tanstack/react-query';
import { api } from '../api/client';
import { POLL } from '../common/poll';
import type { WorkflowDetail } from '../api/gen/WorkflowDetail';
import { hostKeys } from '../host/queries';
import { NOTIFICATION_RULES } from '../notifications/queries';
import { pmKeys } from '../pm/queries';

export const workflowKeys = {
  all: ['workflows'] as const,
  one: (id: string) => ['workflow', id] as const,
  versions: (id: string) => ['workflow-versions', id] as const,
  version: (id: string, version: number) => ['workflow-version', id, version] as const,
  diff: (id: string, from: number, to: number) => ['workflow-diff', id, from, to] as const,
  /** Every workflow's runs (`runs(id)` one workflow's). */
  allRuns: ['workflow-runs'] as const,
  runs: (id: string) => ['workflow-runs', id] as const,
  /** A workflow's runs list, with or without the quiet ones. */
  runList: (id: string, quiet: boolean) => ['workflow-runs', id, { quiet }] as const,
  run: (runId: string) => ['workflow-run', runId] as const,
  templates: ['workflow-templates'] as const,
  template: (id: string) => ['workflow-template', id] as const,
  catalog: ['workflow-catalog'] as const,
  check: (text: string) => ['workflow-check', text] as const,
  export: (ids: string[]) => ['workflow-export', ids] as const,
  /** The host's recent events, for a dry run's payload. */
  recentEvents: ['events', 'recent'] as const,
};

/**
 * A workflow run, followed every 2 s while it runs or waits (the run's page and a conversation's card share it). A
 * finished run is still followed, as often as the runs list: the server reopens one (Resume in the Inbox, an agent's
 * late outcome, a stuck step restarted), and Retry on a page still saying "failed" would act on a run already going.
 * `followFinished: false` stops following once it ends (a conversation's card: many of them, and no Retry).
 */
export function useWorkflowRun(runId: string | null, { followFinished = true }: { followFinished?: boolean } = {}) {
  return useQuery({
    queryKey: workflowKeys.run(runId ?? ''),
    queryFn: () => api.getWorkflowRun(runId!),
    enabled: !!runId,
    refetchInterval: (q) => (q.state.data && ['running', 'waiting'].includes(q.state.data.status) ? POLL.live : followFinished && POLL.steady),
  });
}

/**
 * The Settings sections that show a built-in workflow: whether it is on and whether it is customized (Settings →
 * Agents, Notifications, Updates, Storage, PM). Each key is its area's; read when called, since notifications/queries
 * imports this module.
 */
const builtinViews = () => [hostKeys.stuckAgents, NOTIFICATION_RULES, hostKeys.installUpdates, hostKeys.storageCleanup, pmKeys.checkpoint];

/** After a workflow is made, saved, copied or deleted: the list and the Settings sections that show a built-in. */
export function invalidateWorkflows(qc: QueryClient) {
  void qc.invalidateQueries({ queryKey: workflowKeys.all });
  for (const queryKey of builtinViews()) void qc.invalidateQueries({ queryKey });
}

/**
 * After a workflow is turned on or off: the list, its page, and the Settings sections that show a built-in (PDT-451),
 * whichever of them changed it.
 */
export function invalidateWorkflow(qc: QueryClient, id: string) {
  void qc.invalidateQueries({ queryKey: workflowKeys.one(id) });
  invalidateWorkflows(qc);
}

/** After a save that answers with the workflow as it is now: its page has it; the list and its versions refetch. */
export function savedWorkflow(qc: QueryClient, d: WorkflowDetail) {
  qc.setQueryData(workflowKeys.one(d.id), d);
  invalidateWorkflows(qc);
  void qc.invalidateQueries({ queryKey: workflowKeys.versions(d.id) });
}
