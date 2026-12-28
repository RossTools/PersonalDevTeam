import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import { useQuery, useQueryClient, type InfiniteData, type QueryClient, type QueryKey } from '@tanstack/react-query';
import { Check, ChevronDown, Plus } from 'lucide-react';
import { cn } from '@ui/lib/utils';
import { useKeepFocus } from '@ui/lib/focusLost';
import {
  Badge, BulkActionBar, Button, Checkbox, DataList, DataListRow, EmptyState, FilterBar, Input, MenuButton, Popover,
  RelativeTime, SegmentedControl, Sheet, Skeleton, useConfirm, useMenuAt, ViewHeader, type MenuEntry,
  PHONE_QUERY, useMediaQuery,
  errorMessage,
  LoadError,
} from '@ui';
import { api } from '../api/client';
import type { Priority } from '../api/gen/Priority';
import type { Project } from '../api/gen/Project';
import type { TicketPage } from '../api/gen/TicketPage';
import type { TicketSort } from '../api/gen/TicketSort';
import type { TicketStage } from '../api/gen/TicketStage';
import type { Ticket } from '../api/gen/Ticket';
import type { TicketSummary } from '../api/gen/TicketSummary';
import { PriorityIcon, PRIORITIES, PRIORITY_LABEL } from '../common/PriorityIcon';
import { STAGE_LABEL, StageStepper } from '../common/StageStepper';
import { TicketKey } from '../common/TicketKey';
import { TicketWatchMark } from '../common/Watch';
import { runAction, useAction } from '../common/useAction';
import { readViewState, useViewKey, useViewState, writeViewState } from '../common/viewState';
import {
  acceptGate, canStart, isBeforeWork, refineTicket, startNextPart, ticketActions, ticketMenu, useOpenTicket, useStartTicket,
} from './actions';
import { canMakeParts, MakePartsDialog, ParentChip, PartsSection } from './PartsSection';
import { PartsStepper } from '../common/PartsStepper';
import { AgentDot } from '../common/AgentState';
import { useTopBarActions } from '../shell/PhoneTopBar';
import { AttemptSection, MergedBanner } from './Attempt';
import { agentLine, Board, PIPELINE_LABEL } from './Board';
import { BoardViewMenu } from './BoardViewMenu';
import { FiltersPopover } from './FilterFields';
import { PhoneToolbar } from './PhoneTickets';
import { NewFab } from '../common/NewFab';
import { PhoneTicket } from './PhoneTicket';
import { MergeConfirm } from '../inbox/PhoneInbox';
import { useAnswer } from '../inbox/useAnswer';
import { useInbox } from '../inbox/useInbox';
import { useClearToStartToasts } from './clearToStart';
import { ExternalKeys } from './ExternalKeys';
import { TicketBadges } from './TicketBadges';
import { ImportByKeyDialog, useIssueImports, type IssueImport } from './ImportByKeyDialog';
import {
  BACKLOG_STAGES, canRank, groupTickets, isClosed, isDefaultFilter, normaliseLabel, sameStages, STAGES, stagesText, toQuery,
  type GroupBy,
} from './model';
import { StagePresets } from './StagePresets';
import { SaveFilterDialog } from './TicketsList';
import { invalidateTickets, ticketKeys, useCheckMerge, useScopeLabels, useTicket, useTicketId, useTicketPages, useTicketWorkspaceName } from './queries';
import { LabelChips } from '../common/LabelChips';
import { TicketDescription, TicketDetails, TicketLinks, TicketOverlaps, TicketTimeline, TicketTitle } from './TicketParts';
import type { BacklogState } from './useBacklog';
import { TicketAttachments } from './attachments';
import { TicketDocuments } from './TicketDocuments';
import { plural } from '../common/text';
import { projectKeys } from '../projects/queries';
import { invalidateWorkspaces } from '../workspaces/queries';

// ---------------------------------------------------------------------------------------------------------------
// Filter chips

interface Option<V extends string> { value: V; label: string }

/** A filter chip that opens a checkbox list (several can be picked without reopening it). */
function MultiChip<V extends string>({ label, options, selected, onChange, text: own, set, footer }: {
  label: string;
  options: Option<V>[];
  selected: V[];
  onChange: (v: V[]) => void;
  /** The chip's own wording of the selection ("Draft, Ready"). */
  text?: string;
  /** The selection differs from the default (default: anything picked). */
  set?: boolean;
  /** In place of Clear, under the list (the stage presets). */
  footer?: ReactNode;
}) {
  const names = options.filter((o) => selected.includes(o.value)).map((o) => o.label);
  const text = own !== undefined ? `${label}: ${own}` : names.length === 0 ? label : names.length <= 2 ? `${label}: ${names.join(', ')}` : `${label}: ${names.length}`;
  const isSet = set ?? selected.length > 0;
  return (
    <Popover
      label={label}
      placement="bottom start"
      className="w-56 p-1"
      trigger={
        <Button variant={isSet ? 'secondary' : 'ghost'} size="sm" compact aria-label={`${label} filter`}>
          {text} <ChevronDown aria-hidden />
        </Button>
      }
    >
      <div className="flex max-h-72 flex-col gap-0.5 overflow-auto p-1">
        {options.length === 0 && <EmptyState size="inline" className="p-1">None yet.</EmptyState>}
        {options.map((o) => (
          <Checkbox
            key={o.value}
            checked={selected.includes(o.value)}
            onChange={(on) => onChange(on ? [...selected, o.value] : selected.filter((v) => v !== o.value))}
          >
            {o.label}
          </Checkbox>
        ))}
        {footer ? <div className="mt-1 border-t border-border pt-1">{footer}</div> : selected.length > 0 && (
          <Button variant="ghost" size="sm" className="mt-1 self-start" onClick={() => onChange([])}>Clear</Button>
        )}
      </div>
    </Popover>
  );
}

