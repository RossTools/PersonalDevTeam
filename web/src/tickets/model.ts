// Pure helpers for the Tickets view and the ticket tab: filters and the list query, saved filters, grouping, link
// and timeline wording.
import type { FetchFailed } from '../api/gen/FetchFailed';
import type { LinkedTicket } from '../api/gen/LinkedTicket';
import type { Priority } from '../api/gen/Priority';
import type { MergeUpdateHow } from '../api/gen/MergeUpdateHow';
import type { NoticeKind } from '../api/gen/NoticeKind';
import type { TicketEvent } from '../api/gen/TicketEvent';
import type { TicketQuery } from '../api/gen/TicketQuery';
import type { TicketSort } from '../api/gen/TicketSort';
import type { TicketStage } from '../api/gen/TicketStage';
import type { TicketSummary } from '../api/gen/TicketSummary';
import { PRIORITIES, PRIORITY_LABEL } from '../common/PriorityIcon';
import { STAGE_LABEL, stageLabel } from '../common/StageStepper';
import { plural } from '../common/text';

export const STAGES: TicketStage[] = ['draft', 'ready', 'todo', 'in_progress', 'done', 'wont_do'];
export const OPEN_STAGES: TicketStage[] = ['draft', 'ready', 'todo', 'in_progress'];
/** What the backlog shows by default: tickets not on the board yet. */
export const BACKLOG_STAGES: TicketStage[] = ['draft', 'ready'];
export const isClosed = (s: TicketStage) => s === 'done' || s === 'wont_do';

// ---------------------------------------------------------------------------------------------------------------
// Parts (PDT-38)

/**
 * The part "Start next part" starts (pdtd's rule, pdt-core `parts::next_part`): the first open part, in rank order,
 * with no active or merged attempt and no open blockers. A string says why there is none.
 */
export function nextPart(parts: TicketSummary[]): TicketSummary | string {
  if (parts.length === 0) return 'it has no parts';
  if (parts.every((p) => isClosed(p.stage))) return 'all its parts are closed';
  const startable = parts.filter((p) => !isClosed(p.stage) && p.attempt?.state !== 'active' && p.attempt?.state !== 'merged');
  const next = startable.find((p) => p.blockedBy === 0);
  if (next) return next;
  return startable.length > 0
    ? `its next parts are blocked: ${startable.map((p) => p.key).join(', ')}`
    : 'every open part is started or merged';
}

/**
 * The parts a description plans: the top-level list items under the first heading whose text contains "Scope" or
 * "Parts" (until the next heading of that level or higher). An item that starts with a bold lead
 * (`**5a — Claude conversations**: …`) is just the bold text; otherwise its first line, without trailing colon.
 */
