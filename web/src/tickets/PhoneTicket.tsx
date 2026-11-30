// A ticket on a phone (PDT-119): a full screen in place of the peek. The header reads its state at a
// glance; the Overview stacks into one column with the details folded at the top; the bottom bar holds Comment… and
// the stage's primary action (on the Changes tab, the review's Approve · Merge… · Send), everything else is under the
// top bar's ⋯.
import { useState, type ReactNode } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { Check, ChevronDown, Pencil, Plus } from 'lucide-react';
import { Alert, Button, Disclosure, EmptyState, IconButton, Sheet, TabPanel, Textarea, useConfirm, type MenuEntry } from '@ui';
import type { InboxItem } from '../api/gen/InboxItem';
import type { Ticket } from '../api/gen/Ticket';
import type { TicketStage } from '../api/gen/TicketStage';
import { AgentDot } from '../common/AgentState';
import { Markdown } from '../common/Markdown';
import { useWatches, Watchers } from '../common/Watch';
import { PartsStepper } from '../common/PartsStepper';
import { PriorityIcon } from '../common/PriorityIcon';
import { STAGE_LABEL } from '../common/StageStepper';
import { runAction, useFormAction } from '../common/useAction';
import { MergeConfirm } from '../inbox/PhoneInbox';
import { useAnswer } from '../inbox/useAnswer';
import { useInbox } from '../inbox/useInbox';
import { MergeDialog } from '../review/MergeDialog';
import { useDiffSize } from '../review/queries';
import { useTopBarActions, useTopBarEdit } from '../shell/PhoneTopBar';
import {
  canRefine, canStart, moveTicket, patchTicket, refineTicket, ticketMenu, useOpenSession, useOpenTicket, useStartTicket,
} from './actions';
import { AttemptSection, HeldBanner, MergedBanner } from './Attempt';
import { agentLine } from './Board';
import { isClosed, STAGES } from './model';
import { canMakeParts, MakePartsDialog, ParentChip, PartsSection } from './PartsSection';
import { prName } from './PullRequest';
import { TicketBadges } from './TicketBadges';
import { CommentComposer, FoldedSectionContext, OverviewSection, TicketDetails, TicketLinks, TicketOverlaps, TicketTimeline } from './TicketParts';
import { TicketAttachments, useTicketAttachments } from './attachments';
import { TicketDocuments } from './TicketDocuments';
import { useDocuments } from '../documents/queries';
import { HubTabs, useSection } from './TicketView';
import { plural } from '../common/text';

/** The bottom bar's buttons: 48px, whatever the pointer. */

/** What the bottom bar offers beside Comment…, by stage. */
export type PhoneTicketAction = 'refine' | 'start' | 'open' | 'accept';

/**
 * The stage's primary action(s): Draft/Ready → Refine · Start; To do → Start; In progress → Accept… while its Accept
 * gate waits in the Inbox, else Open in workspace (with an active attempt); Done and Won't do → none.
 */
export function phoneTicketActions(t: Ticket, acceptOpen: boolean): PhoneTicketAction[] {
  if (isClosed(t.stage)) return [];
  if (t.stage === 'in_progress') {
    if (acceptOpen) return ['accept'];
    return t.attempt?.state === 'active' ? ['open'] : [];
  }
  return [...(canRefine(t) ? ['refine' as const] : []), ...(canStart(t) ? ['start' as const] : [])];
}

/** The ticket's Accept gate in the Inbox (under Ready to accept), if one waits. */
function acceptItem(items: InboxItem[], ticketId: string): InboxItem | null {
  return items.find((i) => i.ticketId === ticketId && i.group === 'accept' && i.choices.some((c) => c.primary)) ?? null;
}

/** The field being edited, with its draft: Cancel and Save are in the top bar meanwhile. */
type Editing = { field: 'title' | 'description'; draft: string };

