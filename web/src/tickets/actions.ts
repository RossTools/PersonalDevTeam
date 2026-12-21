import { createContext, useContext } from 'react';
import type { QueryClient } from '@tanstack/react-query';
import { toast, type ConfirmOptions, type ConfirmResult, type MenuEntry } from '@ui';
import { api, ApiError } from '../api/client';
import type { AttemptSummary } from '../api/gen/AttemptSummary';
import type { Ticket } from '../api/gen/Ticket';
import type { Priority } from '../api/gen/Priority';
import type { InboxItem } from '../api/gen/InboxItem';
import type { FinishRequest } from '../api/gen/FinishRequest';
import type { PullResult } from '../api/gen/PullResult';
import type { TicketPatch } from '../api/gen/TicketPatch';
import type { TicketStage } from '../api/gen/TicketStage';
import type { PipelineStage } from '../api/gen/PipelineStage';
import type { PartsProgress } from '../api/gen/PartsProgress';
import { PRIORITIES, PRIORITY_LABEL } from '../common/PriorityIcon';
import { STAGE_LABEL } from '../common/StageStepper';
import { runAction } from '../common/useAction';
import { invalidateWorktrees } from '../common/worktrees';
import { watchEntry } from '../common/Watch';
import type { WatchInfo } from '../api/gen/WatchInfo';
import { isClosed, nextPart, STAGES } from './model';
import { invalidateTickets, ticketKeys } from './queries';
import { plural } from '../common/text';
import { invalidateStorage, projectKeys } from '../projects/queries';
import { invalidateWorkspaces } from '../workspaces/queries';

/** Enough of a ticket to act on it (a backlog row or a full ticket). */
export interface TicketRef {
  id: string;
  projectId: string;
  key: string;
  title: string;
  stage: TicketStage;
  priority: Priority;
  /** Start chose "Wait until clear". */
  waiting?: boolean;
  /** Where a pipeline workflow has it. */
  pipelineStage?: PipelineStage | null;
  /** Auto-start passes it over: its start failed with this error. */
  pickupFailed?: string | null;
}

export { OpenSessionContext, OpenTicketContext, useOpenSession, useOpenTicket } from '../common/open';

/**
 * Opens the Start dialog for a ticket. `here`: started from the ticket's own tab, so its tabs open in the workspace on
 * screen (after the current tab) rather than at the end of the project workspace. AppShell provides it.
 */
export const StartTicketContext = createContext<(t: { id: string; projectId: string }, opts?: { here?: boolean }) => void>(() => {});
export const useStartTicket = () => useContext(StartTicketContext);

/** Start is offered for Draft, Ready and To do tickets with no active attempt; never for a parent (it starts its parts). */
export const canStart = (t: { stage: TicketStage; attempt: Pick<AttemptSummary, 'state'> | null; parts?: PartsProgress | null }) =>
  (t.stage === 'draft' || t.stage === 'ready' || t.stage === 'todo') && t.attempt?.state !== 'active' && !t.parts;

/**
 * "Start next part" on a parent: opens the Start dialog for its next part (see `nextPart`), or says why there is
 * none.
 */
export async function startNextPart(start: (t: { id: string; projectId: string }) => void, parent: { id: string; key: string }) {
  const p = await api.getTicket(parent.id);
  const next = nextPart(p.partList);
  if (typeof next === 'string') {
    toast.info(`${parent.key} has no part to start: ${next}.`);
    return;
  }
  start(next);
}

/** Draft, Ready and To do: moving a ticket with an active attempt to one stops its work (PDT-159). */
export const isBeforeWork = (s: TicketStage) => s === 'draft' || s === 'ready' || s === 'todo';

/**
 * Moves a ticket to another stage. A parent whose parts are still open can't close (409 `parts_open`): with
 * `confirm`, PDT offers to close the open parts as Won't do first, then moves the parent. Moving a ticket with an
 * active attempt back to Draft, Ready or To do stops its work (the server cancels its workflow runs, stops its
 * sessions and abandons the attempt): with `confirm`, PDT asks first. `t.attempt` saves looking the ticket up.
 */
