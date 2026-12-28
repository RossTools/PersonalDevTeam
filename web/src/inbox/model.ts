import type { ConfigCommand } from '../api/gen/ConfigCommand';
import type { DecideRow } from '../api/gen/DecideRow';
import type { InboxGroup } from '../api/gen/InboxGroup';
import type { InboxItem } from '../api/gen/InboxItem';
import type { InboxKind } from '../api/gen/InboxKind';
import type { InboxSection } from '../api/gen/InboxSection';
import type { Priority } from '../api/gen/Priority';
import { routePath } from '../shell/route';
import { nonBlank } from '../common/guards';
import { capitalize } from '../common/text';

/** Where each group is listed (PDT-361): a few sections, as the API sorts them. */
export const SECTION_OF: Record<InboxGroup, InboxSection> = {
  question: 'question',
  approval: 'approval',
  stalled: 'stuck',
  loop_limit: 'stuck',
  session: 'act',
  notice: 'act',
  admit: 'act',
  proposal: 'act',
  ticket_proposal: 'act',
  gate: 'accept',
  accept: 'accept',
};

/** The Inbox's sections, most urgent first. */
const SECTIONS: { id: InboxSection; title: string }[] = [
  { id: 'question', title: 'Questions' },
  { id: 'approval', title: 'Approvals' },
  { id: 'stuck', title: 'Stuck' },
  { id: 'act', title: 'To act on' },
  { id: 'accept', title: 'Ready to accept' },
];

export const KIND_LABEL: Record<InboxKind, string> = {
  question: 'Question', approval: 'Approval', stalled: 'Stalled', loop_limit: 'Loop limit', gate: 'Gate', manual: 'Your turn',
  session: 'Session waiting',
  timed_out: 'Timed out',
  notice: 'Unheard notice',
  secret: 'Secret request',
  connect: 'Connect',
  admit: 'Triaged ticket',
  confirm: 'Agent call',
  proposal: 'Workflow proposal',
  ticket_proposal: 'Ticket proposal',
  mcp_sign_in: 'Sign in again',
  storage: "Can't save",
  low_disk: 'Low disk space',
  agent_login: 'Not logged in',
};

/** The items of each section that has any, in the API's order. */
export function grouped(items: InboxItem[]): { id: InboxSection; title: string; items: InboxItem[] }[] {
  return SECTIONS.map((g) => ({ ...g, items: items.filter((i) => SECTION_OF[i.group] === g.id) })).filter((g) => g.items.length > 0);
}

/** The item `by` places after (or before) `id` in list order; the first one when `id` is gone. */
export function step(items: InboxItem[], id: string | null, by: 1 | -1): string | null {
  const order = grouped(items).flatMap((g) => g.items);
  if (order.length === 0) return null;
  const at = order.findIndex((i) => i.id === id);
  if (at < 0) return order[0].id;
  return order[Math.min(order.length - 1, Math.max(0, at + by))].id;
}

/** What to show after `id` was answered: the next item, else the one before, else none. */
export function after(items: InboxItem[], id: string): string | null {
  const order = grouped(items).flatMap((g) => g.items);
  const at = order.findIndex((i) => i.id === id);
  const rest = order.filter((i) => i.id !== id);
  if (rest.length === 0) return null;
  return (rest[Math.min(Math.max(at, 0), rest.length - 1)] ?? rest[0]).id;
}

/** An agent's questions (`ask_user`): a short question, its background (Markdown), described choices, and the one
 * the agent recommends. Items asked before PDT-476 have plain-string choices and no context. */
export interface InboxQuestion {
  question: string;
  context: string | null;
  choices: { label: string; description: string | null }[];
  /** One of the choices' labels. */
  recommended: string | null;
  why: string | null;
}

/** A question's title that is more than the one line `ask_user` now takes: the header clamps it. */
export function longTitle(item: InboxItem): boolean {
  return item.kind === 'question' && (item.title.length > 120 || item.title.includes('\n'));
}

/** An agent's question that holds its ticket's merge and move to Done until it is answered: every one on a ticket, but
 * those the agent marked `blocking: false`. */
export function holdsTicket(item: InboxItem): boolean {
  return item.kind === 'question' && item.ticketId != null && item.body.blocking !== false;
}

