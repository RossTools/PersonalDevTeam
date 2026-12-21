// Test data for the ticket screens.
import type { AttemptSummary } from '../api/gen/AttemptSummary';
import type { Project } from '../api/gen/Project';
import type { Ticket } from '../api/gen/Ticket';
import type { TicketEvent } from '../api/gen/TicketEvent';
import type { TicketPage } from '../api/gen/TicketPage';
import type { TicketStage } from '../api/gen/TicketStage';
import type { TicketSummary } from '../api/gen/TicketSummary';
import type { TicketAction } from './actions';

export const project: Project = {
  id: 'p1', name: 'Alpha', key: 'ALP', repoPath: '/r', baseBranch: 'main', createdAt: 1, forge: null, kind: 'repo',
};

export function summary(n: number, over: Partial<TicketSummary> = {}): TicketSummary {
  return {
    id: `t${n}`, projectId: project.id, key: `ALP-${n}`, number: n, title: `Ticket ${n}`, stage: 'draft', priority: 'none',
    labels: [], areas: [], rank: `a${String(n).padStart(4, '0')}`, waiting: false, clearToStart: false, blockedBy: 0, attempt: null, overlap: 'none', overlapWith: [],
    createdAt: 1, updatedAt: 1, closedAt: null, parent: null, parts: null, pipelineStage: null, agent: null, autoStartAt: null, pickupHold: null, pickupPaused: null, pickupFailed: null, external: [], source: 'user', admitted: false, createdBy: null, proposed: false, ...over,
  };
}

export function ticket(n: number, over: Partial<Ticket> = {}): Ticket {
  return { ...summary(n), description: '', links: [], attempts: [], defaultBranch: `pdt/ALP-${n}-ticket-${n}`, sessions: [], overlaps: [], partList: [], webLinks: [], createdBy: null, ...over };
}

export const page = (items: TicketSummary[], nextCursor: string | null = null, total = items.length): TicketPage => ({ items, nextCursor, total });

export function event(id: string, over: Partial<TicketEvent> = {}): TicketEvent {
  return { id, ticketId: 't1', kind: 'created', actor: 'user', body: null, data: null, createdAt: 1, agent: null, proposedBy: null, ...over };
}

/** The query of a request path, as an object. */
export const params = (path: string) => Object.fromEntries(new URLSearchParams(path.split('?')[1] ?? ''));

/** A ticket's actions by stage, the last one primary: the phone's bottom bar and the desktop peek both follow it. */
export const STAGE_ACTIONS = [
  ['draft', ['refine', 'start']],
  ['ready', ['refine', 'start']],
  ['todo', ['start']],
  ['in_progress', ['open']],
  ['done', []],
  ['wont_do', []],
] as const satisfies readonly (readonly [TicketStage, readonly TicketAction[]])[];

/** Ticket 1 at a stage, with an active attempt when it is In progress. */
export function stageTicket(stage: TicketStage, over: Partial<Ticket> = {}): Ticket {
  const attempt: AttemptSummary = {
    id: 'a1', branch: 'pdt/ALP-1-ticket-1', baseBranch: 'main', worktreeId: 'w1', state: 'active', createdAt: 1, endedAt: null,
    lastHead: null, workspaceId: null, ci: null, pr: null,
  };
  return ticket(1, { stage, ...(stage === 'in_progress' ? { attempt, attempts: [attempt] } : {}), ...over });
}