export async function moveTicket(
  qc: QueryClient,
  t: Pick<TicketRef, 'id'> & { key?: string; attempt?: Pick<AttemptSummary, 'state' | 'branch'> | null },
  stage: TicketStage,
  confirm?: Confirm,
) {
  let key = t.key ?? '';
  if (confirm && isBeforeWork(stage)) {
    let attempt = t.attempt;
    if (attempt === undefined) {
      const full = await api.getTicket(t.id);
      (attempt = full.attempt), (key = full.key);
    }
    if (attempt?.state === 'active') {
      const { ok } = await confirm({
        title: `Stop ${key}'s work?`,
        body: `Moving it to ${STAGE_LABEL[stage]} cancels its workflow run, stops its sessions and abandons the attempt on ${attempt.branch}. The worktree, branch and sessions are kept.`,
        action: `Stop and move to ${STAGE_LABEL[stage]}`,
        danger: true,
      });
      if (!ok) return null;
    }
  }
  try {
    return await patchTicket(qc, t.id, { stage });
  } catch (e) {
    if (!(confirm && e instanceof ApiError && e.code === 'parts_open')) throw e;
    const p = await api.getTicket(t.id);
    const open = p.partList.filter((x) => !isClosed(x.stage));
    const { ok } = await confirm({
      title: `${p.key} still has open parts`,
      body: `${open.map((x) => `${x.key} ${x.title}`).join(', ')} ${open.length === 1 ? 'is' : 'are'} not closed. Close ${open.length === 1 ? 'it' : 'them'} as Won't do and move ${p.key} to ${STAGE_LABEL[stage]}?`,
      action: `Close ${open.length === 1 ? 'it' : 'them'} and move`,
    });
    if (!ok) return null;
    await api.bulkTickets({ ids: open.map((x) => x.id), action: 'stage', value: 'wont_do' });
    return patchTicket(qc, t.id, { stage });
  }
}

export async function patchTicket(qc: QueryClient, id: string, patch: TicketPatch) {
  const before = qc.getQueryData<Ticket>(ticketKeys.one(id))?.stage;
  const t = await api.updateTicket(id, patch);
  qc.setQueryData(ticketKeys.one(id), t);
  invalidateTickets(qc, [id]);
  // A ticket tab's title follows the ticket.
  void invalidateWorkspaces(qc);
  // Won't do removes the attempt's worktree and branch as the project says; moving back out of it may start again.
  if (patch.stage && (patch.stage === 'wont_do' || before === 'wont_do' || before === undefined)) invalidateWorktreeLists(qc, t.projectId);
  return t;
}

/** After a write that may remove a ticket's worktree and branch: the lists that show them, and storage. */
function invalidateWorktreeLists(qc: QueryClient, projectId: string) {
  invalidateWorktrees(qc, projectId);
  void qc.invalidateQueries({ queryKey: projectKeys.branches(projectId) });
  void invalidateStorage(qc);
}

/** "Wait until clear" (Start's Wait) or stop waiting; the result toasts. */
export async function setWaiting(qc: QueryClient, t: Pick<TicketRef, 'id' | 'key'>, waiting: boolean) {
  const fresh = await patchTicket(qc, t.id, { waiting });
  toast.success(waiting ? `${t.key} will wait until clear` : `${t.key} stopped waiting`);
  return fresh;
}

/** "Stop waiting", for menus of a waiting ticket. */
const stopWaitingEntry = (qc: QueryClient, t: Pick<TicketRef, 'id' | 'key'>): MenuEntry => ({
  label: 'Stop waiting',
  onSelect: () => void runAction(() => setWaiting(qc, t, false)),
});

/** Try again: auto-start forgets the ticket's failed start, and its next run tries it; the result toasts. */
export async function retryAutoStart(qc: QueryClient, t: Pick<TicketRef, 'id' | 'key'>) {
  await api.retryAutoStart(t.id);
  invalidateTickets(qc, [t.id]);
  toast.success(`Auto-start will try ${t.key} again`);
}

/** "Try auto-start again", for menus of a ticket auto-start passes over after a failed start. */
const retryAutoStartEntry = (qc: QueryClient, t: Pick<TicketRef, 'id' | 'key'>): MenuEntry => ({
  label: 'Try auto-start again',
  onSelect: () => void runAction(() => retryAutoStart(qc, t)),
});

type Confirm = (o: ConfirmOptions) => Promise<ConfirmResult>;