export function PhoneTicket({ ticket: t, onDeleted }: { ticket: Ticket; onDeleted: () => void }) {
  const qc = useQueryClient();
  const attachments = useTicketAttachments(t.id).data ?? [];
  const documents = useDocuments({ ticket: t.id }).data ?? [];
  const confirm = useConfirm();
  const start = useStartTicket();
  const openTicket = useOpenTicket();
  const openSession = useOpenSession();
  const [tab, setTab] = useSection(t.id);
  const diff = useDiffSize(t.attempt?.state === 'active' ? t.attempt.worktreeId : null);
  const inbox = useInbox();
  const accept = acceptItem(inbox.data?.items ?? [], t.id);
  const { busy: accepting, answer } = useAnswer(accept, () => setAccepting(false));
  const [acceptingOpen, setAccepting] = useState(false);
  const [commenting, setCommenting] = useState(false);
  const [making, setMaking] = useState(false);
  const [merging, setMerging] = useState(false);
  const [editing, setEditing] = useState<Editing | null>(null);
  const saving = useFormAction(async (e: Editing) => {
    await patchTicket(qc, t.id, e.field === 'title' ? { title: e.draft.trim() } : { description: e.draft });
    setEditing(null);
  });
  const { error, setError } = saving;
  const attempt = t.attempt;

  const current = editing ? (editing.field === 'title' ? t.title : t.description) : '';
  const canSave = !!editing && editing.draft !== current && (editing.field !== 'title' || editing.draft.trim() !== '');
  const save = async () => {
    if (editing && canSave) await saving.run(editing);
  };
  const edit = (field: Editing['field']) => {
    setError(null);
    setEditing({ field, draft: field === 'title' ? t.title : t.description });
  };
  useTopBarEdit(editing ? { canSave, saving: saving.pending, onSave: () => void save(), onCancel: () => { setEditing(null); setError(null); } } : null);

  const watches = useWatches({ ticket: t.id }).data;
  useTopBarActions((): MenuEntry[] => ticketMenu({
    qc, confirm, ticket: t, watch: { watches }, startPart: start, abandon: true,
    ...(canMakeParts(t) ? { onMakeParts: () => setMaking(true) } : {}),
    onMerge: () => setMerging(true),
    onDeleted,
  }));

  // Open in workspace: the session working on it now, else the active attempt's newest one, else the ticket's tab.
  const openWork = () => {
    const session = t.agent?.sessionId ?? t.sessions.find((s) => s.attemptId === attempt?.id)?.id;
    if (session) openSession({ id: session, projectId: t.projectId });
    else openTicket(t);
  };
  const actions = phoneTicketActions(t, accept !== null);
  const action = (a: PhoneTicketAction) => {
    switch (a) {
      case 'refine':
        return <Button key={a} variant={actions.includes('start') ? 'secondary' : 'primary'} size="lg" className="min-w-0 flex-1" onClick={() => void runAction(() => refineTicket(qc, t))}>Refine</Button>;
      case 'start':
        return <Button key={a} variant="primary" size="lg" className="min-w-0 flex-1" onClick={() => start(t)}>Start</Button>;
      case 'open':
        return <Button key={a} variant="primary" size="lg" className="min-w-0 flex-1" onClick={openWork}>Open in workspace</Button>;
      case 'accept':
        return <Button key={a} variant="primary" size="lg" className="min-w-0 flex-1" aria-haspopup="dialog" onClick={() => setAccepting(true)}>Accept…</Button>;
    }
  };
  const primaryChoice = accept?.choices.find((c) => c.primary)?.id ?? null;

  return (
    <section aria-label={`${t.key} · ${t.title}`} className="flex min-h-0 flex-1 flex-col">
      <header className="flex shrink-0 flex-col gap-1.5 px-4 pt-3 pb-2">
        {t.parent && <ParentChip parent={t.parent} projectId={t.projectId} className="min-h-control-touch items-center self-start" />}
        {editing?.field === 'title' ? (
          <Textarea
            aria-label="Title"
            autoFocus
            rows={2}
            maxLength={200}
            value={editing.draft}
            onChange={(e) => setEditing({ field: 'title', draft: e.target.value.replace(/\n/g, ' ') })}
            onKeyDown={(e) => { if (e.key === 'Enter' && !e.nativeEvent.isComposing) { e.preventDefault(); void save(); } }}
            className="text-base font-semibold"
          />
        ) : (
          <button type="button" aria-label={`Edit title: ${t.title}`} onClick={() => edit('title')}
            className="text-left text-base font-semibold outline-none focus-visible:ring-2 focus-visible:ring-ring">
            {t.title}
          </button>
        )}
        {editing?.field === 'title' && error && <Alert tone="error">{error}</Alert>}
        <StateLine ticket={t} />
        {t.parts && <PartsStepper parts={t.parts} showCount className="w-40" />}
      </header>
      <MergedBanner ticket={t} className="border-y" />
      <HeldBanner ticket={t} className="border-y" />
      <HubTabs
        ticket={t}
        stepper={false}
        value={tab}
        onChange={setTab}
        diff={diff}
        overview={
          <TabPanel id="overview" className="block overflow-y-auto">
            <div className="px-4 py-4">
              <OverviewSection
                title="Description"
                actions={editing?.field !== 'description' && (
                  <IconButton label="Edit description" noTooltip className="size-control-touch" onClick={() => edit('description')}><Pencil aria-hidden /></IconButton>
                )}
              >
                {editing?.field === 'description' ? (
                  <>
                    <Textarea
                      aria-label="Description"
                      autoFocus
                      rows={10}
                      value={editing.draft}
                      placeholder="Markdown: what and why, acceptance criteria…"
                      onChange={(e) => setEditing({ field: 'description', draft: e.target.value })}
                      className="min-h-48"
                    />
                    {error && <Alert tone="error">{error}</Alert>}
                  </>
                ) : t.description.trim() ? (
                  <Markdown breaks>{t.description}</Markdown>
                ) : (
                  <EmptyState size="inline">No description.</EmptyState>
                )}
              </OverviewSection>
            </div>
            <div className="flex flex-col divide-y divide-border border-y border-border">
              <Fold title="Details" summary={detailsSummary(t)}><TicketDetails ticket={t} /></Fold>
              {(attempt || t.sessions.length > 0) && (
                <Fold title={attempt ? 'Attempt' : 'Sessions'} summary={attemptSummary(t)}><AttemptSection ticket={t} compact /></Fold>
              )}
              {t.links.length > 0 && <Fold title="Links" summary={`${t.links.length}`}><TicketLinks ticket={t} /></Fold>}
              {documents.length > 0 && <Fold title="Documents" summary={`${documents.length}`}><TicketDocuments ticket={t} /></Fold>}
              {attachments.length > 0 && <Fold title="Attachments" summary={`${attachments.length}`}><TicketAttachments ticketId={t.id} /></Fold>}
              {(t.links.length === 0 || documents.length === 0 || attachments.length === 0) && (
                <EmptySections ticket={t} links={t.links.length === 0} documents={documents.length === 0} attachments={attachments.length === 0} />
              )}
              {t.overlaps.length > 0 && <Fold title="Overlaps" summary={overlapSummary(t)}><TicketOverlaps ticket={t} /></Fold>}
              {watches && watches.length > 0 && (
                <Fold title="Watching" summary={`${watches.length}`}><Watchers of={{ ticket: t.id }} /></Fold>
              )}
            </div>
            <div className="flex flex-col divide-y divide-border px-4 *:py-4">
              <PartsSection ticket={t} />
              <TicketTimeline ticketId={t.id} />
            </div>
          </TabPanel>
        }
      />
      {/* The Changes tab has the review's own bar at the bottom (Approve, Merge…, Send) in place of this one. */}
      {!(tab === 'changes' && attempt?.worktreeId) && (
        <div role="group" aria-label="Ticket actions" className="flex shrink-0 gap-2 border-t border-border bg-card px-2 pt-2 pb-[max(0.5rem,env(safe-area-inset-bottom))]">
          <Button variant="secondary" size="lg" className="min-w-0 flex-1" aria-haspopup="dialog" onClick={() => setCommenting(true)}>Comment…</Button>
          {actions.map(action)}
        </div>
      )}
      <Sheet side="bottom" title="Comment" open={commenting} onOpenChange={setCommenting}>
        <CommentComposer ticketId={t.id} rows={4} autoFocus className="" onSent={() => setCommenting(false)} />
      </Sheet>
      {acceptingOpen && accept && primaryChoice && (
        <MergeConfirm item={accept} choice={primaryChoice} busy={accepting} onCancel={() => setAccepting(false)}
          onConfirm={() => void answer({ choice: primaryChoice })} />
      )}
      {making && <MakePartsDialog ticket={t} onClose={() => setMaking(false)} />}
      {merging && attempt && <MergeDialog ticket={t} attemptId={attempt.id} onClose={() => setMerging(false)} />}
    </section>
  );
}