/** A filter chip with one choice of three: either (null), yes (true) or no (false). */
function ChoiceChip({ label, value, onChange, yes, no }: {
  label: string;
  value: boolean | null;
  onChange: (v: boolean | null) => void;
  /** What true and false are called ("With overlap", "No overlap"). */
  yes: string;
  no: string;
}) {
  const text = value === null ? label : `${label}: ${value ? yes : no}`;
  const entry = (v: boolean | null, name: string): MenuEntry => ({
    label: name,
    icon: value === v ? <Check aria-hidden /> : <span aria-hidden className="size-4" />,
    onSelect: () => onChange(v),
  });
  return (
    <MenuButton label={`${label} filter`} placement="bottom start" entries={() => [entry(null, 'Any'), entry(true, yes), entry(false, no)]}>
      <Button variant={value !== null ? 'secondary' : 'ghost'} size="sm" compact aria-label={`${label} filter`}>
        {text} <ChevronDown aria-hidden />
      </Button>
    </MenuButton>
  );
}

/** A view option as a menu, styled like the filter chips ("Group: none", "Sort: rank"). */
function PickChip<V extends string>({ label, options, value, onChange }: {
  label: string;
  options: Option<V>[];
  value: V;
  onChange: (v: V) => void;
}) {
  const name = options.find((o) => o.value === value)?.label ?? value;
  return (
    <MenuButton
      label={`${label} by`}
      placement="bottom end"
      entries={() => options.map((o): MenuEntry => ({ label: o.label, checked: o.value === value, onSelect: () => onChange(o.value) }))}
    >
      <Button variant="ghost" size="sm" compact aria-label={`${label} by`}>
        {label}: {name.toLowerCase()} <ChevronDown aria-hidden />
      </Button>
    </MenuButton>
  );
}

const GROUPS: Option<GroupBy>[] = [
  { value: 'none', label: 'None' },
  { value: 'stage', label: 'Stage' },
  { value: 'priority', label: 'Priority' },
  { value: 'label', label: 'Label' },
];
const SORTS: Option<TicketSort>[] = [
  { value: 'rank', label: 'Rank' },
  { value: 'priority', label: 'Priority' },
  { value: 'updated', label: 'Updated' },
  { value: 'created', label: 'Created' },
];

// ---------------------------------------------------------------------------------------------------------------
// Rank moves (optimistic)

/** The pages with `ids` moved directly before or after `target`, page sizes kept (so the cursor pages still line up). */
function movedPages(data: InfiniteData<TicketPage>, ids: string[], target: string, place: 'before' | 'after'): InfiniteData<TicketPage> {
  const all = data.pages.flatMap((p) => p.items);
  const moving = ids.map((id) => all.find((t) => t.id === id)).filter((t): t is TicketSummary => !!t);
  const rest = all.filter((t) => !ids.includes(t.id));
  const at = rest.findIndex((t) => t.id === target);
  if (at < 0 || moving.length === 0) return data;
  rest.splice(place === 'before' ? at : at + 1, 0, ...moving);
  let i = 0;
  return { ...data, pages: data.pages.map((p) => ({ ...p, items: rest.slice(i, (i += p.items.length)) })) };
}

async function rankMove(qc: QueryClient, key: QueryKey, ids: string[], target: string, place: 'before' | 'after') {
  // A poll in flight would land the old order over the optimistic one.
  await qc.cancelQueries({ queryKey: key });
  const previous = qc.getQueryData<InfiniteData<TicketPage>>(key);
  if (previous) qc.setQueryData(key, movedPages(previous, ids, target, place));
  let moved = 0;
  try {
    // The first goes next to the target; the rest follow it in order.
    await api.rankTicket(ids[0], place === 'before' ? { before: target } : { after: target });
    for (moved = 1; moved < ids.length; moved++) await api.rankTicket(ids[moved], { after: ids[moved - 1] });
  } catch (e) {
    if (previous) qc.setQueryData(key, previous);
    // One request per ticket: say when some moved (the refetch below shows where they are).
    if (moved > 0) throw new Error(`Moved ${moved} of ${ids.length} tickets: ${errorMessage(e)}`);
    throw e;
  } finally {
    invalidateTickets(qc);
  }
}

// ---------------------------------------------------------------------------------------------------------------
// Rows

