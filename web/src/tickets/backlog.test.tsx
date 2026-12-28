import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { toast } from '@ui';
import { holdTiming } from '../inbox/held';
import { renderWithQuery, stubApi, type Call } from '../test-utils';
import { OpenTicketContext } from './actions';
import { event, page, params, project, STAGE_ACTIONS, stageTicket, summary, ticket } from './fixtures';
import { TicketsList } from './TicketsList';
import { TicketsView } from './TicketsView';
import { useBacklog } from './useBacklog';

// jsdom has no layout: give elements a viewport so the virtualised list renders its first screen of rows.
const sizes = [['clientWidth', 900], ['clientHeight', 600], ['offsetWidth', 900], ['offsetHeight', 600]] as const;
let observed: ((entries: { isIntersecting: boolean }[]) => void)[] = [];
beforeEach(() => {
  for (const [prop, value] of sizes) vi.spyOn(HTMLElement.prototype, prop, 'get').mockImplementation(() => value);
  localStorage.clear();
  observed = [];
  vi.stubGlobal('IntersectionObserver', class {
    constructor(cb: (entries: { isIntersecting: boolean }[]) => void) { observed.push(cb); }
    observe() {}
    unobserve() {}
    disconnect() {}
  });
});
afterEach(() => vi.unstubAllGlobals());

const rows = [summary(1, { stage: 'ready', priority: 'high', labels: ['ui'] }), summary(2), summary(3, { blockedBy: 1 })];

function Harness({ onNewTicket = () => {}, onOpen = () => {} }: { onNewTicket?: (p: string | null, title?: string) => void; onOpen?: (t: { id: string }) => void }) {
  const backlog = useBacklog();
  return (
    <OpenTicketContext.Provider value={onOpen}>
      <TicketsList backlog={backlog} projects={[project]} />
      <TicketsView backlog={backlog} projects={[project]} onNewTicket={onNewTicket} />
    </OpenTicketContext.Provider>
  );
}

function stub(extra: Parameters<typeof stubApi>[0] = {}, list: (c: Call) => unknown = () => page(rows, null, 3)): Call[] {
  return stubApi({
    'GET /api/tickets': (c: Call) => (params(c.path).limit === '1' ? page([], null, 7) : list(c)),
    [`GET /api/projects/${project.id}/labels`]: ['backend', 'ui'],
    'GET /api/tickets/t1': ticket(1, { stage: 'ready', priority: 'high', labels: ['ui'], areas: ['web/ui'], description: '**Bold** text' }),
    [`GET /api/projects/${project.id}/areas`]: { areas: [{ name: 'web/ui', paths: ['web/ui/**'], exclusive: false }], error: null },
    'GET /api/tickets/t1/events': { items: [event('e1')], nextCursor: null },
    ...extra,
  });
}

const listCalls = (calls: Call[]) => calls.filter((c) => c.method === 'GET' && c.path.startsWith('/api/tickets?') && params(c.path).limit !== '1');
const lastList = (calls: Call[]) => params(listCalls(calls).at(-1)!.path);
const pickProject = async () => {
  await userEvent.click(await screen.findByRole('row', { name: /Alpha/ }));
};