/**
 * `[In progress ▾] ● Medium · Coder · working`, then the badges (refining, blocked, overlap, waiting). The stage is a
 * pill that opens the stages in a bottom sheet: one tap to see them, one to move (no stepper on a phone).
 */
function StateLine({ ticket: t }: { ticket: Ticket }) {
  const agent = t.agent ? agentLine(t.agent) : null;
  return (
    <div className="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1 text-xs text-muted-foreground">
      <StagePill ticket={t} />
      {agent && <AgentDot state={agent.dot} />}
      <PriorityIcon priority={t.priority} showLabel />
      {agent && <><span aria-hidden>·</span><span>{agent.text}</span></>}
      <TicketBadges ticket={t} className="flex-wrap" />
    </div>
  );
}

/** The stage as a pill; its sheet lists every stage as a big row, the current one ticked. */
function StagePill({ ticket: t }: { ticket: Ticket }) {
  const qc = useQueryClient();
  const confirm = useConfirm();
  const [open, setOpen] = useState(false);
  const pick = (stage: TicketStage) => {
    setOpen(false);
    if (stage !== t.stage) void runAction(() => moveTicket(qc, t, stage, confirm));
  };
  return (
    <>
      <Button size="sm" className="rounded-full font-medium" aria-haspopup="dialog" aria-label={`Stage: ${STAGE_LABEL[t.stage]}`}
        onClick={() => setOpen(true)}>
        {STAGE_LABEL[t.stage]} <ChevronDown aria-hidden />
      </Button>
      <Sheet side="bottom" title="Move to" open={open} onOpenChange={setOpen}>
        <div role="group" aria-label="Stages" className="flex flex-col gap-1.5">
          {STAGES.map((s) => (
            <Button key={s} size="lg" className="w-full justify-start px-3" aria-current={s === t.stage ? 'true' : undefined}
              onClick={() => pick(s)}>
              <span className="flex-1 truncate text-left">{STAGE_LABEL[s]}</span>
              {s === t.stage && <Check aria-hidden />}
            </Button>
          ))}
        </div>
      </Sheet>
    </>
  );
}