/** Asks, then deletes the ticket (its tab goes with it). Resolves true when it was deleted. */
async function deleteTicket(confirm: Confirm, qc: QueryClient, t: Pick<TicketRef, 'id' | 'key' | 'title'>): Promise<boolean> {
  const { ok } = await confirm({
    title: `Delete ${t.key}?`,
    body: `“${t.title}”, its comments and its links are deleted. This can't be undone.`,
    action: 'Delete ticket',
    danger: true,
  });
  if (!ok) return false;
  await api.deleteTicket(t.id);
  qc.removeQueries({ queryKey: ticketKeys.one(t.id) });
  invalidateTickets(qc);
  void invalidateWorkspaces(qc);
  return true;
}

/**
 * "Move to ›": every stage but the ticket's own (with `confirm`, closing a parent offers to close its parts, and
 * moving one at work back asks before stopping it).
 */
function moveToEntries(qc: QueryClient, t: TicketRef & { attempt?: Pick<AttemptSummary, 'state' | 'branch'> | null }, confirm?: Confirm): MenuEntry[] {
  return STAGES.filter((s) => s !== t.stage).map((s) => ({
    label: STAGE_LABEL[s],
    onSelect: () => void runAction(() => moveTicket(qc, t, s, confirm)),
  }));
}

function priorityEntries(qc: QueryClient, t: TicketRef): MenuEntry[] {
  return PRIORITIES.map((p) => ({
    label: PRIORITY_LABEL[p],
    disabled: p === t.priority,
    onSelect: () => void runAction(() => patchTicket(qc, t.id, { priority: p })),
  }));
}

/** A ticket a menu acts on: its attempt and parts add the entries that need them. */
type MenuTicket = TicketRef & { attempt?: Pick<AttemptSummary, 'id' | 'state' | 'branch'> | null; parts?: PartsProgress | null };

/**
 * A ticket's menu, the one home of its entries (backlog row right-click / long press, board cards, the peek's ⋯, the
 * tab's ⋯ and the phone's top bar): Watch, Open, Start…, Refine, Stop waiting, Try auto-start again, Move to ›,
 * Priority ›, Start next part, Make into parts…, Merge…, Create GitHub issue…, Abandon attempt…, Move to top / bottom,
 * Delete…. Each option adds its entry where the ticket allows it.
 */
export function ticketMenu(opts: {
  qc: QueryClient;
  confirm: Confirm;
  ticket: MenuTicket;
  /** Adds Watch / Stop watching, from the ticket's watches. */
  watch?: { watches: WatchInfo[] | undefined };
  onOpen?: () => void;
  /** Adds Start… (when the ticket can be started). */
  onStart?: () => void;
  /** Adds Start next part (an open parent), opening the Start dialog with this. */
  startPart?: (t: { id: string; projectId: string }) => void;
  /** Adds Make into parts… (callers offer it only where `canMakeParts` allows). */
  onMakeParts?: () => void;
  /** Adds Merge… (while an attempt is active). */
  onMerge?: () => void;
  /** Adds Create GitHub issue… (callers offer it where the project's forge can file one). */
  onFileIssue?: () => void;
  /** Adds Abandon attempt… (while an attempt is active). */
  abandon?: boolean;
  /** Adds Move to top / bottom (the backlog sorted by rank). */
  rank?: boolean;
  onDeleted?: () => void;
}): MenuEntry[] {
  const { qc, confirm, ticket: t, startPart } = opts;
  const active = t.attempt?.state === 'active' ? t.attempt : null;
  const rankTo = (to: 'top' | 'bottom') => () =>
    void runAction(async () => {
      await api.rankTicket(t.id, { to });
      invalidateTickets(qc, [t.id]);
    });
  return [
    ...(opts.watch ? [watchEntry(qc, { ticket: t.id }, opts.watch.watches)] : []),
    ...(opts.onOpen ? [{ label: 'Open', onSelect: opts.onOpen }] : []),
    ...(opts.onStart ? [{ label: 'Start…', onSelect: opts.onStart }] : []),
    ...(canRefine(t) ? [{ label: 'Refine with an agent…', hint: 'An agent sharpens the description and Done when', onSelect: () => void runAction(() => refineTicket(qc, t)) }] : []),
    ...(t.waiting ? [stopWaitingEntry(qc, t)] : []),
    ...(t.pickupFailed ? [retryAutoStartEntry(qc, t)] : []),
    { submenu: 'Move to', entries: moveToEntries(qc, t, confirm) },
    { submenu: 'Priority', entries: priorityEntries(qc, t) },
    ...(startPart && t.parts && !isClosed(t.stage)
      ? [{ label: 'Start next part', onSelect: () => void runAction(() => startNextPart(startPart, t)) }]
      : []),
    ...(opts.onMakeParts ? [{ label: 'Make into parts…', onSelect: opts.onMakeParts }] : []),
    ...(active && opts.onMerge ? [{ label: 'Merge…', onSelect: opts.onMerge }] : []),
    ...(opts.onFileIssue ? [{ label: 'Create GitHub issue…', onSelect: opts.onFileIssue }] : []),
    ...(active && opts.abandon
      ? [{ label: 'Abandon attempt…', onSelect: () => void runAction(() => abandonAttempt(confirm, qc, t, active)) }]
      : []),
    ...(opts.rank
      ? [{ label: 'Move to top', onSelect: rankTo('top') }, { label: 'Move to bottom', onSelect: rankTo('bottom') }]
      : []),
    { separator: true },
    {
      label: 'Delete…',
      danger: true,
      onSelect: () => void runAction(async () => {
        if (await deleteTicket(confirm, qc, t)) opts.onDeleted?.();
      }),
    },
  ];
}