export function questionsOf(item: InboxItem): InboxQuestion[] {
  const qs = item.body.questions;
  if (!Array.isArray(qs)) return [];
  return qs.flatMap((q) => {
    if (typeof q !== 'object' || q === null) return [];
    const r = q as Record<string, unknown>;
    if (typeof r.question !== 'string') return [];
    const choices = (Array.isArray(r.choices) ? r.choices : []).flatMap((c) => {
      if (typeof c === 'string') return [{ label: c, description: null }];
      if (typeof c !== 'object' || c === null) return [];
      const o = c as Record<string, unknown>;
      return typeof o.label === 'string' ? [{ label: o.label, description: nonBlank(o.description) }] : [];
    });
    const recommended = choices.some((c) => c.label === r.recommended) ? (r.recommended as string) : null;
    return [{ question: r.question, context: nonBlank(r.context), choices, recommended, why: recommended ? nonBlank(r.why) : null }];
  });
}

/** A pass's outcome as good (approved, pass), bad (changes requested, fail) or neither, for its chip. */
export function outcomeTone(outcome: string | null): 'good' | 'bad' | 'neutral' {
  if (!outcome) return 'neutral';
  if (/^(approved?|pass(ed)?|done|ok|success|accepted?|merged?)$/i.test(outcome)) return 'good';
  if (/(changes|request|fail|reject|block|error)/i.test(outcome)) return 'bad';
  return 'neutral';
}

/** An earlier pass of a looping step. */
export interface Pass { persona: string; outcome: string | null; summary: string | null }

export function passesOf(item: InboxItem): Pass[] {
  const ps = item.body.passes;
  if (!Array.isArray(ps)) return [];
  return ps.map((p) => {
    const r = (p ?? {}) as Record<string, unknown>;
    return {
      persona: typeof r.persona === 'string' ? r.persona : 'Agent',
      outcome: typeof r.outcome === 'string' ? r.outcome : null,
      summary: typeof r.summary === 'string' ? r.summary : null,
    };
  });
}

/** A stalled step whose first message never reached its session: it offers Resume with this message (PDT-144). */
export function resends(item: InboxItem): boolean {
  return item.kind === 'stalled' && item.choices.some((c) => c.id === 'resend');
}

/** What an item opens: its ticket and its session, each with the project they open in (null when it has none). */
export function inboxTargets(item: InboxItem): { ticket: { id: string; projectId: string } | null; session: { id: string; projectId: string } | null } {
  const projectId = item.projectId;
  return {
    ticket: item.ticketId && projectId ? { id: item.ticketId, projectId } : null,
    session: item.sessionId && projectId ? { id: item.sessionId, projectId } : null,
  };
}

/** Whether `e` dismisses it (questions and stalled steps, whose step keeps waiting; unheard notices). */
export function dismissable(item: InboxItem): boolean {
  return item.kind === 'question' || item.kind === 'secret' || item.kind === 'stalled' || item.kind === 'notice';
}

/** Where "Connect GitHub" (PDT-177) sends the user: GitHub's plugin page, Settings › Plugins › GitHub (PDT-228). */
export const CONNECT_PATH = '/settings/plugins/github';

/** Where "Sign in to <server> again" (an MCP server's OAuth sign-in, PDT-322) sends the user. */
export const MCP_SERVERS_PATH = '/settings/mcp-servers';

/** Where an agent's "isn't logged in" item (PDT-604) points: the host's Checks, which say whether each agent is. */
export const CHECKS_PATH = '/settings/host/checks';

/** The steps an agent's "isn't logged in" item counts: who, and on which ticket. */
export function loginStepsOf(item: InboxItem): { persona: string; ticketKey: string | null }[] {
  const steps = Array.isArray(item.body.steps) ? (item.body.steps as Record<string, unknown>[]) : [];
  return steps.map((s) => ({ persona: nonBlank(s.persona) ?? 'An agent', ticketKey: nonBlank(s.ticketKey) }));
}

/** A notice that a run-configuration command waits on the user's approval (PDT-611): its project and command. */
export function commandNoticeOf(item: InboxItem): { projectId: string; command: ConfigCommand } | null {
  const c = item.body.command as Partial<ConfigCommand> | undefined;
  if (item.kind !== 'notice' || item.body.key !== 'untrusted-commands' || !item.projectId) return null;
  if (typeof c?.fingerprint !== 'string' || typeof c.command !== 'string') return null;
  return { projectId: item.projectId, command: { uses: [], setup: null, env: {}, ...c } as ConfigCommand };
}

/** What a notice says (PDT-139): an unheard one's words for the person, where it has them (PDT-1017), not the agent's. */
export function noticeText(item: InboxItem): string {
  if (item.kind === 'notice') {
    const summary = nonBlank(item.body.summary);
    if (summary) return summary;
  }
  return typeof item.body.text === 'string' ? item.body.text : item.title;
}