function TicketRowContent({ t, phone }: { t: TicketSummary; phone: boolean }) {
  const parent = t.parent && <ParentChip parent={t.parent} projectId={t.projectId} static />;
  const badges = (
    <>
      {t.parts && <PartsStepper parts={t.parts} showCount className="w-20 shrink-0" />}
      {/* Badges are shrink-0 on their own: here they truncate (each keeps its title) so the row's title doesn't give way. */}
      <TicketBadges ticket={t} className="*:min-w-12 *:shrink" />
      <TicketWatchMark ticketId={t.id} />
    </>
  );
  if (phone) {
    return (
      <div className="flex min-w-0 flex-1 flex-col gap-0.5 py-0.5">
        <div className="flex min-w-0 items-center gap-2">
          <TicketKey ticketKey={t.key} />
          <span className={cn('min-w-0 flex-1 truncate', isClosed(t.stage) && 'text-muted-foreground line-through')}>{t.title}</span>
        </div>
        <div className="flex min-w-0 items-center gap-1.5 text-meta text-muted-foreground">
          {t.agent && (() => {
            const line = agentLine(t.agent);
            return <><AgentDot state={line.dot} /><span className="max-w-32 shrink-0 truncate">{line.text}</span><span aria-hidden>·</span></>;
          })()}
          <span className="shrink-0">{t.pipelineStage && t.stage === 'in_progress' ? PIPELINE_LABEL[t.pipelineStage] : STAGE_LABEL[t.stage]}</span>
          {parent}
          {badges}
          <LabelChips labels={t.labels} className="min-w-0 overflow-hidden" />
          <span className="flex-1" />
          <PriorityIcon priority={t.priority} />
        </div>
      </div>
    );
  }
  // The list's width decides what fits, not the window's (the Todos panel or the peek narrows it): labels go first,
  // then the parent chip. The title keeps a floor (12rem, less on a very narrow list); the chips that stay truncate before it gives way (each has a title).
  return (
    <span className="@container flex min-w-0 flex-1 items-center gap-2">
      <span className="flex w-20 shrink-0"><TicketKey ticketKey={t.key} /></span>
      <span className={cn('min-w-[min(12rem,40cqi)] flex-1 truncate', isClosed(t.stage) && 'text-muted-foreground line-through')}>{t.title}</span>
      <span className="flex min-w-0 items-center gap-2 overflow-hidden empty:hidden">
        <ExternalKeys links={t.external} />
        {parent && <span className="hidden shrink-0 @min-[40rem]:flex">{parent}</span>}
        {badges}
        <LabelChips labels={t.labels} className="hidden max-w-60 overflow-hidden @min-[44rem]:flex" />
      </span>
      <Badge className="w-20 shrink-0 justify-center">{STAGE_LABEL[t.stage]}</Badge>
      <PriorityIcon priority={t.priority} className="w-4 shrink-0" />
    </span>
  );
}

// ---------------------------------------------------------------------------------------------------------------
// Quick add

/** `before`: the first row of a flat rank-ordered list, so the new ticket shows up where it was typed (without it the
 *  server puts it at the top of Draft, which may be far down). */
function QuickAdd({ projectId, before, onDetails }: { projectId: string; before?: string; onDetails: (title: string) => void }) {
  const qc = useQueryClient();
  const [title, setTitle] = useState('');
  const [pending, setPending] = useState(false);
  const onKeyDown = async (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key !== 'Enter' || e.nativeEvent.isComposing) return;
    e.preventDefault();
    if (e.shiftKey) {
      onDetails(title.trim());
      setTitle('');
      return;
    }
    const t = title.trim();
    if (!t || pending) return;
    setPending(true);
    const created = await runAction(() => api.createTicket(projectId, before ? { title: t, before } : { title: t }));
    setPending(false);
    if (created) {
      setTitle('');
      invalidateTickets(qc);
    }
  };
  return (
    <div className="flex items-center gap-2 border-b border-border px-2 py-1">
      <Plus aria-hidden className="size-4 shrink-0 text-muted-foreground" />
      <Input
        aria-label="New ticket title"
        placeholder="New ticket title… Enter to add, Shift+Enter for details"
        value={title}
        disabled={pending}
        maxLength={200}
        onChange={(e) => setTitle(e.target.value)}
        onKeyDown={(e) => void onKeyDown(e)}
        className="border-transparent bg-transparent shadow-none"
      />
    </div>
  );
}

// ---------------------------------------------------------------------------------------------------------------
// Peek