/** A folding block with its one-line summary; closed at first. */
function Fold({ title, summary, children }: { title: ReactNode; summary?: string; children: ReactNode }) {
  return (
    <Disclosure
      variant="row"
      title={title}
      summary={summary}
      triggerClassName="min-h-control-lg rounded-none px-4 hover:bg-transparent focus-visible:ring-inset pointer-coarse:min-h-control-lg"
      panelClassName="px-4 pb-3"
    >
      <FoldedSectionContext.Provider value>{children}</FoldedSectionContext.Provider>
    </Disclosure>
  );
}

/**
 * The empty Links, Documents and Attachments as one row, `+ Link · Document · Attachment` (PDT-772), so they don't push
 * the rest down; opened, each shows its own section to add one. A section with items has its own row.
 */
function EmptySections({ ticket: t, links, documents, attachments }: { ticket: Ticket; links: boolean; documents: boolean; attachments: boolean }) {
  const names = [links && 'Link', documents && 'Document', attachments && 'Attachment'].filter(Boolean);
  return (
    <Disclosure
      variant="row"
      title={<span className="flex items-center gap-1.5"><Plus aria-hidden className="size-4" /><span className="sr-only">Add</span>{' '}{names.join(' · ')}</span>}
      triggerClassName="min-h-control-lg rounded-none px-4 hover:bg-transparent focus-visible:ring-inset pointer-coarse:min-h-control-lg"
      panelClassName="flex flex-col gap-4 px-4 pb-3"
    >
      {links && <TicketLinks ticket={t} />}
      {documents && <TicketDocuments ticket={t} />}
      {attachments && <TicketAttachments ticketId={t.id} />}
    </Disclosure>
  );
}

/**
 * `Labels: auth · Areas: auth, pages`: labels and areas named, so they can't be mistaken for each other. The stage and
 * priority are in the header just above, so not here.
 */
function detailsSummary(t: Ticket): string {
  return [
    t.labels.length > 0 ? `Labels: ${t.labels.join(', ')}` : null,
    t.areas.length > 0 ? `Areas: ${t.areas.join(', ')}` : null,
  ].filter(Boolean).join(' · ');
}

function attemptSummary(t: Ticket): string {
  const a = t.attempt;
  if (!a) return plural(t.sessions.length, 'session');
  const ci = a.pr?.ci ?? a.ci;
  return [
    a.branch,
    a.state === 'active' ? null : a.state,
    a.pr ? `${prName(a.pr)}${a.pr.state === 'open' ? '' : ` ${a.pr.state}`}` : null,
    ci ? `CI ${ci.state}` : null,
  ].filter(Boolean).join(' · ');
}

function overlapSummary(t: Ticket): string {
  const conflicts = t.overlaps.filter((o) => o.level === 'conflict').length;
  return [conflicts > 0 ? plural(conflicts, 'conflict') : null, t.overlaps.map((o) => o.key).join(', ')]
    .filter(Boolean).join(' · ');
}