/** Whether Refine applies: a Draft or Ready ticket not being refined already. */
function canRefine(t: Pick<TicketRef, 'stage' | 'pipelineStage'>): boolean {
  return (t.stage === 'draft' || t.stage === 'ready') && t.pipelineStage !== 'refine';
}

/** A ticket's stage actions, the same on a phone's bottom bar and the desktop peek's footer. */
export type TicketAction = 'refine' | 'start' | 'open' | 'accept';

/**
 * The stage's actions, the last one primary: Draft/Ready → Refine · Start; To do → Start; In progress → Accept… while
 * its Accept gate waits in the Inbox, else Open in workspace (with an active attempt); Done and Won't do → none.
 */
export function ticketActions(t: Ticket, acceptOpen: boolean): TicketAction[] {
  if (isClosed(t.stage)) return [];
  if (t.stage === 'in_progress') {
    if (acceptOpen) return ['accept'];
    return t.attempt?.state === 'active' ? ['open'] : [];
  }
  return [...(canRefine(t) ? ['refine' as const] : []), ...(canStart(t) ? ['start' as const] : [])];
}

/** The ticket's Accept gate in the Inbox (under Ready to accept), if one waits. */
export function acceptGate(items: InboxItem[], ticketId: string): InboxItem | null {
  return items.find((i) => i.ticketId === ticketId && i.group === 'accept' && i.choices.some((c) => c.primary)) ?? null;
}

/** Asks the project's pipeline to refine the ticket (its Refiner, or the user when that stage is manual). */
export async function refineTicket(qc: QueryClient, t: Pick<TicketRef, 'id' | 'key'>) {
  const fresh = await api.refineTicket(t.id);
  qc.setQueryData(ticketKeys.one(t.id), fresh);
  invalidateTickets(qc, [t.id]);
  toast.success(`${t.key} is being refined.`);
}

/**
 * Asks, then abandons the ticket's active attempt: its workflow run is cancelled, its sessions stop and its pull
 * request closes; the worktree, branch and workspace go as the project says, unless they hold work not pushed.
 */
export async function abandonAttempt(confirm: Confirm, qc: QueryClient, t: Pick<Ticket, 'id' | 'key'>, attempt: Pick<AttemptSummary, 'id' | 'branch'>) {
  const { ok } = await confirm({
    title: `Abandon ${t.key}'s attempt?`,
    body: `The attempt on ${attempt.branch} ends: its workflow run is cancelled, its sessions stop and its pull request closes. Its worktree and branch are removed, as the project's "On Won't do" setting says, unless they hold work not committed or not pushed. The ticket can be started again.`,
    action: 'Abandon attempt',
    danger: true,
  });
  if (!ok) return;
  const fresh = await api.abandonAttempt(attempt.id);
  qc.setQueryData(ticketKeys.one(t.id), fresh);
  invalidateTickets(qc, [t.id]);
  invalidateWorktreeLists(qc, fresh.projectId);
}