/** A gate's whole question (Markdown) when it says more than the item's title, which is one line (PDT-306). */
export function gateQuestion(item: InboxItem): string | null {
  const q = item.body.question;
  return item.kind === 'gate' && typeof q === 'string' && q.trim() && q.trim() !== item.title.trim() ? q : null;
}

/** The button that opens the pull request a gate is about, in its forge's words (`Open merge request`). */
export function changeRequestLabel(item: InboxItem): string | null {
  return item.changeRequest ? `Open ${item.changeRequest.name}` : null;
}

/** A triaged ticket's notes, the issue it came from and whether it came from outside PDT (PDT-225). */
export function triageOf(item: InboxItem): { summary: string | null; issue: string | null; external: boolean } {
  const b = item.body;
  return {
    summary: typeof b.summary === 'string' ? b.summary : null,
    issue: typeof b.issue === 'string' ? b.issue : null,
    external: b.external === true,
  };
}

/** An asking tool call's tool, agent, session and arguments (pretty JSON) (PDT-256). */
export function confirmOf(item: InboxItem): { tool: string; agent: string | null; session: string | null; input: string; secretNote: string | null } {
  const b = item.body;
  return {
    tool: typeof b.tool === 'string' ? b.tool : item.title,
    agent: typeof b.agent === 'string' ? b.agent : null,
    session: typeof b.sessionTitle === 'string' && b.sessionTitle ? b.sessionTitle : null,
    input: JSON.stringify(b.input ?? {}, null, 2),
    // The call holds a secret's value, which the input shows by the secret's name.
    secretNote: typeof b.secretNote === 'string' ? b.secretNote : null,
  };
}

/** A batch call's rows (the PM's `inbox_decide`, PDT-475): the table the user unticks rows of; null for a plain call. */
export function decideRowsOf(item: InboxItem): DecideRow[] | null {
  const rows = item.body.rows;
  return Array.isArray(rows) ? (rows as DecideRow[]) : null;
}

/** A workflow version an agent proposed (PDT-320): the workflow, the version, who proposed it, their note and what changed. */
export function proposalOf(item: InboxItem): { workflowId: string; workflow: string; version: number; note: string; summary: string } {
  const b = item.body;
  return {
    workflowId: typeof b.workflowId === 'string' ? b.workflowId : '',
    workflow: typeof b.workflow === 'string' ? b.workflow : '',
    version: typeof b.version === 'number' ? b.version : 0,
    note: typeof b.note === 'string' ? b.note : '',
    summary: typeof b.summary === 'string' ? b.summary : '',
  };
}

/** A ticket an agent proposed (PDT-366): its description, priority and labels as proposed, who proposed it, from which ticket and why. */
export interface TicketProposal {
  description: string;
  priority: Priority;
  labels: string[];
  reason: string | null;
  persona: string | null;
  fromTicket: string | null;
  fromTicketId: string | null;
}

export function ticketProposalOf(item: InboxItem): TicketProposal {
  const b = item.body;
  return {
    description: typeof b.description === 'string' ? b.description : '',
    priority: (typeof b.priority === 'string' ? b.priority : 'none') as Priority,
    labels: Array.isArray(b.labels) ? b.labels.filter((l): l is string => typeof l === 'string') : [],
    reason: nonBlank(b.reason),
    persona: nonBlank(b.persona),
    fromTicket: nonBlank(b.fromTicket),
    fromTicketId: nonBlank(b.fromTicketId),
  };
}

/** Where a proposal's Open goes: its workflow's Versions tab, which shows the whole change. */
export function proposalPath(item: InboxItem): string {
  return routePath({ view: 'workflows', target: { kind: 'workflow', id: proposalOf(item).workflowId, tab: 'versions' } });
}

/** An Update's id in the Inbox's selection (Needs-you items use their own ids). */
const UPDATE = 'update:';

export function updateSelection(id: string): string {
  return `${UPDATE}${id}`;
}

/** The notification an Inbox selection names, if it is an Update. */
export function selectedUpdate(selection: string | null): string | null {
  return selection?.startsWith(UPDATE) ? selection.slice(UPDATE.length) : null;
}

/** The kind an item reads as: a conversation's own question (AskUserQuestion, listed with the questions) is a
 * question, not an approval (PDT-576). */
export function shownKind(item: InboxItem): InboxKind {
  return item.kind === 'approval' && item.group === 'question' ? 'question' : item.kind;
}