export function scopeParts(markdown: string): string[] {
  const lines = markdown.split(/\r?\n/);
  const start = lines.findIndex((l) => /^#{1,6}\s/.test(l) && /scope|parts/i.test(l));
  if (start < 0) return [];
  const level = lines[start].match(/^#+/)![0].length;
  const out: string[] = [];
  for (const line of lines.slice(start + 1)) {
    const h = line.match(/^(#{1,6})\s/);
    if (h && h[1].length <= level) break;
    const item = line.match(/^(?:[-*+]|\d+[.)])\s+(.*)$/);
    if (!item) continue;
    const text = item[1].trim();
    const bold = text.match(/^\*\*(.+?)\*\*/) ?? text.match(/^__(.+?)__/);
    const title = (bold ? bold[1] : text).replace(/[:：]\s*$/, '').trim();
    if (title) out.push(title.slice(0, 200));
  }
  return out;
}

export type GroupBy = 'none' | 'stage' | 'priority' | 'label';

export interface BacklogFilters {
  /** Empty: every stage. */
  stages: TicketStage[];
  priorities: Priority[];
  /** All of them must match. */
  labels: string[];
  /** true: only blocked tickets; false: only unblocked ones; null: either. */
  blocked: boolean | null;
  /** true: only tickets with an overlap or conflict; false: only those with none; null: either. */
  conflicts: boolean | null;
  group: GroupBy;
  sort: TicketSort;
  /** Search text (FTS prefix words, or a key). */
  q: string;
}

export const DEFAULT_FILTERS: BacklogFilters = {
  stages: BACKLOG_STAGES, priorities: [], labels: [], blocked: null, conflicts: null, group: 'none', sort: 'rank', q: '',
};

/**
 * Filters as stored, made whole. Before the default stages were explicit, no stages meant Draft and Ready, and
 * `showClosed` with no stages meant every stage (PDT-672).
 */
export function normaliseFilters(raw: Partial<BacklogFilters> & { showClosed?: unknown }): BacklogFilters {
  const { showClosed, ...rest } = raw;
  const f = { ...DEFAULT_FILTERS, ...rest };
  if (showClosed !== undefined && f.stages.length === 0 && !showClosed) f.stages = BACKLOG_STAGES;
  return f;
}

/** The stages picked, in stage order. */
const inOrder = (stages: TicketStage[]) => STAGES.filter((s) => stages.includes(s));

/** The same stages, in any order. */
export const sameStages = (a: TicketStage[], b: TicketStage[]) => inOrder(a).join() === inOrder(b).join();

/** Every stage: none picked, or all of them. */
export const allStages = (stages: TicketStage[]) => inOrder(stages).length === 0 || inOrder(stages).length === STAGES.length;

/** The stage filter in words: "Draft, Ready", "All open", "All", "Ready", "3 stages". */
export function stagesText(stages: TicketStage[]): string {
  const picked = inOrder(stages);
  if (allStages(picked)) return 'All';
  if (sameStages(picked, OPEN_STAGES)) return 'All open';
  return picked.length <= 2 ? picked.map((s) => STAGE_LABEL[s]).join(', ') : `${picked.length} stages`;
}

/** Rows per page of the backlog. */
const PAGE_SIZE = 100;

/** The `GET /api/tickets` query for a scope (one project, or every project with null) and filters. */
export function toQuery(projectId: string | null, f: BacklogFilters, limit = PAGE_SIZE): TicketQuery {
  const q: TicketQuery = { limit };
  if (projectId) q.project = projectId;
  if (!allStages(f.stages)) q.stage = inOrder(f.stages).join(',');
  Object.assign(q, boardFilterQuery(f));
  if (f.sort !== 'rank') q.sort = f.sort;
  return q;
}

/** The filters the Board applies to its cards: the backlog's, without stage, grouping and sorting (the columns are the stages). */
export type BoardFilters = Pick<BacklogFilters, 'q' | 'priorities' | 'labels' | 'blocked' | 'conflicts'>;

/** The query fields that narrow every Board column to `f`. */
export function boardFilterQuery(f: BoardFilters): Partial<TicketQuery> {
  const q: Partial<TicketQuery> = {};
  if (f.priorities.length > 0) q.priority = f.priorities.join(',');
  if (f.labels.length > 0) q.label = f.labels.join(',');
  if (f.blocked !== null) q.blocked = f.blocked;
  if (f.conflicts !== null) q.conflicts = f.conflicts;
  if (f.q.trim()) q.q = f.q.trim();
  return q;
}

/** Ranks are per project: drag and Alt+↑/↓ only make sense in one project's list, sorted by rank, not grouped. */
export const canRank = (projectId: string | null, f: BacklogFilters) => !!projectId && f.sort === 'rank' && f.group === 'none';

/**
 * How many filters differ from the default (Draft and Ready): search, grouping and sorting don't count, nor the stages
 * on the Board (its columns are the stages).
 */
export const filterCount = (f: BacklogFilters, board = false) =>
  [!board && !sameStages(f.stages, BACKLOG_STAGES), f.priorities.length > 0, f.labels.length > 0, f.blocked !== null, f.conflicts !== null]
    .filter(Boolean).length;

/** True when nothing narrows or widens the list beyond the default (Draft and Ready tickets). */
export const isDefaultFilter = (f: BacklogFilters) => filterCount(f) === 0 && !f.q.trim();

// ---------------------------------------------------------------------------------------------------------------
// Grouping

export interface Group {
  id: string;
  title: string;
  items: TicketSummary[];
}

/**
 * The loaded rows in groups, in a fixed order (stage flow, priority high → none, labels A → Z then "No label"). A
 * ticket with several labels is listed under its first one (a row can appear only once in the list).
 */
export function groupTickets(items: TicketSummary[], by: Exclude<GroupBy, 'none'>): Group[] {
  const groups = new Map<string, TicketSummary[]>();
  const keyOf = (t: TicketSummary) => (by === 'stage' ? t.stage : by === 'priority' ? t.priority : t.labels[0] ?? '');
  for (const t of items) {
    const k = keyOf(t);
    groups.set(k, [...(groups.get(k) ?? []), t]);
  }
  const order: string[] =
    by === 'stage' ? STAGES : by === 'priority' ? PRIORITIES : [...groups.keys()].filter((k) => k).sort().concat('');
  const title = (k: string) =>
    by === 'stage' ? STAGE_LABEL[k as TicketStage] : by === 'priority' ? PRIORITY_LABEL[k as Priority] : k || 'No label';
  return order.filter((k) => groups.has(k)).map((k) => ({ id: k || 'none', title: title(k), items: groups.get(k)! }));
}

// ---------------------------------------------------------------------------------------------------------------
// Keys

/** A ticket key's pattern (`PDT-12`, any case), unanchored, to build other patterns from. */
export const TICKET_KEY = '[A-Za-z][A-Za-z0-9]*-\\d+';

const KEY_RE = new RegExp(`^${TICKET_KEY}$`);

/** A ticket key (`PDT-12`, any case), not an id. */
export const isTicketKey = (s: string) => KEY_RE.test(s);

const GO_TO_RE = new RegExp(`^(${TICKET_KEY}|#?\\d+)$`);

/** `PDT-12`, `pdt-12`, `#12` or `12`: worth asking the API for (the palette's Go to). */
export const looksLikeKey = (q: string) => GO_TO_RE.test(q.trim());

// ---------------------------------------------------------------------------------------------------------------
// Saved filters (per browser)

export interface SavedFilter {
  id: string;
  name: string;
  /** The project it was saved in; null for all projects. */
  projectId: string | null;
  filters: BacklogFilters;
  /** Shipped with PDT: always listed, never stored or deleted, and applied to the project on screen. */
  builtin?: boolean;
}

/** The built-in saved filter: refined tickets that nothing stands in the way of. */
export const READY_TO_START: SavedFilter = {
  id: 'builtin:ready-to-start',
  name: 'Ready to start',
  projectId: null,
  builtin: true,
  filters: { ...DEFAULT_FILTERS, stages: ['ready'], blocked: false, conflicts: false },
};

/** The user's saved filters, kept in this browser. */
export const SAVED_KEY = 'pdt.tickets.savedFilters';

/** The stored saved filters, read back (the built-in one isn't stored). */
export function parseSavedFilters(raw: string): SavedFilter[] | undefined {
  const v: unknown = JSON.parse(raw);
  if (!Array.isArray(v)) return undefined;
  return v
    .filter((x) => x && typeof x.id === 'string' && typeof x.name === 'string' && x.filters && typeof x.filters === 'object' && !x.builtin)
    .map((x) => ({ id: x.id, name: x.name, projectId: x.projectId ?? null, filters: normaliseFilters(x.filters) }));
}

export const serializeSavedFilters = (list: SavedFilter[]) => JSON.stringify(list.filter((f) => !f.builtin));

// ---------------------------------------------------------------------------------------------------------------
// Links and the timeline

export type LinkRole = 'blockedBy' | 'blocks' | 'related';

export const LINK_ROLE_LABEL: Record<LinkRole, string> = { blockedBy: 'Blocked by', blocks: 'Blocks', related: 'Related' };

export const linkRole = (l: Pick<LinkedTicket, 'kind' | 'direction'>): LinkRole =>
  l.kind === 'relates' ? 'related' : l.direction === 'outgoing' ? 'blocks' : 'blockedBy';

/**
 * The API call that adds or removes a link of `role` between `self` and `other`: `blocks` links go from the blocker,
 * so "blocked by X" is X's link to this ticket.
 */
export function linkCall(selfId: string, otherId: string, role: LinkRole): { from: string; to: string; kind: 'blocks' | 'relates' } {
  if (role === 'blockedBy') return { from: otherId, to: selfId, kind: 'blocks' };
  return { from: selfId, to: otherId, kind: role === 'blocks' ? 'blocks' : 'relates' };
}

interface LinkData { kind?: string; direction?: string; key?: string; system?: string; url?: string; label?: string }
interface MovedData { from?: string; to?: string }
interface EditedData { fields?: string[] }
interface WaitingData { waiting?: boolean }
interface StartedData { fetchFailed?: FetchFailed }

/** Why a Start's branch may be behind its base: it couldn't fetch the base first (the toast and the timeline say it). */
export function fetchFailedNote(f: FetchFailed): string {
  const waiting = f.settingsWaiting
    ? ' A setting in this repository waits on your approval in the Inbox; fetches leave it out until you approve it.'
    : '';
  return `Couldn't fetch ${f.base} first, so the branch may be behind it: ${f.error}${waiting}`;
}
interface OverlapData { files?: string[]; level?: string; cleared?: boolean }

const stageName = (s: string | undefined) => (s ? stageLabel(s) : '?');

/** One line for a timeline entry ("Moved from Draft to Ready", "Linked: blocked by PDT-12"). */
/** What a `pr` event records (crates/pdt-api/src/workflow/nodes/session_send.rs and outbox.rs). */
interface PrEventData { notice?: NoticeKind; pr?: number | null; jobs?: string[]; told?: boolean }

const NOTICE_TITLE: Record<NoticeKind, string> = {
  ci_failed: 'CI failed', conflict: 'Conflicts with the base branch', queue_left: 'Left the merge queue', merged: 'Merged', behind: 'Behind its base branch',
  commented: 'Pull request comment', reviewed: 'Pull request review',
};

function prEventTitle(d: PrEventData | null): string {
  const what = d?.notice ? NOTICE_TITLE[d.notice] : 'Pull request';
  const pr = d?.pr ? ` (PR #${d.pr})` : '';
  const jobs = d?.jobs?.length ? `: ${d.jobs.join(', ')}` : '';
  return `${what}${pr}${jobs}${d?.told ? ' · told the agent' : ' · no agent running to tell'}`;
}

/** A tracker's name for people, from its plugin (`GitHub`, `Jira`). */
export type TrackerLabel = (system: string) => string | undefined;

export function eventTitle(e: TicketEvent, trackerLabel: TrackerLabel = () => undefined): string {
  const data = (e.data ?? {}) as LinkData & MovedData & EditedData & WaitingData & OverlapData & StartedData;
  switch (e.kind) {
    case 'created': return 'Created';
    case 'moved': return `Moved from ${stageName(data.from)} to ${stageName(data.to)}`;
    case 'edited': return data.fields?.length ? `Edited ${data.fields.join(', ')}` : 'Edited';
    case 'linked':
    case 'unlinked': {
      const did = e.kind === 'linked' ? 'Linked' : 'Unlinked';
      // An issue in a tracker (`{system, key, url}`: filed, imported or linked by hand).
      if (data.system) return `${did}: ${trackerLabel(data.system) ?? data.system} issue ${data.key ?? ''}`.trimEnd();
      // A plain link (`{url, label}`).
      if (data.url) return `${did}: ${data.label || data.url}`;
      const role = data.kind === 'relates' ? 'related to' : data.direction === 'incoming' ? 'blocked by' : 'blocks';
      return `${did}: ${role} ${data.key ?? 'a ticket'}`;
    }
    case 'comment': return 'Commented';
    case 'unblocked': return 'Unblocked';
    case 'started': return data.fetchFailed ? `Started from ${data.fetchFailed.base} as last fetched` : 'Started';
    case 'session': return 'Session';
    case 'merged': return 'Merged';
    case 'abandoned': return 'Abandoned';
    case 'overlap': {
      if (data.cleared) return `No longer overlaps ${data.key ?? 'a ticket'}`;
      const n = data.files?.length ?? 0;
      const what = data.level === 'conflict' ? 'Conflicts with' : 'Overlaps';
      return `${what} ${data.key ?? 'a ticket'}${n > 0 ? `: ${plural(n, 'shared file')}` : ''}`;
    }
    case 'waiting': return data.waiting === false ? 'Stopped waiting' : 'Waiting until clear';
    case 'pr': return prEventTitle(e.data as PrEventData | null);
    case 'parted': {
      const d = (e.data ?? {}) as { parentId?: string; parentKey?: string; partKey?: string; removed?: boolean };
      return e.ticketId === d.parentId
        ? `${d.removed ? 'Part removed' : 'Part added'}: ${d.partKey ?? 'a ticket'}`
        : `${d.removed ? 'No longer a part of' : 'Made a part of'} ${d.parentKey ?? 'a ticket'}`;
    }
    case 'feedback': {
      const n = (e.data as { count?: number } | null)?.count ?? 0;
      return `Sent ${plural(n, 'review comment')} to the agent`;
    }
    case 'review': return 'Approved the changes';
    case 'outcome': {
      const d = (e.data ?? {}) as { persona?: string; outcome?: string; by?: string };
      return `${d.persona ?? 'Agent'}: ${d.outcome ?? '?'}${d.by === 'user' ? ' (taken over by you)' : ''}`;
    }
    case 'outside_input': return outsideInputTitle((e.data ?? {}) as OutsideInputData);
    case 'merge_update': return mergeUpdateTitle((e.data ?? {}) as MergeUpdateData);
    case 'document': {
      const d = (e.data ?? {}) as { title?: string; summary?: string; tool?: string };
      if (d.tool === 'restore') return `${d.summary ?? 'Restored'} · “${d.title ?? 'a document'}”`;
      return `${d.summary ?? 'Changed'} · “${d.title ?? 'a document'}”, without asking`;
    }
    case 'ci_retry': return ciRetryTitle(e);
  }
}

/** What a `ci_retry` event records (crates/pdt-core/src/ci_retry.rs). */
interface CiRetryData {
  provider?: string;
  providerLabel?: string;
  head?: string;
  jobs?: string[];
}

/** An agent's retry of CI jobs on its head: `Coder retried Buildkite step “test” on 1a2b3c4`. */
function ciRetryTitle(e: TicketEvent): string {
  const d = (e.data ?? {}) as CiRetryData;
  const jobs = d.jobs ?? [];
  const unit = d.provider === 'buildkite' ? 'step' : 'job';
  const what = `${d.providerLabel ?? 'CI'} ${jobs.length === 1 ? unit : `${unit}s`} ${jobs.map((j) => `“${j}”`).join(', ')}`;
  return `${e.agent?.persona ?? 'An agent'} retried ${what}${d.head ? ` on ${d.head.slice(0, 7)}` : ''}`;
}

/** What a `merge_update` event records (crates/pdt-api/src/workflow/nodes/conflicts.rs). */
interface MergeUpdateData {
  how?: MergeUpdateHow;
  base?: string;
  files?: string[];
  regenerated?: string[];
  pr?: number | null;
}


/** How the branch was brought up to date with its base at merge time, or a conflict left for then. */
function mergeUpdateTitle(d: MergeUpdateData): string {
  const base = d.base ? ` ${d.base}` : ' the base';
  switch (d.how) {
    case 'deferred': return `Conflicts with the base branch${d.pr ? ` (PR #${d.pr})` : ''} · resolved at merge time`;
    case 'clean': return `Updated with${base} · merged cleanly, no agent`;
    case 'regenerated': return `Updated with${base} · regenerated ${(d.regenerated ?? []).join(', ') || 'generated files'}, no agent`;
    case 'conflict': return `Conflicts with${base} in ${plural(d.files?.length ?? 0, 'file')} · sent to the agent`;
    case 'agent': return `Conflicts with${base} resolved by the agent`;
    default: return 'Updated with the base branch';
  }
}

/** What an `outside_input` event records (crates/pdt-api/src/untrusted.rs and github.rs, PDT-202). */
interface OutsideInputData {
  held?: boolean;
  source?: string;
  author?: string;
  pr?: number | null;
  review?: boolean;
  via?: string;
  workflowName?: string | null;
}

const OUTSIDE_VIA: Record<string, string> = {
  prompt: 'in a workflow step\'s prompt',
  message: 'in a workflow\'s message',
  ticket: 'this ticket\'s description',
  parent: 'the description of the ticket it is part of',
  triage: 'triaged into this ticket',
};

function outsideInputTitle(d: OutsideInputData): string {
  if (d.held) {
    const what = d.review ? 'Review' : 'Comment';
    const pr = d.pr ? ` on PR #${d.pr}` : '';
    return `${what} by ${d.author ?? 'someone'}${pr} not sent to the agent: not a collaborator on the repository`;
  }
  const via = d.via && d.via in OUTSIDE_VIA ? ` (${OUTSIDE_VIA[d.via]})` : '';
  return `Outside input from ${d.source ?? 'outside PDT'} reached an agent${via}`;
}

/** A label typed by hand, as the API stores it: spaces collapsed, lower-case, 1–30 characters, no commas. */
export function normaliseLabel(s: string): string | null {
  const v = s.trim().split(/\s+/).join(' ').toLowerCase();
  return v.length >= 1 && v.length <= 30 && !v.includes(',') ? v : null;
}

/** An area name: trimmed and kept as written, 1–60 characters, no commas. */
export function normaliseArea(s: string): string | null {
  const v = s.trim();
  return v.length >= 1 && v.length <= 60 && !v.includes(',') ? v : null;
}
