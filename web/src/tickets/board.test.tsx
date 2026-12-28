import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Session } from '../api/gen/Session';
import { renderWithQuery, stubApi, type Call } from '../test-utils';
import { OpenTicketContext, StartTicketContext } from './actions';
import { agentLine, boardSplits, cardActivity, displayColumns, DONE_WINDOW_MS, inColumn } from './Board';
import { COLLAPSED_KEY } from './BoardLanes';
import { event, page, params, project, summary, ticket } from './fixtures';
import { TicketsView } from './TicketsView';
import { useBacklog } from './useBacklog';

beforeEach(() => {
  localStorage.clear();
  // The board segment, remembered per browser.
  localStorage.setItem('pdt.tickets.view', JSON.stringify({ projectId: null, mode: 'board', filters: {} }));
});
afterEach(() => vi.unstubAllGlobals());

const attempt = { id: 'a1', branch: 'pdt/ALP-2-cache', baseBranch: 'main', worktreeId: 'w1', state: 'active' as const, createdAt: 1, endedAt: null, lastHead: null, workspaceId: null, ci: null, pr: null };
const columns = {
  todo: [summary(1, { stage: 'todo', priority: 'high', labels: ['ui'] }), summary(4, { stage: 'todo', blockedBy: 1 })],
  in_progress: [summary(2, { stage: 'in_progress', title: 'Cache', attempt })],
  done: [summary(3, { stage: 'done', closedAt: Date.now() })],
} as Record<string, ReturnType<typeof summary>[]>;

const agent: Session = {
  id: 's1', projectId: project.id, worktreeId: 'w1', kind: 'agent_tui', agent: 'claude', bypassPermissions: false, title: 'Claude · ALP-2',
  cwd: '/r', status: 'running', exitCode: null, createdAt: 1, endedAt: null, externalSessionId: null, freshStartedAt: null,
  activity: 'needs_you', attentionAt: null, lastViewedAt: null, unseen: false, attemptId: 'a1', ticket: { id: 't2', key: 'ALP-2' },
  mode: 'terminal', model: null, permissionMode: null, persona: null, background: [], instance: null,
};

function stub(extra: Parameters<typeof stubApi>[0] = {}): Call[] {
  return stubApi({
    'GET /api/tickets': (c: Call) => page(columns[params(c.path).stage] ?? []),
    'GET /api/projects': [project],
    [`GET /api/projects/${project.id}/sessions`]: [agent],
    [`GET /api/projects/${project.id}/labels`]: [],
    'GET /api/tickets/t1': ticket(1, { stage: 'todo' }),
    'GET /api/tickets/t1/events': { items: [event('e1')], nextCursor: null },
    'PATCH /api/tickets/t1': (c: Call) => ticket(1, c.body as object),
    ...extra,
  });
}

function Harness({ onOpen = vi.fn(), onStart = vi.fn() }: { onOpen?: (t: { id: string }) => void; onStart?: (t: { id: string }) => void }) {
  const backlog = useBacklog();
  return (
    <OpenTicketContext.Provider value={onOpen}>
      <StartTicketContext.Provider value={onStart}>
        <TicketsView backlog={backlog} projects={[project]} onNewTicket={() => {}} />
      </StartTicketContext.Provider>
    </OpenTicketContext.Provider>
  );
}

const column = (name: string) => screen.getByRole('region', { name });
const card = async (name: RegExp) => (await screen.findAllByRole('listitem', { name })).find((el) => el.tagName === 'LI')!;

/** A DataTransfer for fireEvent (jsdom has none). */
function transfer() {
  const data: Record<string, string> = {};
  return {
    data,
    types: ['text/plain'],
    setData: (k: string, v: string) => { data[k] = v; },
    getData: (k: string) => data[k] ?? '',
    effectAllowed: 'all',
    dropEffect: 'none',
  };
}