/** The ticket in a side sheet: its Overview in short, Open in workspace for the tab, ⋯ for the rest. A phone shows `PhoneTicket` instead. */
function TicketPeek({ ticketId, open: shown, missing, onClose, onDeleted, onDirtyChange, onLoaded, phone }: {
  ticketId: string | null; open: boolean; missing: boolean;
  /** Closes it, asking first over an unsaved description edit; resolves false when the user keeps editing. */
  onClose: () => Promise<boolean>;
  onDeleted: () => void;
  onDirtyChange: (dirty: boolean) => void;
  onLoaded: (t: Ticket) => void; phone: boolean;
}) {
  const q = useTicket(ticketId);
  const qc = useQueryClient();
  const confirm = useConfirm();
  const open = useOpenTicket();
  const start = useStartTicket();
  const t = q.data;
  const workspaceName = useTicketWorkspaceName(t);
  const [making, setMaking] = useState(false);
  const inbox = useInbox();
  const accept = t ? acceptGate(inbox.data?.items ?? [], t.id) : null;
  const [accepting, setAccepting] = useState(false);
  const { busy: answering, answer } = useAnswer(accept, () => setAccepting(false));
  const acceptChoice = accept?.choices.find((c) => c.primary)?.id ?? null;
  // Accepted, Accept… goes from the footer: focus goes on to the footer's new primary action, not to the page.
  const keep = useKeepFocus();
  const acceptButton = useRef<HTMLButtonElement>(null);
  useCheckMerge(t);
  useEffect(() => {
    if (t) onLoaded(t);
  }, [t, onLoaded]);
  const title = t ? `${t.key} · ${t.title}` : 'Ticket';
  // The stage's actions, as on a phone (PDT-955): the last is the filled button; Open in workspace stays as a plain one.
  const stageActions = t ? ticketActions(t, accept !== null) : [];
  const primary = stageActions.at(-1);
  const openWork = t && (
    <Button
      variant={primary === 'open' ? 'primary' : 'secondary'}
      title={workspaceName ? `Shows the ticket's tab in ${workspaceName}` : "Shows the ticket's tab in its project's workspace"}
      onClick={() => void onClose().then((ok) => { if (ok) open(t); })}
    >
      Open in workspace
    </Button>
  );
  const refine = t && (
    <Button variant={primary === 'refine' ? 'primary' : 'secondary'} onClick={() => void runAction(() => refineTicket(qc, t))}>Refine</Button>
  );
  const actions = t && (
    <>
      <MenuButton
        label="Ticket actions"
        placement="top end"
        entries={() => ticketMenu({
          qc, confirm, ticket: t,
          ...(canMakeParts(t) ? { onMakeParts: () => setMaking(true) } : {}),
          onDeleted,
        })}
      />
      {openWork}
      {primary !== 'refine' && stageActions.includes('refine') && refine}
      {t.parts && !isClosed(t.stage) && <Button onClick={() => void runAction(() => startNextPart(start, t))}>Start next part</Button>}
      {primary === 'refine' && refine}
      {primary === 'start' && <Button variant="primary" onClick={() => start(t)}>Start</Button>}
      {primary === 'accept' && <Button ref={acceptButton} variant="primary" aria-haspopup="dialog" onClick={() => setAccepting(true)}>Accept…</Button>}
    </>
  );
  const body = (
    !t ? (
      q.isPending && !missing ? <Skeleton lines={4} label="Loading ticket" /> : <p className="text-sm text-muted-foreground">{q.error?.message ?? 'Ticket not found.'}</p>
    ) : (
      // Sections divided by rules, so the sheet reads as blocks rather than one floating column.
      <div className="flex flex-col divide-y divide-border *:py-4 *:first:pt-1 *:last:pb-1">
        <div className="flex flex-col gap-2 pr-8">
          <span className="flex items-center gap-1 self-start">
            {t.parent && <ParentChip parent={t.parent} projectId={t.projectId} />}
            <TicketKey ticketKey={t.key} />
          </span>
          <TicketTitle ticket={t} className="text-base font-semibold" />
          <StageStepper stage={t.stage} compact />
          <TicketBadges ticket={t} className="flex-wrap" />
          {/* The Parts section below has the parts' progress; this is for a parent whose part list hasn't come. */}
          {t.parts && t.partList.length === 0 && <PartsStepper parts={t.parts} showCount className="w-40" />}
          <MergedBanner ticket={t} className="rounded-md border" />
        </div>
        <TicketDetails ticket={t} />
        <AttemptSection ticket={t} compact />
        {t.overlaps.length > 0 && <TicketOverlaps ticket={t} />}
        <TicketDescription key={t.id} ticket={t} onDirtyChange={onDirtyChange} />
        <PartsSection ticket={t} startNext={false} />
        <TicketLinks ticket={t} />
        <TicketDocuments ticket={t} />
        <TicketAttachments ticketId={t.id} />
        <TicketTimeline ticketId={t.id} recent={5} />
      </div>
    )
  );
  const makeParts = making && t && <MakePartsDialog ticket={t} onClose={() => setMaking(false)} />;
  // On a phone the ticket is its own screen under the top bar (← is Back), not a sheet over it (PDT-112, PDT-119).
  if (phone) {
    if (!shown) return null;
    // Keyed by ticket: its edit, folds and section are its own.
    return t ? <PhoneTicket key={t.id} ticket={t} onDeleted={onDeleted} /> : <div className="px-4 py-3">{body}</div>;
  }
  return (
    <>
    {makeParts}
    {accepting && accept && acceptChoice && (
      <MergeConfirm item={accept} choice={acceptChoice} busy={answering} onCancel={() => setAccepting(false)}
        onConfirm={() => {
          keep(acceptButton.current, footerPrimary(acceptButton.current));
          void answer({ choice: acceptChoice });
        }} />
    )}
    <Sheet
      side="right"
      title={title}
      hideTitle
      open={shown}
      // The backlog stays usable beside the peek. A click on the page closes it, except on a backlog
      // row or a board card or lane, which shows that ticket instead, or on the filter row (PDT-848).
      modal={false}
      keepOpenOn={(el) => el.closest('[role="row"][data-key], [data-peek]') !== null}
      onOpenChange={(o) => { if (!o) void onClose(); }}
      className="w-[32rem] max-w-[90vw]"
      footer={actions}
    >
      {body}
    </Sheet>
    </>
  );
}

/** For `useKeepFocus`: the peek footer's primary button once `from` has gone from it, else its first. */
function footerPrimary(from: Element | null): () => HTMLElement | null | undefined {
  const bar = from?.parentElement;
  return () => (bar?.isConnected ? bar.querySelector<HTMLElement>('button[data-variant="default"]') ?? bar.querySelector<HTMLElement>('button') : null);
}

// ---------------------------------------------------------------------------------------------------------------
// The view

export interface TicketsViewProps {
  backlog: BacklogState;
  projects: Project[];
  /** The projects have loaded: until then the view shows a placeholder, not "Add a project". */
  projectsLoaded?: boolean;
  /** Opens the full New ticket form (in this project, with this title). */
  onNewTicket: (projectId: string | null, title?: string) => void;
  /** The ticket peeked at, by key or id, when something else holds it (the app's route, PDT-111). */
  peek?: TicketPeekState;
}

export interface TicketPeekState {
  ticket: string | null;
  /** `replace`: the same ticket, named by its key instead of its id. */
  onChange: (ref: string | null, opts?: { replace?: boolean }) => void;
}