/** Asks, then removes an ended attempt's kept worktree (uncommitted changes and all), its branch and workspace. */
export async function cleanUpAttempt(confirm: Confirm, qc: QueryClient, t: Pick<Ticket, 'id' | 'key'>, attempt: Pick<AttemptSummary, 'id' | 'branch'>) {
  const { ok } = await confirm({
    title: `Clean up ${t.key}'s worktree?`,
    body: `The worktree of ${attempt.branch} is removed with any changes not committed, and the branch is deleted (also on the remote, when PDT pushed it and nothing more is there).`,
    action: 'Clean up',
    danger: true,
  });
  if (!ok) return;
  const fresh = await api.cleanUpAttempt(attempt.id);
  qc.setQueryData(ticketKeys.one(t.id), fresh);
  invalidateTickets(qc, [t.id]);
  invalidateWorktreeLists(qc, fresh.projectId);
}

/** The base branch's pull, for the toast: a sentence to add to the success, or a problem to show on its own. */
function pullNote(r: PullResult | null): { done?: string; problem?: string } {
  if (!r) return { problem: 'The base branch could not be pulled.' };
  const b = r.branch;
  const why = r.message?.split('\n')[0]?.trim();
  switch (r.outcome) {
    case 'updated':
      return { done: `${b} is pulled.` };
    case 'up_to_date':
      return { done: `${b} is up to date.` };
    case 'diverged':
      return { problem: `${b} was not pulled: it has commits origin doesn't, and origin has commits it doesn't.` };
    case 'blocked':
      return { problem: `${b} was not pulled${why ? `: ${why}` : '; its checkout has changes in the way.'}` };
    case 'fetch_failed':
      return { problem: `${b} was not pulled: fetching it from origin failed${why ? ` (${why})` : ''}.` };
    default:
      return {};
  }
}

/**
 * The merged banner's action, through the server's `ticket.finish` (PDT-76): moves the ticket to Done, stops and
 * removes the sessions and runs in its worktree and workspace, removes the worktree, deletes the workspace Start made
 * and pulls the base branch (fast-forward only, PDT-56). The server checks first and changes nothing while something
 * would be lost: running sessions or runs (asked once, then stopped) and uncommitted changes (asked, then discarded).
 * Declining either moves the ticket to Done and keeps the rest. Results toast. `deleteBranch` also deletes the branch
 * with the worktree (Merge…'s choice).
 */
export async function finishMerged(confirm: Confirm, qc: QueryClient, t: Ticket, opts: { deleteBranch?: boolean } = {}) {
  const req: FinishRequest = { stopRunning: false, discardChanges: false, deleteBranch: !!opts.deleteBranch, keepWorktree: false };
  const workspace = !!t.attempt?.workspaceId;
  let r = await api.finishTicket(t.id, req);
  while (r.outcome === 'blocked' && r.blocked) {
    const b = r.blocked;
    if (b.sessions + b.runs > 0) {
      const n = b.sessions + b.runs;
      const what = [b.sessions && plural(b.sessions, 'session'), b.runs && plural(b.runs, 'run')].filter(Boolean).join(' and ');
      const { ok } = await confirm({
        title: `Stop ${t.key}'s sessions?`,
        body: `${what} ${n === 1 ? 'is' : 'are'} still running. Stop and remove ${n === 1 ? 'it' : 'them'}, the worktree${workspace ? ' and the workspace' : ''}?`,
        action: 'Stop and remove',
        danger: true,
      });
      if (ok) req.stopRunning = true;
      else req.keepWorktree = true;
    } else if (b.dirty) {
      const { ok } = await confirm({
        title: 'The worktree has uncommitted changes',
        body: `${t.attempt?.branch ?? 'The branch'} has changes that were never committed. Removing the worktree discards them.`,
        action: 'Discard and remove',
        danger: true,
      });
      if (ok) req.discardChanges = true;
      else req.keepWorktree = true;
    } else break;
    r = await api.finishTicket(t.id, req);
  }
  invalidateTickets(qc, [t.id]);
  invalidateWorktreeLists(qc, t.projectId);
  if (r.branchNote) toast.info(r.branchNote);
  const removed = [r.worktreeRemoved && 'worktree', r.workspaceRemoved && 'workspace'].filter(Boolean);
  const message =
    r.outcome === 'kept'
      ? `${t.key} moved to Done; the worktree was kept.`
      : removed.length
        ? `${t.key} is done and its ${removed.join(' and ')} ${removed.length === 1 ? 'is' : 'are'} removed.`
        : `${t.key} moved to Done.`;
  const note = pullNote(r.pull);
  (r.outcome === 'kept' ? toast.info : toast.success)(note.done ? `${message} ${note.done}` : message);
  if (note.problem) toast.info(note.problem);
}