describe('backlog', () => {
  it('lists open tickets of every project by default, with key, stage, priority, labels and blocked', async () => {
    const calls = stub();
    renderWithQuery(<Harness />);
    const grid = await screen.findByRole('grid', { name: 'Tickets' });
    const first = await within(grid).findByRole('row', { name: /ALP-1 Ticket 1/ });
    expect(first).toHaveTextContent('Ready');
    expect(first).toHaveTextContent('High');
    expect(first).toHaveTextContent('ui');
    expect(within(grid).getByRole('row', { name: /ALP-3/ })).toHaveTextContent('Blocked');
    expect(lastList(calls)).toEqual({ limit: '100', stage: 'draft,ready' });
    expect(screen.getByText(/All projects · 3 tickets/)).toBeInTheDocument();
    // The list column: projects with their open-ticket count.
    expect((await screen.findAllByText('open')).map((n) => n.parentElement!.textContent)).toContain('7 open');
  });

  it('keeps a row title readable when a side panel narrows the list: chips hide by the list width and clip first', async () => {
    const parent = { id: 't9', key: 'ALP-9', title: 'Parent' };
    stub({}, () => page([summary(1, { title: 'Password reset by email', parent, blockedBy: 1, overlap: 'overlap', overlapWith: ['ALP-2'], labels: ['auth', 'ui'] })], null, 1));
    renderWithQuery(<Harness />);
    const row = await within(await screen.findByRole('grid', { name: 'Tickets' })).findByRole('row', { name: /ALP-1/ });
    const title = within(row).getByText('Password reset by email');
    // A floor the chips can't take, measured against the list (a container), not the window.
    expect(title.className).toContain('min-w-[min(12rem,40cqi)]');
    expect(title.parentElement!.className).toContain('@container');
    // The chips shrink and clip before the title gives way; labels drop first, then the parent chip.
    expect(title.nextElementSibling!.className).toMatch(/min-w-0.*overflow-hidden/);
    expect(within(row).getByText('Blocked').closest('span.flex')!.className).toContain('*:shrink');
    expect(within(row).getByText('auth').closest('span.hidden')!.className).toContain('@min-[44rem]:flex');
    expect(within(row).getByText('ALP-9 ›').closest('span.hidden')!.className).toContain('@min-[40rem]:flex');
    expect(row.className).not.toMatch(/\blg:flex/);
  });

  it('scopes to a project, and filters by stage, Show closed and search', async () => {
    const calls = stub();
    renderWithQuery(<Harness />);
    await pickProject();
    await waitFor(() => expect(lastList(calls).project).toBe(project.id));
    // The default stages are ticked, and ticking another adds it to them.
    const chip = screen.getByRole('button', { name: 'Stage filter' });
    expect(chip).toHaveTextContent('Stage: Draft, Ready');
    await userEvent.click(chip);
    expect(await screen.findByRole('checkbox', { name: 'Draft' })).toBeChecked();
    expect(screen.getByRole('checkbox', { name: 'Ready' })).toBeChecked();
    await userEvent.click(screen.getByRole('checkbox', { name: 'In progress' }));
    await waitFor(() => expect(lastList(calls).stage).toBe('draft,ready,in_progress'));
    expect(chip).toHaveTextContent('Stage: 3 stages');
    await userEvent.click(screen.getByRole('button', { name: 'All open' }));
    await waitFor(() => expect(lastList(calls).stage).toBe('draft,ready,todo,in_progress'));
    await userEvent.click(screen.getByRole('button', { name: 'Show closed' }));
    await waitFor(() => expect(lastList(calls).stage).toBeUndefined());
    expect(chip).toHaveTextContent('Stage: All');
    await userEvent.click(screen.getByRole('button', { name: 'Backlog (Draft, Ready)' }));
    await waitFor(() => expect(lastList(calls).stage).toBe('draft,ready'));
    await userEvent.keyboard('{Escape}');
    await userEvent.type(screen.getByRole('searchbox', { name: 'Search tickets' }), 'login');
    await waitFor(() => expect(lastList(calls).q).toBe('login'));
  });

  it('loads the next page near the end of the list', async () => {
    const calls = stub({}, (c) => (params(c.path).cursor === 'c2' ? page([summary(4)], null, 4) : page(rows, 'c2', 4)));
    renderWithQuery(<Harness />);
    await screen.findByRole('row', { name: /ALP-1 / });
    act(() => observed.forEach((cb) => cb([{ isIntersecting: true }])));
    expect(await screen.findByRole('row', { name: /ALP-4 / })).toBeInTheDocument();
    expect(listCalls(calls).some((c) => params(c.path).cursor === 'c2')).toBe(true);
  });

  it('shows the empty states: no tickets, and nothing matching the filters', async () => {
    stub({}, () => page([]));
    renderWithQuery(<Harness />);
    expect(await screen.findByText('No Draft or Ready tickets.')).toBeInTheDocument();
    await userEvent.type(screen.getByRole('searchbox', { name: 'Search tickets' }), 'zzz');
    expect(await screen.findByText('No tickets match these filters.')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Clear filters' }));
    expect(await screen.findByText('No Draft or Ready tickets.')).toBeInTheDocument();
  });

  it('switches to the board', async () => {
    stub();
    renderWithQuery(<Harness />);
    await userEvent.click(screen.getByRole('radio', { name: 'Board' }));
    for (const name of ['To do', 'In progress', 'Done']) expect(await screen.findByRole('region', { name })).toBeInTheDocument();
    expect(screen.queryByRole('grid', { name: 'Tickets' })).not.toBeInTheDocument();
  });

  it('quick-adds a Draft above the first row with Enter; Shift+Enter opens the full form with the title', async () => {
    const onNewTicket = vi.fn();
    const calls = stub({ [`POST /api/projects/${project.id}/tickets`]: ticket(9) });
    renderWithQuery(<Harness onNewTicket={onNewTicket} />);
    // Quick add needs a project.
    expect(screen.queryByRole('textbox', { name: 'New ticket title' })).not.toBeInTheDocument();
    await pickProject();
    const input = await screen.findByRole('textbox', { name: 'New ticket title' });
    await userEvent.type(input, 'Write docs{Enter}');
    await waitFor(() => expect(calls.find((c) => c.method === 'POST')?.body).toEqual({ title: 'Write docs', before: 't1' }));
    await waitFor(() => expect(input).toHaveValue(''));
    await userEvent.type(input, 'Bigger one{Shift>}{Enter}{/Shift}');
    expect(onNewTicket).toHaveBeenCalledWith(project.id, 'Bigger one');
  });

  it('acts on selected rows from the bulk bar: Move to Ready, priority, label, delete', async () => {
    const calls = stub({ 'POST /api/tickets/bulk': { count: 2 } });
    renderWithQuery(<Harness />);
    const grid = await screen.findByRole('grid', { name: 'Tickets' });
    await userEvent.click(within(within(grid).getByRole('row', { name: /ALP-1 / })).getByRole('checkbox'));
    await userEvent.click(within(within(grid).getByRole('row', { name: /ALP-2 / })).getByRole('checkbox'));
    const bar = screen.getByRole('toolbar', { name: 'Bulk actions' });
    expect(bar).toHaveTextContent('2 tickets selected');
    expect(screen.queryByRole('search')).not.toBeInTheDocument();
    const bulk = () => calls.filter((c) => c.path === '/api/tickets/bulk').map((c) => c.body);

    await userEvent.click(within(bar).getByRole('button', { name: 'Move to Ready' }));
    await waitFor(() => expect(bulk().at(-1)).toEqual({ ids: ['t1', 't2'], action: 'stage', value: 'ready' }));

    await userEvent.click(within(bar).getByRole('button', { name: /Priority/ }));
    await userEvent.click(await screen.findByRole('menuitem', { name: 'Urgent' }));
    await waitFor(() => expect(bulk().at(-1)).toEqual({ ids: ['t1', 't2'], action: 'priority', value: 'urgent' }));

    await userEvent.click(within(bar).getByRole('button', { name: /Label/ }));
    // Every project: the labels on the loaded rows (one project's view also offers the project's labels).
    await userEvent.click((await screen.findAllByRole('menuitem', { name: 'ui' }))[0]);
    await waitFor(() => expect(bulk().at(-1)).toEqual({ ids: ['t1', 't2'], action: 'addLabel', value: 'ui' }));

    await userEvent.click(within(bar).getByRole('button', { name: 'Move to top' }));
    await waitFor(() => expect(bulk().at(-1)).toEqual({ ids: ['t1', 't2'], action: 'top' }));

    await userEvent.click(within(bar).getByRole('button', { name: 'Delete…' }));
    const dialog = await screen.findByRole('alertdialog', { name: 'Delete 2 tickets?' });
    await userEvent.click(within(dialog).getByRole('button', { name: 'Delete tickets' }));
    await waitFor(() => expect(bulk().at(-1)).toEqual({ ids: ['t1', 't2'], action: 'delete' }));
    await waitFor(() => expect(screen.queryByRole('toolbar', { name: 'Bulk actions' })).not.toBeInTheDocument());
  });

  it('disables the bulk bar while a bulk action runs', async () => {
    let finish!: (v: unknown) => void;
    const calls = stub({ 'POST /api/tickets/bulk': () => new Promise((r) => { finish = r; }) });
    renderWithQuery(<Harness />);
    const grid = await screen.findByRole('grid', { name: 'Tickets' });
    await userEvent.click(within(within(grid).getByRole('row', { name: /ALP-1 / })).getByRole('checkbox'));
    const bar = screen.getByRole('toolbar', { name: 'Bulk actions' });
    await userEvent.click(within(bar).getByRole('button', { name: 'Move to Ready' }));
    await waitFor(() => expect(within(bar).getByRole('button', { name: 'Move to Ready' })).toBeDisabled());
    expect(within(bar).getByRole('button', { name: 'Move to top' })).toBeDisabled();
    expect(within(bar).getByRole('button', { name: 'Delete…' })).toBeDisabled();
    await userEvent.click(within(bar).getByRole('button', { name: /Priority/ }));
    expect(await screen.findByRole('menuitem', { name: 'Urgent' })).toHaveAttribute('aria-disabled', 'true');
    await userEvent.keyboard('{Escape}');
    act(() => finish({ count: 1 }));
    await waitFor(() => expect(within(bar).getByRole('button', { name: 'Move to Ready' })).toBeEnabled());
    expect(calls.filter((c) => c.path === '/api/tickets/bulk')).toHaveLength(1);
  });

  it('drops tickets a bulk action moves out of the list from the selection, so a row click opens it again', async () => {
    let listed = rows;
    const calls = stub({ 'POST /api/tickets/bulk': (c: Call) => {
      const { ids } = c.body as { ids: string[] };
      listed = rows.filter((t) => !ids.includes(t.id));
      return { count: ids.length };
    }, 'GET /api/tickets/t3': ticket(3), 'GET /api/tickets/t3/events': { items: [], nextCursor: null } }, () => page(listed, null, listed.length));
    renderWithQuery(<Harness />);
    const grid = await screen.findByRole('grid', { name: 'Tickets' });
    await userEvent.click(within(within(grid).getByRole('row', { name: /ALP-1 / })).getByRole('checkbox'));
    await userEvent.click(within(within(grid).getByRole('row', { name: /ALP-2 / })).getByRole('checkbox'));
    await userEvent.click(within(screen.getByRole('toolbar', { name: 'Bulk actions' })).getByRole('button', { name: 'Move to To do' }));
    await waitFor(() => expect(calls.some((c) => c.path === '/api/tickets/bulk')).toBe(true));
    await waitFor(() => expect(within(grid).queryByRole('row', { name: /ALP-1 / })).not.toBeInTheDocument());
    expect(screen.queryByRole('toolbar', { name: 'Bulk actions' })).not.toBeInTheDocument();

    await userEvent.click(within(grid).getByRole('row', { name: /ALP-3 / }));
    expect(screen.queryByRole('toolbar', { name: 'Bulk actions' })).not.toBeInTheDocument();
    expect(await screen.findByRole('dialog', { name: /ALP-3/ })).toBeInTheDocument();
  });

  it('keeps tickets a bulk action leaves in the list selected, and Escape clears them', async () => {
    stub({ 'POST /api/tickets/bulk': { count: 2 } });
    renderWithQuery(<Harness />);
    const grid = await screen.findByRole('grid', { name: 'Tickets' });
    await userEvent.click(within(within(grid).getByRole('row', { name: /ALP-1 / })).getByRole('checkbox'));
    await userEvent.click(within(within(grid).getByRole('row', { name: /ALP-2 / })).getByRole('checkbox'));
    const bar = screen.getByRole('toolbar', { name: 'Bulk actions' });
    await userEvent.click(within(bar).getByRole('button', { name: 'Move to top' }));
    await waitFor(() => expect(within(bar).getByRole('button', { name: 'Move to top' })).toBeEnabled());
    expect(bar).toHaveTextContent('2 tickets selected');

    // Escape from outside the list and the bar.
    act(() => (document.activeElement as HTMLElement | null)?.blur());
    await userEvent.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('toolbar', { name: 'Bulk actions' })).not.toBeInTheDocument());
    expect(within(within(grid).getByRole('row', { name: /ALP-1 / })).getByRole('checkbox')).not.toBeChecked();
  });

  it('ranks with Alt+Up/Down in one project sorted by rank, and not otherwise', async () => {
    const calls = stub({ 'POST /api/tickets/t2/rank': ticket(2) });
    renderWithQuery(<Harness />);
    const grid = await screen.findByRole('grid', { name: 'Tickets' });
    // Every project: ranks are per project, so no handle.
    expect(within(grid).getByRole('row', { name: /ALP-1 / }).querySelector('[data-drag-handle]')).toBeNull();
    await pickProject();
    // A new list (React Aria can't add drag and drop in place).
    const ranked = () => screen.getByRole('grid', { name: 'Tickets' });
    await waitFor(() => expect(within(ranked()).getByRole('row', { name: /ALP-1 / }).querySelector('[data-drag-handle]')).not.toBeNull());
    act(() => within(ranked()).getByRole('row', { name: /ALP-2 / }).focus());
    await userEvent.keyboard('{Alt>}{ArrowUp}{/Alt}');
    await waitFor(() => expect(calls.find((c) => c.path === '/api/tickets/t2/rank')?.body).toEqual({ before: 't1' }));
  });

  it('opens a row in the peek sheet with its details and areas, and Open opens its tab', async () => {
    const onOpen = vi.fn();
    stub();
    renderWithQuery(<Harness onOpen={onOpen} />);
    const grid = await screen.findByRole('grid', { name: 'Tickets' });
    await userEvent.click(within(grid).getByRole('row', { name: /ALP-1 / }));
    const sheet = await screen.findByRole('dialog', { name: 'ALP-1 · Ticket 1' });
    expect(within(sheet).getByText('Bold')).toBeInTheDocument();
    expect(within(sheet).getByRole('button', { name: /Stage/ })).toHaveTextContent('Ready');
    expect(within(within(sheet).getByRole('group', { name: 'Areas' })).getByText('web/ui')).toBeInTheDocument();
    expect(await within(sheet).findByText('Created')).toBeInTheDocument();
    await userEvent.click(within(sheet).getByRole('button', { name: 'Open in workspace' }));
    expect(onOpen).toHaveBeenCalledWith(expect.objectContaining({ id: 't1', projectId: project.id }));
  });

  // The same stage → actions table as the phone's bottom bar: the last action is the filled button, and Open in
  // workspace is always there.
  const LABEL = { refine: 'Refine', start: 'Start', open: 'Open in workspace', accept: 'Accept…' } as const;
  const footer = (sheet: HTMLElement) => within(sheet).getAllByRole('button')
    .filter((b) => Object.values(LABEL).includes(b.textContent as never))
    .map((b) => `${b.textContent}${b.getAttribute('data-variant') === 'default' ? ' (primary)' : ''}`);

  it.each(STAGE_ACTIONS)('gives the peek of a %s ticket the stage’s actions %j', async (stage, want) => {
    stub({ 'GET /api/tickets/t1': stageTicket(stage) });
    renderWithQuery(<Harness />);
    await userEvent.click(within(await screen.findByRole('grid', { name: 'Tickets' })).getByRole('row', { name: /ALP-1 / }));
    const sheet = await screen.findByRole('dialog', { name: 'ALP-1 · Ticket 1' });
    const primary = want.at(-1);
    const rest = want.filter((a) => a !== 'open' && a !== primary);
    expect(footer(sheet)).toEqual([
      `Open in workspace${primary === 'open' ? ' (primary)' : ''}`,
      ...rest.map((a) => LABEL[a]),
      ...(primary && primary !== 'open' ? [`${LABEL[primary]} (primary)`] : []),
    ]);
  });

  it('offers Accept… in the peek while the ticket’s Accept gate waits, asking first', async () => {
    const calls = stub({
      'GET /api/tickets/t1': stageTicket('in_progress'),
      'GET /api/inbox': {
        total: 1,
        items: [{
          id: 'g1', kind: 'gate', group: 'accept', status: 'open', projectId: project.id, ticketId: 't1', ticketKey: 'ALP-1', ticketTitle: 'Ticket 1',
          attemptId: 'a1', sessionId: null, runId: 'r1', stepId: null, personaId: null, personaName: null, changeRequest: null, title: 'Accept ALP-1?', body: {},
          choices: [{ id: 'reject', title: 'reject', primary: false }, { id: 'merge', title: 'merge', primary: true }], resolution: null, createdAt: 1, resolvedAt: null,
        }],
      },
    });
    renderWithQuery(<Harness />);
    await userEvent.click(within(await screen.findByRole('grid', { name: 'Tickets' })).getByRole('row', { name: /ALP-1 / }));
    const sheet = await screen.findByRole('dialog', { name: 'ALP-1 · Ticket 1' });
    await waitFor(() => expect(footer(sheet)).toEqual(['Open in workspace', 'Accept… (primary)']));
    await userEvent.click(within(sheet).getByRole('button', { name: 'Accept…' }));
    expect(await screen.findByRole('dialog', { name: 'Merge ALP-1?' })).toBeInTheDocument();
    expect(calls.some((c) => c.method === 'POST' && c.path.startsWith('/api/inbox'))).toBe(false);
  });

  it('keeps focus in the peek once Accept… goes with the answer', async () => {
    // Held for Undo through the test: the stub would list the gate again once the answer went out.
    holdTiming.undoMs = 60_000;
    stub({
      'GET /api/tickets/t1': stageTicket('in_progress'),
      'GET /api/inbox': {
        total: 1,
        items: [{
          id: 'g1', kind: 'gate', group: 'accept', status: 'open', projectId: project.id, ticketId: 't1', ticketKey: 'ALP-1', ticketTitle: 'Ticket 1',
          attemptId: 'a1', sessionId: null, runId: 'r1', stepId: null, personaId: null, personaName: null, changeRequest: null, title: 'Accept ALP-1?', body: {},
          choices: [{ id: 'reject', title: 'reject', primary: false }, { id: 'merge', title: 'merge', primary: true }], resolution: null, createdAt: 1, resolvedAt: null,
        }],
      },
    });
    renderWithQuery(<Harness />);
    await userEvent.click(within(await screen.findByRole('grid', { name: 'Tickets' })).getByRole('row', { name: /ALP-1 / }));
    const sheet = await screen.findByRole('dialog', { name: 'ALP-1 · Ticket 1' });
    await userEvent.click(await within(sheet).findByRole('button', { name: 'Accept…' }));
    const confirm = await screen.findByRole('dialog', { name: 'Merge ALP-1?' });
    await userEvent.click(within(confirm).getByRole('button', { name: 'Merge' }));
    await waitFor(() => expect(within(sheet).queryByRole('button', { name: 'Accept…' })).toBeNull());
    await waitFor(() => expect(within(sheet).getByRole('button', { name: 'Open in workspace' })).toHaveFocus());
    // Its Undo toast stays up: the next test finds only its own.
    act(() => { toast.dismiss(); });
  });

  it('shows the ticket’s own attachments in the peek', async () => {
    stub({
      'GET /api/tickets/t1/attachments': [{
        id: 'a1', ticketId: 't1', name: 'workspaces.png', mediaType: 'image/png', size: 2048, actor: 'agent', agent: null,
        eventId: null, createdAt: 1,
      }],
    });
    renderWithQuery(<Harness />);
    const grid = await screen.findByRole('grid', { name: 'Tickets' });
    await userEvent.click(within(grid).getByRole('row', { name: /ALP-1 / }));
    const sheet = await screen.findByRole('dialog', { name: 'ALP-1 · Ticket 1' });
    expect(within(sheet).getByRole('heading', { name: 'Attachments' })).toBeInTheDocument();
    expect(await within(sheet).findByRole('img', { name: 'workspaces.png' })).toHaveAttribute('src', '/api/tickets/t1/attachments/a1');
  });

  it('keeps the filter row left of the peek, its chips after Stage folded into Filters, usable without closing it', async () => {
    const calls = stub();
    renderWithQuery(<Harness />);
    const grid = await screen.findByRole('grid', { name: 'Tickets' });
    const bar = screen.getByRole('search');
    expect(bar.parentElement!.className).not.toContain('pr-[min(32rem,90vw)]');
    await userEvent.click(within(grid).getByRole('row', { name: /ALP-1 / }));
    await screen.findByRole('dialog', { name: 'ALP-1 · Ticket 1' });
    expect(bar.parentElement!.className).toContain('pr-[min(32rem,90vw)]');
    // Under 60rem (CSS) the chips after Stage give way to Filters, whose popover holds them but not the stages.
    expect(within(bar).getByRole('button', { name: 'Filters' }).parentElement!.className).toContain('@min-[60rem]:hidden');
    expect(within(bar).getByRole('button', { name: 'Priority filter' }).closest('span')!.className).toMatch(/^hidden .*@min-\[60rem\]:flex/);
    await userEvent.click(within(bar).getByRole('button', { name: 'Filters' }));
    const panel = await screen.findByRole('dialog', { name: 'Filters' });
    expect(within(panel).queryByRole('group', { name: 'Stage' })).not.toBeInTheDocument();
    await userEvent.click(within(panel).getByRole('checkbox', { name: 'High' }));
    await waitFor(() => expect(lastList(calls).priority).toBe('high'));
    await userEvent.keyboard('{Escape}');
    expect(await within(bar).findByRole('button', { name: 'Filters (1)' })).toHaveTextContent('Filters · 1');
    expect(screen.getByRole('dialog', { name: 'ALP-1 · Ticket 1' })).toBeInTheDocument();
  });

  it('keeps the peek open while its menus are used', async () => {
    const calls = stub({ 'PATCH /api/tickets/t1': ticket(1, { stage: 'todo' }) });
    renderWithQuery(<Harness />);
    const grid = await screen.findByRole('grid', { name: 'Tickets' });
    await userEvent.click(within(grid).getByRole('row', { name: /ALP-1 / }));
    const sheet = await screen.findByRole('dialog', { name: 'ALP-1 · Ticket 1' });
    await userEvent.click(within(sheet).getByRole('button', { name: 'Ticket actions' }));
    await userEvent.click(await screen.findByRole('menuitem', { name: 'Move to' }));
    await userEvent.click(await screen.findByRole('menuitem', { name: 'To do' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ stage: 'todo' }));
    expect(screen.getByRole('dialog', { name: 'ALP-1 · Ticket 1' })).toBeInTheDocument();
    await userEvent.click(within(sheet).getByRole('button', { name: 'Close' }));
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'ALP-1 · Ticket 1' })).not.toBeInTheDocument());
  });

  it('shows another row in the peek when it is clicked, and closes on a click elsewhere on the page', async () => {
    stub({ 'GET /api/tickets/t2': ticket(2), 'GET /api/tickets/t2/events': { items: [], nextCursor: null } });
    renderWithQuery(<Harness />);
    const grid = await screen.findByRole('grid', { name: 'Tickets' });
    await userEvent.click(within(grid).getByRole('row', { name: /ALP-1 / }));
    await screen.findByRole('dialog', { name: 'ALP-1 · Ticket 1' });
    await userEvent.click(within(grid).getByRole('row', { name: /ALP-2 / }));
    expect(await screen.findByRole('dialog', { name: 'ALP-2 · Ticket 2' })).toBeInTheDocument();
    await userEvent.click(grid);
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
  });

  it('asks before a click elsewhere closes the peek over an unsaved description edit', async () => {
    stub();
    renderWithQuery(<Harness />);
    const grid = await screen.findByRole('grid', { name: 'Tickets' });
    await userEvent.click(within(grid).getByRole('row', { name: /ALP-1 / }));
    const sheet = await screen.findByRole('dialog', { name: 'ALP-1 · Ticket 1' });
    await userEvent.click(within(within(sheet).getByRole('region', { name: 'Description' })).getByRole('button', { name: 'Edit' }));
    await userEvent.type(within(sheet).getByRole('textbox', { name: 'Description' }), ' more');
    await userEvent.click(grid);
    const ask = await screen.findByRole('alertdialog');
    await userEvent.click(within(ask).getByRole('button', { name: 'Keep editing' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument());
    expect(within(sheet).getByRole('textbox', { name: 'Description' })).toHaveValue('**Bold** text more');
    await userEvent.click(grid);
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Discard' }));
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'ALP-1 · Ticket 1' })).not.toBeInTheDocument());
  });

  it('asks before another row replaces the peek over an unsaved description edit', async () => {
    stub({ 'GET /api/tickets/t2': ticket(2), 'GET /api/tickets/t2/events': { items: [], nextCursor: null } });
    renderWithQuery(<Harness />);
    const grid = await screen.findByRole('grid', { name: 'Tickets' });
    await userEvent.click(within(grid).getByRole('row', { name: /ALP-1 / }));
    const sheet = await screen.findByRole('dialog', { name: 'ALP-1 · Ticket 1' });
    await userEvent.click(within(within(sheet).getByRole('region', { name: 'Description' })).getByRole('button', { name: 'Edit' }));
    await userEvent.type(within(sheet).getByRole('textbox', { name: 'Description' }), ' more');
    // The same row keeps the edit without asking.
    await userEvent.click(within(grid).getByRole('row', { name: /ALP-1 / }));
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument();
    await userEvent.click(within(grid).getByRole('row', { name: /ALP-2 / }));
    const ask = await screen.findByRole('alertdialog');
    await userEvent.click(within(ask).getByRole('button', { name: 'Keep editing' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument());
    expect(screen.getByRole('dialog', { name: 'ALP-1 · Ticket 1' })).toBeInTheDocument();
    expect(within(sheet).getByRole('textbox', { name: 'Description' })).toHaveValue('**Bold** text more');
    await userEvent.click(within(grid).getByRole('row', { name: /ALP-2 / }));
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Discard' }));
    expect(await screen.findByRole('dialog', { name: 'ALP-2 · Ticket 2' })).toBeInTheDocument();
  });

  it('opens a row menu on right-click with Open, Move to, Priority and Delete', async () => {
    const onOpen = vi.fn();
    stub();
    renderWithQuery(<Harness onOpen={onOpen} />);
    const grid = await screen.findByRole('grid', { name: 'Tickets' });
    const row = within(grid).getByRole('row', { name: /ALP-2 / });
    await userEvent.pointer({ keys: '[MouseRight]', target: row });
    const menu = await screen.findByRole('menu', { name: 'Ticket ALP-2' });
    for (const name of ['Open', 'Move to', 'Priority', 'Delete…']) expect(within(menu).getByRole('menuitem', { name })).toBeInTheDocument();
    await userEvent.click(within(menu).getByRole('menuitem', { name: 'Open' }));
    expect(onOpen).toHaveBeenCalledWith(expect.objectContaining({ id: 't2' }));
  });

  describe('on a phone', () => {
    beforeEach(() => {
      vi.stubGlobal('matchMedia', (q: string) => ({ matches: q.includes('max-width'), media: q, addEventListener: () => {}, removeEventListener: () => {} }));
    });

    it('selects nothing until Select in a row menu; then taps select, the bar docks at the bottom and moves them', async () => {
      const calls = stub({ 'POST /api/tickets/bulk': { count: 2 } });
      renderWithQuery(<Harness />);
      const grid = await screen.findByRole('grid', { name: 'Tickets' });
      const row = (n: number) => within(grid).getByRole('row', { name: new RegExp(`ALP-${n} `) });
      expect(within(row(1)).queryByRole('checkbox')).not.toBeInTheDocument();
      expect(screen.getByRole('button', { name: 'New ticket' })).toBeInTheDocument();

      await userEvent.pointer({ keys: '[MouseRight]', target: row(1) });
      await userEvent.click(within(await screen.findByRole('menu', { name: 'Ticket ALP-1' })).getByRole('menuitem', { name: 'Select' }));
      const bar = await screen.findByRole('toolbar', { name: 'Bulk actions' });
      expect(bar).toHaveTextContent('1 selected');
      // Docked below the list, in place of ＋.
      expect(grid.compareDocumentPosition(bar) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(screen.queryByRole('button', { name: 'New ticket' })).not.toBeInTheDocument();
      // In bulk mode a tap toggles the row instead of opening it.
      await userEvent.click(row(2));
      expect(bar).toHaveTextContent('2 selected');
      expect(screen.queryByRole('region', { name: /ALP-2 · Ticket 2/ })).not.toBeInTheDocument();

      await userEvent.click(within(bar).getByRole('button', { name: /Move/ }));
      await userEvent.click(await screen.findByRole('menuitem', { name: 'Move to To do' }));
      await waitFor(() => expect(calls.find((c) => c.path === '/api/tickets/bulk')?.body).toEqual({ ids: ['t1', 't2'], action: 'stage', value: 'todo' }));
      // Labels and Delete are under ⋯.
      await userEvent.click(within(bar).getByRole('button', { name: 'More bulk actions' }));
      const more = await screen.findByRole('menu', { name: 'More bulk actions' });
      expect(within(more).getByRole('menuitem', { name: 'Label' })).toBeInTheDocument();
      expect(within(more).getByRole('menuitem', { name: 'Delete…' })).toBeInTheDocument();
      await userEvent.keyboard('{Escape}');

      // Clear ends bulk mode: no checkboxes, ＋ is back.
      await userEvent.click(within(bar).getByRole('button', { name: 'Clear' }));
      await waitFor(() => expect(screen.queryByRole('toolbar', { name: 'Bulk actions' })).not.toBeInTheDocument());
      expect(within(row(1)).queryByRole('checkbox')).not.toBeInTheDocument();
      expect(screen.getByRole('button', { name: 'New ticket' })).toBeInTheDocument();
    });

    it('ends bulk mode when the last selected row is tapped again', async () => {
      stub();
      renderWithQuery(<Harness />);
      const grid = await screen.findByRole('grid', { name: 'Tickets' });
      const row = within(grid).getByRole('row', { name: /ALP-1 / });
      await userEvent.pointer({ keys: '[MouseRight]', target: row });
      await userEvent.click(await screen.findByRole('menuitem', { name: 'Select' }));
      await userEvent.click(row);
      await waitFor(() => expect(screen.queryByRole('toolbar', { name: 'Bulk actions' })).not.toBeInTheDocument());
      expect(within(row).queryByRole('checkbox')).not.toBeInTheDocument();
    });

    it('searches behind ⌕, filters in a bottom sheet with a count, saves the filter, and ＋ opens New ticket', async () => {
      const onNewTicket = vi.fn();
      const calls = stub();
      renderWithQuery(<Harness onNewTicket={onNewTicket} />);
      await screen.findByRole('grid', { name: 'Tickets' });
      expect(screen.queryByRole('searchbox')).not.toBeInTheDocument();
      await userEvent.click(screen.getByRole('button', { name: 'Search tickets' }));
      await userEvent.type(screen.getByRole('searchbox', { name: 'Search tickets' }), 'cache');
      await waitFor(() => expect(lastList(calls).q).toBe('cache'));

      // A line under the toggle says what the backlog shows, and opens the filters.
      expect(screen.getByRole('button', { name: 'Showing Draft, Ready · 3 tickets. Edit filters' })).toBeInTheDocument();
      await userEvent.click(screen.getByRole('button', { name: /^Showing .* Edit filters$/ }));
      const sheet = await screen.findByRole('dialog', { name: 'Filters' });
      expect(within(sheet).getByRole('checkbox', { name: 'Draft' })).toBeChecked();
      await userEvent.click(within(sheet).getByRole('checkbox', { name: 'High' }));
      await userEvent.click(within(sheet).getByRole('checkbox', { name: 'Draft' }));
      await waitFor(() => expect(lastList(calls)).toMatchObject({ priority: 'high', stage: 'ready' }));
      await userEvent.click(within(sheet).getByRole('button', { name: 'Save filter…' }));
      const save = await screen.findByRole('dialog', { name: 'Save filter' });
      await userEvent.type(within(save).getByRole('textbox', { name: 'Name' }), 'Hot');
      await userEvent.click(within(save).getByRole('button', { name: 'Save' }));
      expect(await screen.findByRole('row', { name: /Hot/ })).toBeInTheDocument();
      expect(await screen.findByRole('button', { name: 'Filters (2)' })).toBeInTheDocument();

      await userEvent.click(screen.getByRole('button', { name: 'New ticket' }));
      expect(onNewTicket).toHaveBeenCalledWith(null);
    });
  });

  it('saves the filter on screen by name and applies it again', async () => {
    const calls = stub();
    renderWithQuery(<Harness />);
    await pickProject();
    // Save and Clear show once the filters differ from the default.
    expect(screen.queryByRole('button', { name: 'Save…' })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Stage filter' }));
    await userEvent.click(await screen.findByRole('button', { name: 'Show closed' }));
    await userEvent.keyboard('{Escape}');
    await userEvent.click(screen.getByRole('button', { name: 'Save…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Save filter' });
    await userEvent.type(within(dialog).getByRole('textbox', { name: 'Name' }), 'Everything{Enter}');
    const saved = await screen.findByRole('grid', { name: 'Saved filters' });
    expect(JSON.parse(localStorage.getItem('pdt.tickets.savedFilters')!)[0]).toMatchObject({ name: 'Everything', projectId: project.id });
    await userEvent.click(screen.getByRole('row', { name: /All projects/ }));
    await userEvent.click(screen.getByRole('button', { name: 'Clear' }));
    await waitFor(() => expect(lastList(calls)).toEqual({ limit: '100', stage: 'draft,ready' }));
    expect(screen.queryByRole('button', { name: 'Save…' })).not.toBeInTheDocument();
    await userEvent.click(within(saved).getByRole('row', { name: /Everything/ }));
    await waitFor(() => expect(lastList(calls)).toEqual({ limit: '100', project: project.id }));
  });

  it('deletes a saved filter with Undo on its toast', async () => {
    localStorage.setItem('pdt.tickets.savedFilters', JSON.stringify([
      { id: 'fa', name: 'Mine', projectId: null, filters: {} },
      { id: 'fb', name: 'Hot', projectId: null, filters: {} },
    ]));
    stub();
    renderWithQuery(<Harness />);
    const saved = await screen.findByRole('grid', { name: 'Saved filters' });
    await userEvent.pointer({ keys: '[MouseRight]', target: within(saved).getByRole('row', { name: /Mine/ }) });
    await userEvent.click(within(await screen.findByRole('menu', { name: 'Saved filter Mine' })).getByRole('menuitem', { name: 'Delete' }));
    await waitFor(() => expect(within(saved).queryByRole('row', { name: /Mine/ })).toBeNull());
    expect(JSON.parse(localStorage.getItem('pdt.tickets.savedFilters')!).map((f: { id: string }) => f.id)).toEqual(['fb']);
    await userEvent.click(await screen.findByRole('button', { name: 'Undo' }));
    expect(await within(saved).findByRole('row', { name: /Mine/ })).toBeInTheDocument();
    expect(JSON.parse(localStorage.getItem('pdt.tickets.savedFilters')!).map((f: { id: string }) => f.id)).toEqual(['fa', 'fb']);
  });

  it('deleting a saved filter hands focus to the next one, else the one before', async () => {
    localStorage.setItem('pdt.tickets.savedFilters', JSON.stringify([
      { id: 'fa', name: 'Mine', projectId: null, filters: {} },
      { id: 'fb', name: 'Hot', projectId: null, filters: {} },
    ]));
    stub();
    renderWithQuery(<Harness />);
    const saved = await screen.findByRole('grid', { name: 'Saved filters' });
    const del = async (name: string) => {
      await userEvent.pointer({ keys: '[MouseRight]', target: within(saved).getByRole('row', { name: new RegExp(name) }) });
      await userEvent.click(within(await screen.findByRole('menu', { name: `Saved filter ${name}` })).getByRole('menuitem', { name: 'Delete' }));
    };
    await del('Mine');
    await waitFor(() => expect(within(saved).getByRole('row', { name: /Hot/ })).toHaveFocus());
    await del('Hot');
    await waitFor(() => expect(within(saved).getByRole('row', { name: /Ready to start/ })).toHaveFocus());
  });
});