/** The Tickets view's work area: header (Backlog | Board, New ticket), filters or bulk actions, the paged backlog, the peek. */
export function TicketsView({ backlog, projects, projectsLoaded = true, onNewTicket, peek }: TicketsViewProps) {
  const phone = useMediaQuery(PHONE_QUERY);
  const qc = useQueryClient();
  const confirm = useConfirm();
  const open = useOpenTicket();
  const start = useStartTicket();
  const { projectId, filters, mode } = backlog;
  const project = projects.find((p) => p.id === projectId) ?? null;
  // A project linked to a plugin that imports issues can import one by its key.
  const settings = useQuery({
    queryKey: projectKeys.settings(project?.id ?? ''),
    queryFn: () => api.projectSettings(project!.id),
    enabled: !!project && project.kind !== 'personal',
  });
  const imports = useIssueImports(project ? settings.data : undefined);
  const [importing, setImporting] = useState<IssueImport | null>(null);
  const [saving, setSaving] = useState(false);
  const query = useMemo(() => toQuery(project?.id ?? null, filters), [project?.id, filters]);
  const pages = useTicketPages(query, mode === 'backlog');
  const items = useMemo(() => pages.data?.pages.flatMap((p) => p.items) ?? [], [pages.data]);
  const total = pages.data?.pages[0]?.total;
  useClearToStartToasts(mode === 'backlog' ? items : []);
  const projectIds = useMemo(() => projects.map((p) => p.id), [projects]);
  const labels = useScopeLabels(project?.id ?? null, projectIds);
  const [selection, setSelection] = useState<Set<string>>(new Set());
  // Phones: rows get checkboxes only in bulk mode (a row's menu → Select), which ends once nothing is selected.
  const [selecting, setSelecting] = useState(false);
  const [ownPeek, setOwnPeek] = useState<string | null>(null);
  const peekRef = peek ? peek.ticket : ownPeek;
  const setPeekId = useCallback((ref: string | null) => (peek ? peek.onChange(ref) : setOwnPeek(ref)), [peek]);
  const { id: peekId, missing: peekMissing } = useTicketId(peekRef);
  // An unsaved description edit in the peek: showing another ticket (a row, a card) or closing it asks first.
  const peekEditing = useRef(false);
  const onPeekDirty = useCallback((d: boolean) => { peekEditing.current = d; }, []);
  const switchPeek = useCallback(async (ref: string | null) => {
    // The same ticket (by key or id) keeps the edit.
    if (ref !== peekRef && ref !== peekId && peekEditing.current) {
      const { ok } = await confirm({ title: 'Discard your edit?', body: "The description you're editing hasn't been saved.", action: 'Discard', cancel: 'Keep editing' });
      if (!ok) return false;
    }
    setPeekId(ref);
    return true;
  }, [peekRef, peekId, confirm, setPeekId]);
  const peekTo = useCallback((ref: string | null) => void switchPeek(ref), [switchPeek]);
  // Peeked at by id (a row, a card): the path names it by its key once it has loaded.
  const peekLoaded = useCallback((t: Ticket) => {
    if (peek && peek.ticket && peek.ticket !== t.key && (peek.ticket === t.id || peek.ticket.toUpperCase() === t.key)) peek.onChange(t.key, { replace: true });
  }, [peek]);
  // The groups folded and the scroll come back when the Backlog is left and opened again (PDT-379).
  const [collapsedIds, setCollapsedIds] = useViewState<string[]>(`backlog:collapsed:${filters.group}`, []);
  const collapsed = useMemo(() => new Set(collapsedIds), [collapsedIds]);
  const scrollKey = useViewKey(`backlog:scroll:${project?.id ?? 'all'}`);
  const { openMenu, menu } = useMenuAt();
  const rankable = canRank(project?.id ?? null, filters);

  // Only rows still in the list count as selected (a refetch may have dropped some).
  const selected = useMemo(() => items.filter((t) => selection.has(t.id)), [items, selection]);
  const selectedIds = selected.map((t) => t.id);
  // The list gets only the rows still in it: a key it doesn't show would still make a row click select, not open (PDT-375).
  const selectedKeys = useMemo(() => new Set(selected.map((t) => t.id)), [selected]);
  const bulkMode = !phone || selecting;
  // Rows that left the list (a bulk move out of the filter, a refetch) leave the selection too.
  useEffect(() => {
    if (selection.size !== selected.length) setSelection(new Set(selected.map((t) => t.id)));
  }, [selection, selected]);
  useEffect(() => {
    if (selecting && selected.length === 0) setSelecting(false);
  }, [selecting, selected.length]);
  const clearSelection = useCallback(() => { setSelection(new Set()); setSelecting(false); }, []);
  // Escape anywhere on the page clears the selection; the list, the bar, menus, dialogs and fields handle their own.
  const hasSelection = selected.length > 0;
  useEffect(() => {
    if (!hasSelection) return;
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented) return;
      const el = e.target instanceof Element ? e.target : null;
      if (el?.closest('input, textarea, select, [contenteditable="true"], [role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]')) return;
      clearSelection();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [hasSelection, clearSelection]);
  const allLabels = useMemo(
    () => [...new Set([...labels, ...items.flatMap((t) => t.labels)])].sort(),
    [labels, items],
  );

  const sections = useMemo(() => {
    if (filters.group === 'none') return undefined;
    return groupTickets(items, filters.group).map((g) => ({ ...g, collapsed: collapsed.has(g.id) }));
  }, [items, filters.group, collapsed]);

  const listKey = ticketKeys.list(query);
  const moveRows = (ids: string[], target: string, place: 'before' | 'after') => void runAction(() => rankMove(qc, listKey, ids, target, place));
  const neighbour = (id: string, by: number) => items[items.findIndex((t) => t.id === id) + by];

  // One bulk action at a time (PDT-1031): the bar's buttons and menu entries are disabled while one runs.
  const bulkBusy = useRef(false);
  const [runBulk, bulking] = useAction(async (work: () => Promise<void>) => {
    if (bulkBusy.current) return;
    bulkBusy.current = true;
    try {
      await work();
    } finally {
      bulkBusy.current = false;
    }
  });
  const bulk = (action: Parameters<typeof api.bulkTickets>[0]['action'], value?: string, keep = true) =>
    void runBulk(async () => {
      // Moving tickets at work back before work stops it (PDT-159): ask first.
      const working = action === 'stage' && value && isBeforeWork(value as TicketStage)
        ? selected.filter((t) => t.attempt?.state === 'active')
        : [];
      if (working.length > 0) {
        const n = working.length;
        const { ok } = await confirm({
          title: `Stop the work on ${plural(n, 'ticket')}?`,
          body: `${working.slice(0, 5).map((t) => t.key).join(', ')}${n > 5 ? '…' : ''} ${n === 1 ? 'has an attempt' : 'have attempts'} in progress. Moving ${n === 1 ? 'it' : 'them'} cancels ${n === 1 ? 'its workflow run' : 'their workflow runs'}, stops ${n === 1 ? 'its' : 'their'} sessions and abandons the ${n === 1 ? 'attempt' : 'attempts'}. Worktrees, branches and sessions are kept.`,
          action: 'Stop and move',
          danger: true,
        });
        if (!ok) return;
      }
      await api.bulkTickets({ ids: selectedIds, action, ...(value !== undefined ? { value } : {}) });
      invalidateTickets(qc, selectedIds);
      if (!keep) clearSelection();
    });
  const bulkDelete = () =>
    void runBulk(async () => {
      const n = selectedIds.length;
      const { ok } = await confirm({
        title: `Delete ${plural(n, 'ticket')}?`,
        body: `${selected.slice(0, 5).map((t) => t.key).join(', ')}${n > 5 ? '…' : ''} and their comments and links are deleted. This can't be undone.`,
        action: n === 1 ? 'Delete ticket' : 'Delete tickets',
        danger: true,
      });
      if (!ok) return;
      await api.bulkTickets({ ids: selectedIds, action: 'delete' });
      clearSelection();
      invalidateTickets(qc);
      void invalidateWorkspaces(qc);
    });
  const labelEntries = (): MenuEntry[] => {
    const onSelected = [...new Set(selected.flatMap((t) => t.labels))].sort();
    return [
      { heading: 'Add' },
      ...allLabels.map((l) => ({ label: l, disabled: bulking, onSelect: () => bulk('addLabel', l) })),
      {
        input: 'New label…',
        onSubmit: (v: string) => {
          const l = normaliseLabel(v);
          if (l) bulk('addLabel', l);
        },
      },
      ...(onSelected.length > 0
        ? [{ heading: 'Remove' }, ...onSelected.map((l) => ({ label: l, disabled: bulking, onSelect: () => bulk('removeLabel', l) }))]
        : []),
    ];
  };

  const rowMenu = (t: TicketSummary) => (at: { x: number; y: number }) =>
    openMenu(at, `Ticket ${t.key}`, () => [
      ...(phone && !selecting
        ? [{ label: 'Select', onSelect: () => { setSelection(new Set([t.id])); setSelecting(true); } }, { separator: true } as MenuEntry]
        : []),
      ...ticketMenu({ qc, confirm, ticket: t, onOpen: () => open(t), ...(canStart(t) ? { onStart: () => start(t) } : {}), rank: rankable, onDeleted: () => { if (peekId === t.id) setPeekId(null); } }),
    ]);

  const stageOptions = STAGES.map((s) => ({ value: s, label: STAGE_LABEL[s] }));
  const priorityOptions = PRIORITIES.map((p) => ({ value: p, label: PRIORITY_LABEL[p] }));
  const labelOptions = allLabels.map((l) => ({ value: l, label: l }));
  const scopeName = project ? project.name : 'All projects';

  const empty = (): ReactNode =>
    isDefaultFilter(filters) ? (
      <EmptyState action={<Button size="sm" variant="primary" onClick={() => onNewTicket(project?.id ?? null)}>New ticket</Button>}>
        No Draft or Ready tickets{project ? ` in ${project.name}` : ''}.
      </EmptyState>
    ) : (
      <EmptyState action={<Button size="sm" onClick={backlog.resetFilters}>Clear filters</Button>}>No tickets match these filters.</EmptyState>
    );

  const viewOptions = (
    <>
      <PickChip<GroupBy> label="Group" options={GROUPS} value={filters.group} onChange={(group) => backlog.setFilters({ group })} />
      <PickChip<TicketSort> label="Sort" options={SORTS} value={filters.sort} onChange={(sort) => backlog.setFilters({ sort })} />
    </>
  );

  const priorityEntries = () => PRIORITIES.map((p): MenuEntry => ({ label: PRIORITY_LABEL[p], disabled: bulking, onSelect: () => bulk('priority', p) }));
  // Phones: the moves under one menu, labels and Delete under ⋯, so the bar fits a narrow screen.
  const bulkBar = phone ? (
    <BulkActionBar count={selected.length} onClear={clearSelection}
      className="h-auto min-h-12 border-t border-border pb-[env(safe-area-inset-bottom)]">
      <MenuButton
        label="Move"
        placement="top start"
        entries={() => [
          { label: 'Move to Ready', disabled: bulking, onSelect: () => bulk('stage', 'ready') },
          { label: 'Move to To do', disabled: bulking, onSelect: () => bulk('stage', 'todo') },
          { label: 'Move to top', disabled: bulking, onSelect: () => bulk('top') },
        ]}
      >
        <Button size="sm" compact variant="ghost">Move <ChevronDown aria-hidden /></Button>
      </MenuButton>
      <MenuButton label="Set priority" placement="top start" entries={priorityEntries}>
        <Button size="sm" compact variant="ghost">Priority <ChevronDown aria-hidden /></Button>
      </MenuButton>
      <MenuButton
        label="More bulk actions"
        placement="top end"
        entries={() => [{ submenu: 'Label', entries: labelEntries(), disabled: bulking }, { separator: true }, { label: 'Delete…', danger: true, disabled: bulking, onSelect: bulkDelete }]}
      />
    </BulkActionBar>
  ) : (
    <BulkActionBar count={selected.length} noun={selected.length === 1 ? 'ticket' : 'tickets'} onClear={clearSelection}>
      <Button size="sm" compact variant="ghost" disabled={bulking} onClick={() => bulk('stage', 'ready')}>Move to Ready</Button>
      <Button size="sm" compact variant="ghost" disabled={bulking} onClick={() => bulk('stage', 'todo')}>Move to To do</Button>
      <MenuButton label="Set priority" placement="bottom start" entries={priorityEntries}>
        <Button size="sm" compact variant="ghost">Priority <ChevronDown aria-hidden /></Button>
      </MenuButton>
      <MenuButton label="Labels" placement="bottom start" entries={labelEntries}>
        <Button size="sm" compact variant="ghost">Label <ChevronDown aria-hidden /></Button>
      </MenuButton>
      <Button size="sm" compact variant="ghost" disabled={bulking} onClick={() => bulk('top')}>Move to top</Button>
      <Button size="sm" compact variant="ghost" className="text-destructive" disabled={bulking} onClick={bulkDelete}>Delete…</Button>
    </BulkActionBar>
  );

  // Phones: each import under the top bar's ⋯ (the list screen only).
  const phoneImports = phone && peekRef === null && !!project ? imports : [];
  useTopBarActions(phoneImports.length > 0 ? () => phoneImports.map((i) => ({ label: `${i.title}…`, onSelect: () => setImporting(i) })) : null);

  let body: ReactNode;
  if (!projectsLoaded) {
    body = <div className="p-3"><Skeleton lines={3} label="Loading tickets" /></div>;
  } else if (projects.length === 0) {
    body = <EmptyState>Add a project in Settings to start writing tickets.</EmptyState>;
  } else if (mode === 'board') {
    body = <Board projectId={project?.id ?? null} filters={filters} onPeek={peekTo} phone={phone} />;
  } else if (pages.isPending) {
    body = <div className="p-3"><Skeleton lines={3} label="Loading tickets" /></div>;
  } else if (pages.isError && !pages.data) {
    body = <div className="p-3"><LoadError what="Tickets" error={pages.error} onRetry={() => void pages.refetch()} /></div>;
  } else {
    body = (
      <DataList<TicketSummary>
        // React Aria's GridList can't gain or lose drag and drop in place: a new list when ranking turns on or off.
        key={rankable && !phone ? 'ranked' : 'plain'}
        aria-label="Tickets"
        striped
        {...(sections ? { sections } : { items })}
        dependencies={[phone, rankable, bulkMode]}
        rowHeight={phone ? 56 : 36}
        selectable={bulkMode}
        selectedKeys={selectedKeys}
        onSelectionChange={setSelection}
        onAction={peekTo}
        // Phones rank from the row's menu (Move to top / bottom): no drag on touch.
        {...(rankable && !phone
          ? {
              dragKind: 'ticket',
              onMove: (m) => moveRows(m.ids, m.before ?? m.after!, m.before ? 'before' : 'after'),
              onMoveUp: (id) => { const n = neighbour(id, -1); if (n) moveRows([id], n.id, 'before'); },
              onMoveDown: (id) => { const n = neighbour(id, 1); if (n) moveRows([id], n.id, 'after'); },
            }
          : {})}
        onToggleSection={(id) => setCollapsedIds((c) => (c.includes(id) ? c.filter((x) => x !== id) : [...c, id]))}
        initialScrollTop={readViewState<number>(scrollKey)}
        onScrollTopChange={(top) => writeViewState(scrollKey, top)}
        {...(pages.hasNextPage ? { onEndReached: () => void pages.fetchNextPage() } : {})}
        loadingMore={pages.isFetchingNextPage}
        renderEmpty={empty}
        // Phones: room under the last row for the floating ＋.
        className={cn('min-h-0 flex-1', phone && 'pb-20')}
      >
        {(t) => (
          <DataListRow
            id={t.id}
            textValue={`${t.key} ${t.title}`}
            onMenu={rowMenu(t)}
            trailing={!phone && <RelativeTime time={t.updatedAt} className="w-16 text-right text-meta text-muted-foreground" />}
          >
            <TicketRowContent t={t} phone={phone} />
          </DataListRow>
        )}
      </DataList>
    );
  }

  const ticketPeek = <TicketPeek ticketId={peekId} open={peekRef !== null} missing={peekMissing} onClose={() => switchPeek(null)} onDeleted={() => setPeekId(null)} onDirtyChange={onPeekDirty} onLoaded={peekLoaded} phone={phone} />;
  // On a phone a peeked ticket is its own screen, in place of the list.
  if (phone && peekRef !== null) return <div className="flex min-h-0 flex-1 flex-col">{ticketPeek}</div>;
  if (phone) {
    return (
      <div className="relative flex min-h-0 flex-1 flex-col">
        {projects.length > 0 && <PhoneToolbar backlog={backlog} labels={allLabels} total={total} />}
        <div className="flex min-h-0 flex-1 flex-col">{body}</div>
        {mode === 'backlog' && selected.length > 0 ? (
          bulkBar
        ) : (
          projects.length > 0 && <NewFab label="New ticket" onClick={() => onNewTicket(project?.id ?? null)} />
        )}
        {importing && project && <ImportByKeyDialog projectId={project.id} source={importing} onClose={() => setImporting(null)} />}
        {menu}
        {ticketPeek}
      </div>
    );
  }
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <ViewHeader
        title="Tickets"
        meta={
          <>
            <SegmentedControl
              aria-label="Tickets view"
              size="sm"
              options={[{ value: 'backlog', label: 'Backlog' }, { value: 'board', label: 'Board' }]}
              value={mode}
              onChange={backlog.setMode}
            />
            <span className="truncate max-sm:hidden">
              {scopeName}
              {mode === 'backlog' && total !== undefined && ` · ${plural(total, 'ticket')}`}
            </span>
            {/* Beside the count the filters change, so the filter row keeps to one line (PDT-672). */}
            {mode === 'backlog' && !isDefaultFilter(filters) && (
              <span className="flex shrink-0 items-center">
                <Button variant="ghost" size="sm" compact onClick={backlog.resetFilters}>Clear</Button>
                <Button variant="ghost" size="sm" compact onClick={() => setSaving(true)}>Save…</Button>
              </span>
            )}
          </>
        }
        actions={
          <>
            {mode === 'board' && project && <BoardViewMenu projectId={project.id} />}
            {project && imports.map((i) => (
              <Button key={i.integration} size="sm" onClick={() => setImporting(i)}>{i.title}…</Button>
            ))}
            <Button variant="primary" size="sm" disabled={projects.length === 0} onClick={() => onNewTicket(project?.id ?? null)}>
              <Plus aria-hidden /> <span className="max-sm:sr-only">New ticket</span>
            </Button>
            {importing && project && <ImportByKeyDialog projectId={project.id} source={importing} onClose={() => setImporting(null)} />}
          </>
        }
      />
      {projects.length > 0 && (
        <>
          {/* Sized to the room left of the ticket panel (the same width as TicketPeek's sheet); below 60rem the chips
              after Stage fold into one Filters popover, and using them leaves the ticket open (PDT-848). */}
          <div data-peek className={cn('@container shrink-0 border-b border-border', peekRef !== null && 'pr-[min(32rem,90vw)]')}>
            {mode === 'backlog' && selected.length > 0 ? bulkBar : (
              // The Board's columns are the stages: no Stage chip and no view options there.
              <FilterBar
                search={filters.q}
                onSearchChange={(q) => backlog.setFilters({ q })}
                searchLabel="Search tickets"
                trailing={mode === 'backlog' ? <span className="hidden items-center gap-1.5 @min-[60rem]:flex">{viewOptions}</span> : null}
              >
                {mode === 'backlog' && (
                  <MultiChip<TicketStage>
                    label="Stage"
                    text={stagesText(filters.stages)}
                    set={!sameStages(filters.stages, BACKLOG_STAGES)}
                    options={stageOptions}
                    selected={filters.stages} onChange={(stages) => backlog.setFilters({ stages })}
                    footer={<StagePresets stages={filters.stages} onChange={(stages) => backlog.setFilters({ stages })} />} />
                )}
                <span className="hidden items-center gap-1.5 @min-[60rem]:flex">
                  <MultiChip<Priority> label="Priority" options={priorityOptions} selected={filters.priorities} onChange={(priorities) => backlog.setFilters({ priorities })} />
                  <MultiChip<string> label="Label" options={labelOptions} selected={filters.labels} onChange={(l) => backlog.setFilters({ labels: l })} />
                  <ChoiceChip label="Blocked" yes="Blocked" no="Unblocked" value={filters.blocked} onChange={(blocked) => backlog.setFilters({ blocked })} />
                  <ChoiceChip label="Overlap" yes="With overlap" no="No overlap" value={filters.conflicts} onChange={(conflicts) => backlog.setFilters({ conflicts })} />
                  {mode === 'backlog' && <span aria-hidden className="h-4 w-px bg-border" />}
                </span>
                <span className="@min-[60rem]:hidden">
                  <FiltersPopover backlog={backlog} labels={allLabels} />
                </span>
              </FilterBar>
            )}
          </div>
          {mode === 'backlog' && project && <QuickAdd projectId={project.id} before={rankable ? items[0]?.id : undefined} onDetails={(title) => onNewTicket(project.id, title)} />}
        </>
      )}
      <div className="flex min-h-0 flex-1 flex-col">{body}</div>
      {menu}
      {ticketPeek}
      {saving && <SaveFilterDialog onSave={backlog.saveFilter} onClose={() => setSaving(false)} />}
    </div>
  );
}