/** An item's name on its own screen: its kind, or Accept for a gate under Ready to accept. */
export function itemLabel(item: InboxItem): string {
  if (item.kind === 'gate' && item.group === 'stalled') return KIND_LABEL.stalled;
  return item.group === 'accept' ? 'Accept' : KIND_LABEL[shownKind(item)];
}

/** Where `id` stands in list order: "Approval · 2 of 4" (phones, PDT-117). */
export function triageTitle(items: InboxItem[], id: string): string | null {
  const order = grouped(items).flatMap((g) => g.items);
  const at = order.findIndex((i) => i.id === id);
  return at < 0 ? null : `${itemLabel(order[at])} · ${at + 1} of ${order.length}`;
}

/** A choice that merges the ticket's work: Merge, and the primary choice of a gate under Ready to accept. */
export function merges(item: InboxItem, choice: string): boolean {
  if (item.kind !== 'gate') return false;
  if (/^merge\b/i.test(choice)) return true;
  return item.group === 'accept' && item.choices.find((c) => c.id === choice)?.primary === true;
}

/**
 * Whether the action `action` of `item` asks again before it acts (PDT-623): Always allow (a grant for the rest of the
 * session, which can't be taken back), and a choice the server marks as acting outside PDT (PDT-625): a gate's choice
 * that leads to a step posting a review or closing a pull request, Allow on a tool that posts on a forge or a tracker,
 * and Approve on a command waiting on the user's approval, and a gate's choice that always asks (PDT-884: Hand to a
 * Coder runs a pull request's code here), even when recommended. Plain Allow and Deny stay one press.
 */
export function needsConfirm(item: InboxItem, action: string): boolean {
  if (action === 'always' || action === 'allow_always') return true;
  // Approving a run-config command trusts it for every branch of the project (PDT-705).
  if (action === 'approve' && commandNoticeOf(item)) return true;
  if (againstRecommendation(item, action)) return true;
  if (confirmReason(item, action)) return true;
  return item.choices.some((c) => c.id === action && c.outward === true);
}

/** Why a gate's choice always asks again before it acts (its `confirm`, PDT-884), if it does. */
export function confirmReason(item: InboxItem, action: string): string | null {
  return item.choices.find((c) => c.id === action)?.confirm?.trim() || null;
}

/** What a gate's earlier step recommends (PDT-640: the PR Reviewer's decision): its choice, the choice's title, and who. */
export function recommendationOf(item: InboxItem): { choice: string; title: string; by: string } | null {
  const r = item.body.recommendation as { choice?: unknown; title?: unknown; by?: unknown } | null | undefined;
  if (item.kind !== 'gate' || !r || typeof r.choice !== 'string') return null;
  const c = item.choices.find((x) => x.id === r.choice);
  if (!c) return null;
  return { choice: c.id, title: typeof r.title === 'string' && r.title ? r.title : c.title, by: typeof r.by === 'string' && r.by ? r.by : 'PDT' };
}

/** Whether a gate asks about a pull request whose CI the Inbox shows as it is now (PDT-822: the gate's `ci`). */
export function gateCiOf(item: InboxItem): boolean {
  const ci = item.body.ci as { repo?: unknown } | null | undefined;
  return item.kind === 'gate' && typeof ci?.repo === 'string';
}

/** Whether `action` is one of a gate's choices other than the recommended one: the Inbox asks again before it acts. */
export function againstRecommendation(item: InboxItem, action: string): boolean {
  const r = recommendationOf(item);
  return r !== null && r.choice !== action && item.choices.some((c) => c.id === action);
}

/** A recommendation's colour: closing or rejecting is a warning sign, asking for changes a caution, the rest a go. */
export function recommendationTone(choice: string): 'error' | 'warning' | 'success' {
  if (/close|reject|stop|wont|cancel|deny/i.test(choice)) return 'error';
  if (/change|retry|again/i.test(choice)) return 'warning';
  return 'success';
}

/** What an answer says in its Undo toast and Recently answered: the choice's title, else what kind of answer it is. */
export function answerLabel(item: InboxItem, a: { choice?: string; answers?: string[]; secret?: string }): string {
  const choice = a.choice ? item.choices.find((c) => c.id === a.choice)?.title ?? a.choice.replace(/^outcome:/, '').replace(/_/g, ' ') : null;
  if (choice) return capitalize(choice);
  if (a.secret !== undefined) return 'Secret stored';
  return 'Answered';
}

/** The item's ticket title, unless it is the item's own title (a ticket proposal's), which shows already. */
export function otherTicketTitle(i: InboxItem): string | null {
  const t = i.ticketTitle?.trim();
  return t && t !== i.title.trim() ? t : null;
}