describe('board', () => {
  it('shows To do, In progress and Done with their own queries; Done is the last two weeks, newest first', async () => {
    const calls = stub();
    const before = Date.now();
    renderWithQuery(<Harness />);
    expect(await within(column('To do')).findByText('Ticket 1')).toBeInTheDocument();
    expect(await within(column('In progress')).findByText('Cache')).toBeInTheDocument();
    expect(await within(column('Done')).findByText('Ticket 3')).toBeInTheDocument();
    expect(within(column('To do')).getByText('Blocked')).toBeInTheDocument();
    const lists = calls.filter((c) => c.path.startsWith('/api/tickets?')).map((c) => params(c.path));
    // Cards never include parents: they head lanes.
    expect(lists).toContainEqual({ stage: 'todo', hasParts: 'false', limit: '50' });
    expect(lists).toContainEqual({ stage: 'in_progress', hasParts: 'false', limit: '50' });
    expect(lists).toContainEqual({ stage: 'todo,in_progress', hasParts: 'true', limit: '100' });
    const done = lists.find((q) => q.stage === 'done')!;
    expect(done.sort).toBe('updated');
    expect(Number(done.closedAfter)).toBeGreaterThanOrEqual(before - DONE_WINDOW_MS);
    expect(Number(done.closedAfter)).toBeLessThanOrEqual(Date.now() - DONE_WINDOW_MS);
    // The started card: its branch and the attempt's agent state.
    const started = await card(/ALP-2/);
    expect(within(started).getByText('pdt/ALP-2-cache')).toBeInTheDocument();
    expect(await within(started).findByLabelText('Needs you')).toBeInTheDocument();
  });

  it('puts an eye on watched cards, naming who, from one watches request for the whole board', async () => {
    const w = (id: string, targetId: string, sessionId: string | null, watcher: string) => ({
      id, target: 'ticket', targetId, targetLabel: '', targetTitle: null, targetState: null, workflowId: null, sessionId, watcher,
      events: ['finished'], once: true, createdAt: 1,
    });
    const calls = stub({ 'GET /api/watches': [w('w1', 't1', null, 'you'), w('w2', 't1', 'pm', 'PM “Docs”'), w('w3', 't2', 'pm', 'PM “Docs”')] });
    renderWithQuery(<Harness />);
    expect(await within(await card(/ALP-1/)).findByRole('img', { name: 'Watched by you and PM “Docs”' })).toBeInTheDocument();
    expect(await within(await card(/ALP-2/)).findByRole('img', { name: 'Watched by PM “Docs”' })).toBeInTheDocument();
    expect(within(await card(/ALP-4/)).queryByRole('img', { name: /^Watched by/ })).not.toBeInTheDocument();
    expect(calls.filter((c) => c.path.startsWith('/api/watches')).map((c) => c.path)).toEqual(['/api/watches']);
  });

  it("offers every project's labels in the Label filter with All projects, without visiting the Backlog first", async () => {
    stub({ [`GET /api/projects/${project.id}/labels`]: ['ui', 'auth'] });
    renderWithQuery(<Harness />);
    await within(column('To do')).findByText('Ticket 1');
    await userEvent.click(screen.getByRole('button', { name: 'Label filter' }));
    expect(await screen.findByRole('checkbox', { name: 'auth' })).toBeInTheDocument();
    expect(screen.getByRole('checkbox', { name: 'ui' })).toBeInTheDocument();
  });

  it('follows the project chosen for the backlog', async () => {
    localStorage.setItem('pdt.tickets.view', JSON.stringify({ projectId: project.id, mode: 'board', filters: {} }));
    const calls = stub();
    renderWithQuery(<Harness />);
    await within(column('To do')).findByText('Ticket 1');
    const lists = calls.filter((c) => c.path.startsWith('/api/tickets?')).map((c) => params(c.path));
    expect(lists.every((q) => q.project === project.id)).toBe(true);
  });

  it("keeps the project's Done window, for the Done column and the closed parents' lanes, and changes it from the View menu", async () => {
    localStorage.setItem('pdt.tickets.view', JSON.stringify({ projectId: project.id, mode: 'board', filters: {} }));
    const day = 24 * 60 * 60 * 1000;
    const calls = stub({
      // Nothing closed lately: the empty Done column names the window.
      'GET /api/tickets': (c: Call) => page(params(c.path).stage === 'done' ? [] : columns[params(c.path).stage] ?? []),
      [`GET /api/projects/${project.id}/board`]: { doneWindowDays: 3 },
      [`PUT /api/projects/${project.id}/board`]: (c: Call) => c.body,
    });
    renderWithQuery(<Harness />);
    const menu = await screen.findByRole('button', { name: 'Board view: Done shows last 3 days' });
    const windows = (stage: string) => calls
      .filter((c) => c.path.startsWith('/api/tickets?')).map((c) => params(c.path))
      .filter((q) => q.stage === stage && q.closedAfter).map((q) => Math.round((Date.now() - Number(q.closedAfter)) / day));
    await waitFor(() => expect(windows('done')).toContain(3));
    expect(await within(column('Done')).findByText('Nothing done in the last 3 days.')).toBeInTheDocument();
    expect(windows('done,wont_do')).toContain(3);
    await userEvent.click(menu);
    await userEvent.click(await screen.findByRole('menuitem', { name: 'Last 7 days' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PUT')?.body).toEqual({ doneWindowDays: 7 }));
    expect(await screen.findByRole('button', { name: 'Board view: Done shows last 7 days' })).toBeInTheDocument();
    await waitFor(() => expect(windows('done')).toContain(7));
    expect(await within(column('Done')).findByText('Nothing done in the last 7 days.')).toBeInTheDocument();
    expect(windows('done,wont_do')).toContain(7);
  });

  it('has no View menu on the board across all projects', async () => {
    stub();
    renderWithQuery(<Harness />);
    await within(column('To do')).findByText('Ticket 1');
    expect(screen.queryByRole('button', { name: /Board view/ })).not.toBeInTheDocument();
  });

  it('moves a card to another column by dragging it there', async () => {
    const calls = stub();
    renderWithQuery(<Harness />);
    const c = await card(/ALP-1 Ticket 1/);
    expect(c).toHaveAttribute('draggable', 'true');
    const dt = transfer();
    fireEvent.dragStart(c, { dataTransfer: dt });
    expect(dt.data['text/plain']).toBe('pdt:ticket:t1');
    fireEvent.dragOver(column('Done'), { dataTransfer: dt });
    fireEvent.drop(column('Done'), { dataTransfer: dt });
    await waitFor(() => expect(calls.find((x) => x.method === 'PATCH')?.body).toEqual({ stage: 'done' }));
  });

  it('opens the Start dialog for a To do card dropped on In progress, rather than moving it with nobody on it', async () => {
    const calls = stub();
    const onStart = vi.fn();
    renderWithQuery(<Harness onStart={onStart} />);
    const c = await card(/ALP-1 Ticket 1/);
    const dt = transfer();
    fireEvent.dragStart(c, { dataTransfer: dt });
    fireEvent.dragOver(column('In progress'), { dataTransfer: dt });
    fireEvent.drop(column('In progress'), { dataTransfer: dt });
    await waitFor(() => expect(onStart).toHaveBeenCalledWith(expect.objectContaining({ id: 't1' })));
    expect(calls.find((x) => x.method === 'PATCH')).toBeUndefined();
  });

  it('ignores a drop on the column the card is already in', async () => {
    const calls = stub();
    renderWithQuery(<Harness />);
    const c = await card(/ALP-1 Ticket 1/);
    const dt = transfer();
    fireEvent.dragStart(c, { dataTransfer: dt });
    fireEvent.drop(column('To do'), { dataTransfer: dt });
    // Then a drop that moves it: its PATCH is the only one.
    const again = transfer();
    fireEvent.dragStart(c, { dataTransfer: again });
    fireEvent.dragOver(column('Done'), { dataTransfer: again });
    fireEvent.drop(column('Done'), { dataTransfer: again });
    await waitFor(() => expect(calls.some((x) => x.method === 'PATCH')).toBe(true));
    expect(calls.filter((x) => x.method === 'PATCH').map((x) => x.body)).toEqual([{ stage: 'done' }]);
  });

  it('moves a card from its menu, and offers Start… for a To do ticket', async () => {
    const onStart = vi.fn();
    const calls = stub();
    renderWithQuery(<Harness onStart={onStart} />);
    await card(/ALP-1 Ticket 1/);
    await userEvent.click(screen.getByRole('button', { name: 'Actions for ALP-1' }));
    let menu = await screen.findByRole('menu', { name: 'Actions for ALP-1' });
    await userEvent.click(within(menu).getByRole('menuitem', { name: 'Move to' }));
    await userEvent.click(await screen.findByRole('menuitem', { name: 'Done' }));
    await waitFor(() => expect(calls.find((x) => x.method === 'PATCH')?.body).toEqual({ stage: 'done' }));

    await userEvent.click(screen.getByRole('button', { name: 'Actions for ALP-1' }));
    menu = await screen.findByRole('menu', { name: 'Actions for ALP-1' });
    await userEvent.click(within(menu).getByRole('menuitem', { name: 'Start…' }));
    expect(onStart).toHaveBeenCalledWith(expect.objectContaining({ id: 't1' }));
  });

  it('opens the card menu on right-click', async () => {
    const onOpen = vi.fn();
    stub();
    renderWithQuery(<Harness onOpen={onOpen} />);
    const c = await card(/ALP-1 Ticket 1/);
    await userEvent.pointer({ keys: '[MouseRight]', target: within(c).getByRole('button', { name: /Ticket 1/ }) });
    const menu = await screen.findByRole('menu', { name: 'Ticket ALP-1' });
    for (const name of ['Open', 'Start…', 'Move to', 'Delete…']) expect(within(menu).getByRole('menuitem', { name })).toBeInTheDocument();
    await userEvent.click(within(menu).getByRole('menuitem', { name: 'Open' }));
    expect(onOpen).toHaveBeenCalledWith(expect.objectContaining({ id: 't1' }));
  });

  it('opens a card in the peek, which offers Start', async () => {
    const onStart = vi.fn();
    stub();
    renderWithQuery(<Harness onStart={onStart} />);
    const c = await card(/ALP-1 Ticket 1/);
    await userEvent.click(within(c).getByRole('button', { name: /Ticket 1/ }));
    const sheet = await screen.findByRole('dialog', { name: 'ALP-1 · Ticket 1' });
    await userEvent.click(within(sheet).getByRole('button', { name: 'Start' }));
    expect(onStart).toHaveBeenCalledWith(expect.objectContaining({ id: 't1' }));
  });

  it('shows one column at a time on a phone', async () => {
    vi.stubGlobal('matchMedia', (q: string) => ({ matches: q.includes('max-width'), media: q, addEventListener: () => {}, removeEventListener: () => {} }));
    stub();
    renderWithQuery(<Harness />);
    expect(await screen.findByText('Ticket 1')).toBeInTheDocument();
    expect(screen.queryByRole('region', { name: 'In progress' })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: /^In progress/ }));
    expect(await screen.findByText('Cache')).toBeInTheDocument();
    expect(screen.queryByText('Ticket 1')).not.toBeInTheDocument();
    // Touch: no native drag.
    expect(await card(/ALP-2/)).toHaveAttribute('draggable', 'false');
  });

  it('picks the column from chips with counts, or by a swipe sideways, on a phone', async () => {
    vi.stubGlobal('matchMedia', (q: string) => ({ matches: q.includes('max-width'), media: q, addEventListener: () => {}, removeEventListener: () => {} }));
    stub();
    renderWithQuery(<Harness />);
    const chips = await screen.findByRole('group', { name: 'Board column' });
    await waitFor(() => expect(within(chips).getByRole('button', { name: 'To do (2)' })).toHaveAttribute('aria-pressed', 'true'));
    expect(within(chips).getByRole('button', { name: 'In progress (1)' })).toHaveAttribute('aria-pressed', 'false');
    expect(within(chips).getByRole('button', { name: 'Done (1)' })).toBeInTheDocument();
    const board = chips.parentElement!;
    const swipe = (from: number, to: number, y = 300) => {
      fireEvent.touchStart(board, { touches: [{ clientX: from, clientY: y }] });
      fireEvent.touchEnd(board, { changedTouches: [{ clientX: to, clientY: y + 5 }] });
    };
    // Left: the next column.
    swipe(300, 150);
    expect(await screen.findByText('Cache')).toBeInTheDocument();
    expect(within(chips).getByRole('button', { name: 'In progress (1)' })).toHaveAttribute('aria-pressed', 'true');
    // Too short, mostly vertical, or from the screen's edge (the system Back gesture): nothing.
    swipe(300, 270);
    fireEvent.touchStart(board, { touches: [{ clientX: 300, clientY: 100 }] });
    fireEvent.touchEnd(board, { changedTouches: [{ clientX: 220, clientY: 400 }] });
    swipe(10, 200);
    expect(within(chips).getByRole('button', { name: 'In progress (1)' })).toHaveAttribute('aria-pressed', 'true');
    // On the chips (which scroll sideways on their own): the column stays.
    fireEvent.touchStart(within(chips).getByRole('button', { name: 'Done (1)' }), { touches: [{ clientX: 300, clientY: 140 }] });
    fireEvent.touchEnd(within(chips).getByRole('button', { name: 'Done (1)' }), { changedTouches: [{ clientX: 100, clientY: 142 }] });
    expect(within(chips).getByRole('button', { name: 'In progress (1)' })).toHaveAttribute('aria-pressed', 'true');
    // Right: the previous one.
    swipe(100, 250);
    expect(await screen.findByText('Ticket 1')).toBeInTheDocument();
    expect(within(chips).getByRole('button', { name: 'To do (2)' })).toHaveAttribute('aria-pressed', 'true');
  });

  it("moves a card to another column from its long-press menu on a phone", async () => {
    vi.stubGlobal('matchMedia', (q: string) => ({ matches: q.includes('max-width'), media: q, addEventListener: () => {}, removeEventListener: () => {} }));
    const calls = stub();
    renderWithQuery(<Harness />);
    const c = await card(/ALP-1 Ticket 1/);
    await userEvent.pointer({ keys: '[MouseRight]', target: within(c).getByRole('button', { name: /Ticket 1/ }) });
    await userEvent.click(await screen.findByRole('menuitem', { name: 'Move to' }));
    await userEvent.click(await screen.findByRole('menuitem', { name: 'In progress' }));
    await waitFor(() => expect(calls.find((x) => x.method === 'PATCH')).toMatchObject({ path: '/api/tickets/t1', body: { stage: 'in_progress' } }));
  });
});

describe('card activity', () => {
  it("rolls up the attempt's sessions and the ones steps started on the ticket, not an earlier attempt's", () => {
    const card = { id: 't2', attempt };
    const idle = { ...agent, activity: 'idle' as const };
    // A Reviewer's session belongs to the ticket without the attempt.
    const reviewer = { ...agent, id: 's2', title: 'Reviewer · ALP-2', attemptId: null, activity: 'needs_you' as const };
    const old = { ...agent, id: 's0', attemptId: 'a0', activity: 'needs_you' as const };
    expect(cardActivity(card, [idle, old])).toEqual(cardActivity(card, [idle]));
    expect(cardActivity(card, [idle, reviewer])).toEqual(cardActivity(card, [reviewer]));
    expect(cardActivity(card, [idle, reviewer])).not.toEqual(cardActivity(card, [idle]));
  });
});

describe('board pipeline stages', () => {
  it('splits In progress into Code, Review, QA and Accept once a card has a stage, with its owner on the card', async () => {
    const calls = stub({
      'GET /api/tickets': (c: Call) => page(({
        todo: columns.todo,
        in_progress: [
          summary(2, { stage: 'in_progress', title: 'Cache', attempt }),
          summary(5, { stage: 'in_progress', title: 'Reviewing', pipelineStage: 'review',
            agent: { persona: 'Reviewer', state: 'working', sessionId: 's9', busy: true, runId: 'r1', background: [] } }),
          summary(6, { stage: 'in_progress', title: 'Accepting', pipelineStage: 'accept',
            agent: { persona: null, state: 'yours', sessionId: null, busy: false, runId: 'r2', background: [] } }),
        ],
        done: columns.done,
      } as Record<string, ReturnType<typeof summary>[]>)[params(c.path).stage] ?? []),
      'PATCH /api/tickets/t3': (c: Call) => ticket(3, c.body as object),
    });
    const onStart = vi.fn();
    renderWithQuery(<Harness onStart={onStart} />);
    expect(await within(await screen.findByRole('region', { name: 'Review' })).findByText('Reviewing')).toBeInTheDocument();
    expect(within(column('Review')).getByText('Reviewer · working')).toBeInTheDocument();
    expect(within(column('Accept')).getByText('Your turn')).toBeInTheDocument();
    // No stage yet: under Code.
    expect(within(column('Code')).getByText('Cache')).toBeInTheDocument();
    expect(screen.queryByRole('region', { name: 'In progress' })).toBeNull();
    // A To do card dropped on any stage opens the Start dialog (the workflow owns the stage); a Done card dropped on
    // one moves back to In progress.
    const dt = transfer();
    fireEvent.dragStart(await card(/ALP-1 Ticket 1/), { dataTransfer: dt });
    fireEvent.dragOver(column('QA'), { dataTransfer: dt });
    fireEvent.drop(column('QA'), { dataTransfer: dt });
    await waitFor(() => expect(onStart).toHaveBeenCalledWith(expect.objectContaining({ id: 't1' })));
    expect(calls.find((x) => x.method === 'PATCH')).toBeUndefined();
    fireEvent.dragStart(await card(/ALP-3 Ticket 3/), { dataTransfer: dt });
    fireEvent.drop(column('Code'), { dataTransfer: dt });
    await waitFor(() => expect(calls.find((x) => x.method === 'PATCH')?.body).toEqual({ stage: 'in_progress' }));
  });

  it('folds an empty stage to a strip that still takes drops, and opens every stage while a card is dragged', async () => {
    stub({
      'GET /api/tickets': (c: Call) => page(({
        todo: columns.todo,
        in_progress: [summary(5, { stage: 'in_progress', title: 'Reviewing', pipelineStage: 'review' })],
        done: columns.done,
      } as Record<string, ReturnType<typeof summary>[]>)[params(c.path).stage] ?? []),
    });
    const onStart = vi.fn();
    renderWithQuery(<Harness onStart={onStart} />);
    expect(await within(await screen.findByRole('region', { name: 'Review' })).findByText('Reviewing')).toBeInTheDocument();
    expect(column('QA')).toHaveClass('w-9');
    expect(column('Review')).not.toHaveClass('w-9');
    // To do and Done never fold: they keep their empty states.
    expect(column('To do')).not.toHaveClass('w-9');
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const dt = transfer();
    fireEvent.dragStart(await card(/ALP-1 Ticket 1/), { dataTransfer: dt });
    await vi.runAllTimersAsync();
    vi.useRealTimers();
    await waitFor(() => expect(column('QA')).not.toHaveClass('w-9'));
    fireEvent.drop(column('QA'), { dataTransfer: dt });
    await waitFor(() => expect(onStart).toHaveBeenCalledWith(expect.objectContaining({ id: 't1' })));
    await waitFor(() => expect(column('QA')).toHaveClass('w-9'));
  });

  it('puts a step waiting on you before the title, in full', async () => {
    stub({
      'GET /api/tickets': (c: Call) => page(({
        in_progress: [summary(6, { stage: 'in_progress', title: 'Accepting', pipelineStage: 'accept',
          agent: { persona: 'Accept', state: 'yours', sessionId: null, busy: false, runId: 'r2', background: [] } })],
      } as Record<string, ReturnType<typeof summary>[]>)[params(c.path).stage] ?? []),
    });
    renderWithQuery(<Harness />);
    const el = await card(/ALP-6 Accepting/);
    const turn = within(el).getByText('Your turn · Accept');
    expect(turn).not.toHaveClass('truncate');
    expect(turn.compareDocumentPosition(within(el).getByText('Accepting')) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('places cards and words their owner', () => {
    expect(boardSplits([{ pipelineStage: null }, { pipelineStage: 'refine' }])).toBe(false);
    expect(boardSplits([{ pipelineStage: 'qa' }])).toBe(true);
    expect(displayColumns(true).map((c) => c.title)).toEqual(['To do', 'Code', 'Review', 'QA', 'Accept', 'Merge', 'Done']);
    const [, code, review, , , merge] = displayColumns(true);
    expect(inColumn({ pipelineStage: 'merge' }, merge)).toBe(true);
    expect(inColumn({ pipelineStage: 'merge_blocked' }, merge)).toBe(true);
    expect(inColumn({ pipelineStage: 'merge_blocked' }, code)).toBe(false);
    expect(inColumn({ pipelineStage: null }, code)).toBe(true);
    expect(inColumn({ pipelineStage: 'review' }, code)).toBe(false);
    expect(inColumn({ pipelineStage: 'review' }, review)).toBe(true);
    const a = { persona: 'Coder', sessionId: null, busy: false, runId: null, background: [] };
    expect(agentLine({ ...a, state: 'asking' }).text).toBe('Coder asks you');
    expect(agentLine({ ...a, state: 'held' }).text).toBe('Waiting on your answer · Coder');
    expect(agentLine({ ...a, persona: null, state: 'held' }).text).toBe('Waiting on your answer');
    expect(agentLine({ ...a, state: 'stalled' }).dot.dot).toBe('failed');
    expect(agentLine({ ...a, state: 'queued' }).text).toBe('Coder · waiting for a slot');
    expect(agentLine({ ...a, state: 'yours' }).text).toBe('Your turn · Coder');
    expect(agentLine({ ...a, state: 'working', busy: true }).dot.pulse).toBe(true);
    expect(agentLine({ ...a, state: 'background', background: ['Run pytest'] }).text)
      .toBe('Coder · waiting on background task: Run pytest');
    const out = agentLine({ ...a, state: 'logged_out', background: ['Claude'] });
    expect([out.text, out.dot.dot]).toEqual(["Coder · waiting: Claude isn't logged in", 'failed']);
  });
});

describe('board lanes', () => {
  const progress = (segments: ('done' | 'progress' | 'todo' | 'backlog')[]) => ({
    total: segments.length, done: segments.filter((s) => s === 'done').length, merged: 0, review: 0,
    progress: segments.filter((s) => s === 'progress').length, todo: segments.filter((s) => s === 'todo').length,
    backlog: segments.filter((s) => s === 'backlog').length, segments,
  });
  // PDT-like: parent ALP-10 (rank b) with parts in To do and In progress; parent ALP-20 (rank a, picked, nothing on
  // the board); ALP-1 is not a part.
  const p10 = summary(10, { title: 'Phase five', stage: 'in_progress', rank: 'b', parts: progress(['done', 'progress', 'todo']) });
  const p20 = summary(20, { title: 'Phase seven', stage: 'todo', rank: 'a', parts: progress(['backlog']) });
  const asPart = (n: number, stage: 'todo' | 'in_progress' | 'done', parent = p10) =>
    summary(n, { stage, title: `Part ${n}`, parent: { id: parent.id, key: parent.key, title: parent.title } });
  const lanes = {
    todo: [summary(1, { stage: 'todo' }), asPart(12, 'todo')],
    in_progress: [asPart(11, 'in_progress')],
    done: [],
  } as Record<string, ReturnType<typeof summary>[]>;

  function laneStub(): Call[] {
    return stubApi({
      'GET /api/tickets': (c: Call) => {
        const q = params(c.path);
        if (q.hasParts === 'true') return page(q.stage === 'todo,in_progress' ? [p10, p20] : []);
        return page(lanes[q.stage] ?? []);
      },
      'GET /api/projects': [project],
      [`GET /api/projects/${project.id}/sessions`]: [],
      'PATCH /api/tickets/t11': (c: Call) => ticket(11, c.body as object),
      'PATCH /api/tickets/t1': (c: Call) => ticket(1, c.body as object),
    });
  }

  const lane = (key: string) => screen.findByRole('group', { name: new RegExp(`^${key} `) });

  it('heads a lane per parent, by rank, after the tickets that are not parts', async () => {
    laneStub();
    renderWithQuery(<Harness />);
    const seven = await lane('ALP-20');
    const five = await lane('ALP-10');
    // ALP-20 ranks first; a picked parent with nothing on the board still has its lane.
    expect(seven.compareDocumentPosition(five) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByText('No parts on the board yet.')).toBeInTheDocument();
    expect(within(five).getByRole('img', { name: /1 of 3 parts done/ })).toBeInTheDocument();
    expect(within(five).getByText('1/3')).toBeInTheDocument();
    // The parts sit in their parent's lane, in their columns; the others in the first lane.
    expect(within(column('ALP-10 · To do')).getByText('Part 12')).toBeInTheDocument();
    expect(within(column('ALP-10 · In progress')).getByText('Part 11')).toBeInTheDocument();
    expect(within(column('To do')).getByText('Ticket 1')).toBeInTheDocument();
    expect(within(column('To do')).queryByText('Part 12')).not.toBeInTheDocument();
    // A long first lane (Done) stops at half the screen and scrolls on its own, so the lanes below stay in reach.
    expect(column('Done')).toHaveClass('max-h-[50dvh]');
    expect(column('ALP-10 · Done')).not.toHaveClass('max-h-[50dvh]');
    // Parents are lane headers, never cards.
    expect(screen.queryByRole('listitem', { name: /ALP-10 Phase five/ })).not.toBeInTheDocument();
  });

  it('starts a lane parent’s next part from its header', async () => {
    const onStart = vi.fn();
    stubApi({
      'GET /api/tickets': (c: Call) => {
        const q = params(c.path);
        if (q.hasParts === 'true') return page(q.stage === 'todo,in_progress' ? [p10, p20] : []);
        return page(lanes[q.stage] ?? []);
      },
      'GET /api/projects': [project],
      [`GET /api/projects/${project.id}/sessions`]: [],
      'GET /api/tickets/t10': ticket(10, { partList: [asPart(13, 'done'), { ...asPart(12, 'todo') }] }),
    });
    renderWithQuery(<Harness onStart={onStart} />);
    const five = await lane('ALP-10');
    await userEvent.click(within(five).getByRole('button', { name: 'Start next part' }));
    await waitFor(() => expect(onStart).toHaveBeenCalledWith(expect.objectContaining({ id: 't12' })));
  });

  it('remembers a collapsed lane', async () => {
    laneStub();
    const { unmount } = renderWithQuery(<Harness />);
    const five = await lane('ALP-10');
    await userEvent.click(within(five).getByRole('button', { name: 'Collapse ALP-10' }));
    expect(screen.queryByRole('region', { name: 'ALP-10 · To do' })).not.toBeInTheDocument();
    expect(JSON.parse(localStorage.getItem(COLLAPSED_KEY)!)).toEqual(['t10']);
    unmount();
    renderWithQuery(<Harness />);
    expect(within(await lane('ALP-10')).getByRole('button', { name: 'Expand ALP-10' })).toBeInTheDocument();
    expect(screen.queryByRole('region', { name: 'ALP-10 · To do' })).not.toBeInTheDocument();
  });

  it('moves a card only within its own lane', async () => {
    const calls = laneStub();
    renderWithQuery(<Harness />);
    const part = await card(/ALP-11 Part 11/);
    // Dropped on the first lane's Done: ignored.
    let dt = transfer();
    fireEvent.dragStart(part, { dataTransfer: dt });
    fireEvent.drop(column('Done'), { dataTransfer: dt });
    // A first-lane card dropped in the parent's lane: ignored.
    const plain = await card(/ALP-1 Ticket 1/);
    dt = transfer();
    fireEvent.dragStart(plain, { dataTransfer: dt });
    fireEvent.drop(column('ALP-10 · Done'), { dataTransfer: dt });
    // Within its lane: moved, and that PATCH is the only one.
    dt = transfer();
    fireEvent.dragStart(part, { dataTransfer: dt });
    fireEvent.dragOver(column('ALP-10 · Done'), { dataTransfer: dt });
    fireEvent.drop(column('ALP-10 · Done'), { dataTransfer: dt });
    await waitFor(() => expect(calls.some((x) => x.method === 'PATCH')).toBe(true));
    expect(calls.filter((x) => x.method === 'PATCH')).toMatchObject([{ path: '/api/tickets/t11', body: { stage: 'done' } }]);
  });

  it('shows a large epic as a bar, and no PR in any lane header', async () => {
    const big = summary(30, {
      title: 'Big epic', stage: 'in_progress', rank: 'c',
      parts: progress([...Array(15).fill('done'), ...Array(5).fill('progress'), ...Array(50).fill('backlog')]),
    });
    // A part in review with an open PR: its card shows the PR, the lane header doesn't.
    const pr = { number: 77, url: 'https://example.com/pull/77', title: 'Part 31', state: 'open' as const, draft: false, baseBranch: 'main',
      headSha: 'abc', mergeable: 'mergeable' as const, behind: false, autoMerge: false, inMergeQueue: false, queuePosition: null,
      ci: null, queueCi: null, checkedAt: 0, error: null, local: false, mergeHeld: false };
    const part = summary(31, {
      stage: 'in_progress', title: 'Part 31', parent: { id: big.id, key: big.key, title: big.title },
      attempt: { id: 'a31', branch: 'b31', baseBranch: 'main', worktreeId: 'w31', state: 'active', createdAt: 0, endedAt: null, lastHead: null, workspaceId: null, ci: null, pr },
    });
    stubApi({
      'GET /api/tickets': (c: Call) => {
        const q = params(c.path);
        if (q.hasParts === 'true') return page(q.stage === 'todo,in_progress' ? [p10, big] : []);
        return page(q.stage === 'in_progress' ? [...lanes.in_progress, part] : lanes[q.stage] ?? []);
      },
      'GET /api/projects': [project],
      [`GET /api/projects/${project.id}/sessions`]: [],
    });
    renderWithQuery(<Harness />);
    const header = await lane('ALP-30');
    const img = within(header).getByRole('img', { name: /15 of 70 parts done, 5 in progress, 50 not started/ });
    expect(img.querySelector('[data-bar]')).not.toBeNull();
    expect(within(header).getByText('15/70')).toBeInTheDocument();
    // The small epic keeps its dots.
    expect(within(await lane('ALP-10')).getByRole('img').querySelector('[data-bar]')).toBeNull();
    expect(within(column('ALP-30 · In progress')).getByText(/#77/)).toBeInTheDocument();
    for (const h of [header, await lane('ALP-10')]) expect(within(h).queryByText(/#77/)).not.toBeInTheDocument();
  });

  it('heads the tickets that are not parts "No parent", and leaves that lane out when it is empty', async () => {
    laneStub();
    const { unmount } = renderWithQuery(<Harness />);
    await lane('ALP-10');
    const heading = screen.getByRole('heading', { name: 'No parent' });
    expect(heading.compareDocumentPosition(column('To do')) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    unmount();
    // Every card is a part: no "No parent" lane, no empty cells above the parents' lanes.
    stubApi({
      'GET /api/tickets': (c: Call) => {
        const q = params(c.path);
        if (q.hasParts === 'true') return page(q.stage === 'todo,in_progress' ? [p10] : []);
        return page(q.stage === 'todo' ? [asPart(12, 'todo')] : q.stage === 'in_progress' ? [asPart(11, 'in_progress')] : []);
      },
      'GET /api/projects': [project],
      [`GET /api/projects/${project.id}/sessions`]: [],
    });
    renderWithQuery(<Harness />);
    expect(await within(await lane('ALP-10')).findByText('1/3')).toBeInTheDocument();
    await within(column('ALP-10 · To do')).findByText('Part 12');
    expect(screen.queryByRole('heading', { name: 'No parent' })).not.toBeInTheDocument();
    expect(screen.queryByRole('region', { name: 'To do' })).not.toBeInTheDocument();
  });

  it('filters the cards with the backlog’s filters, without Stage, and shows only the lanes with matches', async () => {
    const calls = laneStub();
    renderWithQuery(<Harness />);
    await lane('ALP-20');
    expect(screen.queryByRole('button', { name: 'Stage filter' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Priority filter' })).toBeInTheDocument();
    await userEvent.type(screen.getByRole('searchbox', { name: 'Search tickets' }), 'part');
    await waitFor(() => {
      const cards = calls.filter((c) => c.path.startsWith('/api/tickets?')).map((c) => params(c.path)).filter((q) => q.hasParts === 'false');
      expect(cards.filter((q) => q.q === 'part').map((q) => q.stage).sort()).toEqual(['done', 'in_progress', 'todo']);
    });
    // ALP-20 has no matching parts on the board: its lane goes while the filter is set.
    await waitFor(() => expect(screen.queryByRole('group', { name: /^ALP-20 / })).not.toBeInTheDocument());
    expect(await lane('ALP-10')).toBeInTheDocument();
    // The filters stay across Backlog ↔ Board.
    await userEvent.click(screen.getByRole('radio', { name: 'Backlog' }));
    expect(screen.getByRole('searchbox', { name: 'Search tickets' })).toHaveValue('part');
  });

  it('shows parents as group headings in the one column on a phone', async () => {
    vi.stubGlobal('matchMedia', (q: string) => ({ matches: q.includes('max-width'), media: q, addEventListener: () => {}, removeEventListener: () => {} }));
    laneStub();
    renderWithQuery(<Harness />);
    const five = await lane('ALP-10');
    // One row: the count, no stage and no stepper.
    expect(within(five).getByText('1/3')).toBeInTheDocument();
    expect(within(five).queryByRole('img', { name: /parts done/ })).not.toBeInTheDocument();
    expect(within(five).queryByText('In progress')).not.toBeInTheDocument();
    expect(screen.getByRole('heading', { name: 'No parent' })).toBeInTheDocument();
    expect(within(column('ALP-10 · To do')).getByText('Part 12')).toBeInTheDocument();
    expect(screen.queryByText('Part 11')).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: /^In progress/ }));
    expect(await within(column('ALP-10 · In progress')).findByText('Part 11')).toBeInTheDocument();
    // The Board's filters: search, and the sheet without Stage, grouping or sorting.
    expect(screen.getByRole('button', { name: 'Search tickets' })).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Filters' }));
    const sheet = await screen.findByRole('dialog', { name: 'Filters' });
    expect(within(sheet).getByText('Priority')).toBeInTheDocument();
    expect(within(sheet).queryByText('Stage')).not.toBeInTheDocument();
    expect(within(sheet).queryByRole('button', { name: /Sort by/ })).not.toBeInTheDocument();
  });
});
