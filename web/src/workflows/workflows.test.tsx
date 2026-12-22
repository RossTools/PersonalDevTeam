import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { InboxChoice } from '../api/gen/InboxChoice';
import type { InboxItem } from '../api/gen/InboxItem';
import type { WorkflowDoc } from '../api/gen/WorkflowDoc';
import { TopBarActionsContext, type TopBarActions } from '../shell/PhoneTopBar';
import { OpenSessionContext } from '../common/open';
import { Reply, renderWithQuery, stubApi, type Call } from '../test-utils';
import { DryRunDialog } from './DryRunDialog';
import { RunsView } from './RunsView';
import { TemplatePage } from './TemplatePage';
import { classify } from './SchemaForm';
import { CATALOG, DOC, detail } from './testData';
import { TextView } from './TextView';
import { VersionsView } from './VersionsView';
import { WorkflowPage } from './WorkflowPage';
import { groupWorkflows, WorkflowsList } from './WorkflowsList';
import { fromText, toText } from './textFormat';

afterEach(() => vi.unstubAllGlobals());

/** Below the md breakpoint: every max-width media query matches (the phone layout). */
const stubPhone = () =>
  vi.stubGlobal('matchMedia', (query: string) => ({
    matches: query.includes('max-width'),
    media: query,
    addEventListener: () => {},
    removeEventListener: () => {},
  }));

const check = { issues: [], ports: { ci: [{ id: 'out', title: 'Then' }], tell: [{ id: 'sent', title: 'Told' }, { id: 'untold', title: 'No session to tell' }, { id: 'skipped', title: 'Already sent' }] } };

function page(over = {}) {
  const calls = stubApi({
    'GET /api/workflows/w1': detail(over),
    'POST /api/workflows/check': check,
    'PUT /api/workflows/w1': (c: Call) => detail({ version: 2, doc: (c.body as { doc: WorkflowDoc }).doc }),
    'PATCH /api/workflows/w1': (c: Call) => ({ ...detail(), ...(c.body as object) }),
  });
  renderWithQuery(<WorkflowPage id="w1" catalog={CATALOG} projects={[]} onOpen={() => {}} />);
  return calls;
}

describe('workflows list', () => {
  it('has New, with Import and Export under ⋯ (Export only once there is a workflow)', async () => {
    stubApi({ 'GET /api/workflows': [] });
    const onNew = vi.fn();
    renderWithQuery(<WorkflowsList projects={[]} current={null} onOpen={() => {}} onNew={onNew} />);
    expect(screen.getByRole('heading', { name: 'Workflows' })).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'New workflow' }));
    expect(onNew).toHaveBeenCalled();
    await screen.findByText('No workflows yet.');
    await userEvent.click(screen.getByRole('button', { name: 'Import or export workflows' }));
    expect(screen.getByRole('menuitem', { name: 'Import…' })).toBeEnabled();
    expect(screen.getByRole('menuitem', { name: 'Export…' })).toHaveAttribute('aria-disabled', 'true');
  });

  it('badges only the exceptions, and marks the off ones Off', async () => {
    const w = (id: string, over: object) => ({ ...detail({ id, name: id, enabled: true, builtin: 'x' }), ...over });
    stubApi({ 'GET /api/workflows': [
      w('built', {}), w('off', { enabled: false }), w('mine', { builtin: null }), w('repo', { builtin: null, source: 'repo' }), w('proposed', { proposed: 2 }),
    ] });
    renderWithQuery(<WorkflowsList projects={[]} current={null} onOpen={() => {}} onNew={() => {}} />);
    const row = async (name: string) => within(await screen.findByRole('row', { name: new RegExp(name) }));
    expect((await row('built')).queryByText('Built in')).not.toBeInTheDocument();
    expect((await row('built')).getByRole('img', { name: 'On' })).toBeInTheDocument();
    expect((await row('off')).getByText('Off')).toBeInTheDocument();
    expect((await row('mine')).getByText('Yours')).toBeInTheDocument();
    expect((await row('repo')).getByText('Repo')).toBeInTheDocument();
    expect((await row('repo')).queryByText('Yours')).not.toBeInTheDocument();
    expect((await row('proposed')).getByText('Proposal waiting')).toBeInTheDocument();
    expect(screen.queryByText('Create and edit workflows on a computer.')).not.toBeInTheDocument();
  });

  it('on a phone, says where workflows are made', async () => {
    stubPhone();
    stubApi({ 'GET /api/workflows': [detail()] });
    renderWithQuery(<WorkflowsList projects={[]} current={null} onOpen={() => {}} onNew={() => {}} />);
    expect(await screen.findByText('Create and edit workflows on a computer.')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'New workflow' })).not.toBeInTheDocument();
  });
});

describe('template page', () => {
  it('shows a built-in template\'s params as text, not disabled inputs', async () => {
    stubApi({ 'GET /api/workflow-templates/builtin%3At': {
      id: 'builtin:t', name: 'Tell', description: 'Tells the agent.', builtin: true, category: 'other', doc: DOC, createdAt: 1, updatedAt: 1,
      params: [{ id: 'message', title: 'Message', description: '', type: 'text', default: '{{trigger.notice.text}}', required: false }],
    } });
    renderWithQuery(<TemplatePage id="builtin:t" catalog={CATALOG} onUse={() => {}} onDeleted={() => {}} />);
    const params = await screen.findByLabelText('Parameters');
    expect(within(params).getByText(/Message/)).toBeInTheDocument();
    expect(within(params).getByText(/Long text · optional/)).toBeInTheDocument();
    expect(within(params).getByText('{{trigger.notice.text}}')).toBeInTheDocument();
    expect(screen.queryByRole('textbox', { name: 'Param 1 id' })).not.toBeInTheDocument();
    expect(screen.getByText('1 parameter')).toBeInTheDocument();
  });
});

describe('workflow page', () => {
  it('draws the graph, edits the draft and saves it as a version', async () => {
    const calls = page();
    expect(await screen.findByText('CI failed')).toBeInTheDocument();
    expect(screen.getByText('Tell the agent')).toBeInTheDocument();
    expect(screen.queryByRole('group', { name: 'Unsaved changes' })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Details' }));
    const name = within(screen.getByRole('region', { name: 'Workflow details' })).getByRole('textbox', { name: 'Name' });
    await userEvent.clear(name);
    await userEvent.type(name, 'Renamed');
    const bar = screen.getByRole('group', { name: 'Unsaved changes' });
    await userEvent.type(within(bar).getByRole('textbox', { name: 'Note for this version' }), 'new name');
    await waitFor(() => expect(within(bar).getByRole('button', { name: 'Save' })).toBeEnabled());
    await userEvent.click(within(bar).getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PUT')?.body).toMatchObject({ note: 'new name', propose: false, doc: { name: 'Renamed' } }));
    await waitFor(() => expect(screen.queryByRole('group', { name: 'Unsaved changes' })).not.toBeInTheDocument());
  });

  it('keeps the side panel closed until a node or Details opens it; Esc or ✕ closes it', async () => {
    page();
    expect(await screen.findByText('CI failed')).toBeInTheDocument();
    expect(screen.queryByRole('complementary', { name: 'Panel' })).not.toBeInTheDocument();
    const details = screen.getByRole('button', { name: 'Details' });
    await userEvent.click(details);
    expect(details).toHaveAttribute('aria-pressed', 'true');
    const name = within(screen.getByRole('region', { name: 'Workflow details' })).getByRole('textbox', { name: 'Name' });
    await userEvent.click(name);
    await userEvent.keyboard('{Escape}');
    expect(screen.queryByRole('complementary', { name: 'Panel' })).not.toBeInTheDocument();
    // Focus goes back to Details, not the page.
    await waitFor(() => expect(document.activeElement).toBe(details));
    await userEvent.click(details);
    await userEvent.click(within(screen.getByRole('region', { name: 'Workflow details' })).getByRole('button', { name: 'Close the panel' }));
    expect(screen.queryByRole('complementary', { name: 'Panel' })).not.toBeInTheDocument();
    await waitFor(() => expect(document.activeElement).toBe(details));
    // Details again closes it too.
    await userEvent.click(details);
    await userEvent.click(details);
    expect(screen.queryByRole('complementary', { name: 'Panel' })).not.toBeInTheDocument();
  });

  it('removes a step from the outline, focus going to the row in its place, and undo brings it back', async () => {
    page();
    await userEvent.click(await screen.findByRole('radio', { name: 'Outline' }));
    const steps = screen.getByRole('treegrid', { name: 'Steps' });
    expect(within(steps).getByText('Tell the agent')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Actions for Tell the agent' }));
    await userEvent.click(await screen.findByRole('menuitem', { name: 'Remove' }));
    await waitFor(() => expect(within(steps).queryByText('Tell the agent')).not.toBeInTheDocument());
    // Focus goes to the row in its place, not the page.
    await waitFor(() => expect(within(steps).getAllByRole('row')).toContain(document.activeElement));
    await userEvent.click(screen.getByRole('button', { name: 'Undo' }));
    expect(within(steps).getByText('Tell the agent')).toBeInTheDocument();
  });

  it("closing a step's panel hands focus back to its row in the outline", async () => {
    page();
    await userEvent.click(await screen.findByRole('radio', { name: 'Outline' }));
    const steps = screen.getByRole('treegrid', { name: 'Steps' });
    await userEvent.click(within(steps).getByText('Tell the agent'));
    const panel = await screen.findByRole('complementary', { name: 'Panel' });
    await userEvent.click(within(panel).getByRole('button', { name: 'Close the panel' }));
    expect(screen.queryByRole('complementary', { name: 'Panel' })).not.toBeInTheDocument();
    await waitFor(() => expect(document.activeElement).toBe(within(steps).getByRole('row', { name: /^Tell the agent/ })));
  });

  it('says quietly in the outline where a run ends, with the outcome\'s label', async () => {
    page();
    await userEvent.click(await screen.findByRole('radio', { name: 'Outline' }));
    const steps = screen.getByRole('treegrid', { name: 'Steps' });
    expect(await within(steps).findByRole('row', { name: /^No session to tell/ })).toHaveTextContent('No session to tell→ ends here');
    expect(within(steps).queryByText(/untold/)).not.toBeInTheDocument();
  });

  it('asks before turning a workflow on, saying what it runs on and can do', async () => {
    const calls = page();
    await userEvent.click(await screen.findByRole('switch', { name: 'Enabled' }));
    const dlg = await screen.findByRole('dialog', { name: /Turn on CI to agent/ });
    expect(within(dlg).getByText('CI failed')).toBeInTheDocument();
    expect(within(dlg).getByText('Tell the agent')).toBeInTheDocument();
    await userEvent.click(within(dlg).getByRole('button', { name: 'Turn on' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ enabled: true }));
  });

  it("is read-only when it lives in the repo, and shows an agent's proposal", async () => {
    page({ source: 'repo', repoFile: '.pdt/workflows/ci.json', proposed: 3 });
    expect(await screen.findByText(/lives in the repo \(\.pdt\/workflows\/ci\.json\)/)).toBeInTheDocument();
    expect(screen.getByText('An agent proposed version 3.')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Add node' })).not.toBeInTheDocument();
  });

  it('warns about a label the repository lacks in its own banner', async () => {
    page({ issues: [{ severity: 'warning', code: 'unknown_label', node: 'labels',
      message: "Add the CI labels: label `windows` doesn't exist on o/r (close: `ci:windows`)." }] });
    const banner = (await screen.findByText("Doesn't match the repository:")).closest('[data-tone]') as HTMLElement;
    expect(within(banner).getByText(/label `windows` doesn't exist on o\/r \(close: `ci:windows`\)/)).toBeInTheDocument();
    expect(screen.queryByText('Not set up on this host yet:')).not.toBeInTheDocument();
  });

  it("accepts or discards an agent's proposal from its banner", async () => {
    const calls = stubApi({
      'GET /api/workflows/w1': detail({ proposed: 2 }),
      'POST /api/workflows/check': check,
      'POST /api/workflows/w1/versions/2/accept': detail({ version: 2 }),
      'POST /api/workflows/w1/versions/2/discard': detail(),
    });
    renderWithQuery(<WorkflowPage id="w1" catalog={CATALOG} projects={[]} onOpen={() => {}} />);
    const banner = (await screen.findByText(/An agent proposed version 2/)).closest('[data-tone]') as HTMLElement;
    expect(within(banner).getByRole('button', { name: 'Review' })).toBeInTheDocument();
    expect(within(banner).getByRole('button', { name: 'Accept' })).toBeInTheDocument();
    await userEvent.click(within(banner).getByRole('button', { name: 'Discard' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path === '/api/workflows/w1/versions/2/discard')).toBe(true));
    // Discarded: the banner goes.
    await waitFor(() => expect(screen.queryByText(/An agent proposed version 2/)).not.toBeInTheDocument());
  });

  it('asks before Accept replaces unsaved changes', async () => {
    const calls = stubApi({
      'GET /api/workflows/w1': detail({ proposed: 2 }),
      'POST /api/workflows/check': check,
      'POST /api/workflows/w1/versions/2/accept': detail({ version: 2 }),
    });
    renderWithQuery(<WorkflowPage id="w1" catalog={CATALOG} projects={[]} onOpen={() => {}} />);
    await userEvent.click(await screen.findByRole('button', { name: 'Details' }));
    const name = within(await screen.findByRole('region', { name: 'Workflow details' })).getByRole('textbox', { name: 'Name' });
    await userEvent.type(name, ' edited');
    expect(screen.getByRole('group', { name: 'Unsaved changes' })).toBeInTheDocument();
    const banner = screen.getByText(/An agent proposed version 2/).closest('[data-tone]') as HTMLElement;
    await userEvent.click(within(banner).getByRole('button', { name: 'Accept' }));
    const ask = await screen.findByRole('alertdialog', { name: /Accept and lose your unsaved changes/ });
    await userEvent.click(within(ask).getByRole('button', { name: 'Accept' }));
    await waitFor(() => expect(calls.some((c) => c.path === '/api/workflows/w1/versions/2/accept')).toBe(true));
    await waitFor(() => expect(screen.queryByRole('group', { name: 'Unsaved changes' })).not.toBeInTheDocument());
  });
});

describe('workflow page on a phone', () => {
  it('opens on the outline, shows nothing that edits, and enables from ⋯', async () => {
    stubPhone();
    const calls = stubApi({
      'GET /api/workflows/w1': detail({ enabled: false }),
      'POST /api/workflows/check': check,
      'PATCH /api/workflows/w1': (c: Call) => ({ ...detail(), ...(c.body as object) }),
    });
    let actions: { entries: TopBarActions } | null = null;
    renderWithQuery(
      <TopBarActionsContext.Provider value={(a) => { actions = a; }}>
        <WorkflowPage id="w1" catalog={CATALOG} projects={[]} onOpen={() => {}} />
      </TopBarActionsContext.Provider>,
    );
    const steps = await screen.findByRole('treegrid', { name: 'Steps' });
    expect(within(steps).getByText('Tell the agent')).toBeInTheDocument();
    // Outline first on a phone.
    expect(screen.getByRole('radiogroup', { name: 'View' })).toHaveTextContent(/^OutlineRunsGraphTextVersions$/);
    expect(screen.getByRole('radio', { name: 'Outline' })).toBeChecked();
    for (const name of ['Dry run', 'Run now', 'More workflow actions', 'Add trigger', 'Actions for Tell the agent']) {
      expect(screen.queryByRole('button', { name })).not.toBeInTheDocument();
    }
    expect(screen.queryByRole('switch', { name: 'Enabled' })).not.toBeInTheDocument();
    // Read-only on a phone is not "in the repo": this one lives in PDT.
    expect(screen.queryByText('In the repo')).not.toBeInTheDocument();
    // A step opens read-only.
    await userEvent.click(within(steps).getByText('Tell the agent'));
    const sheet = await screen.findByRole('dialog');
    // A plain field, or the code editor once an earlier test has loaded it (read-only by aria-readonly).
    for (const box of within(sheet).queryAllByRole('textbox')) expect(box.hasAttribute('readonly') || box.getAttribute('aria-readonly') === 'true', box.outerHTML).toBe(true);
    await userEvent.keyboard('{Escape}');
    // ⋯ has Enable…, which asks first (without a dry run on the phone).
    await waitFor(() => expect(actions).not.toBeNull());
    const entries = actions!.entries();
    expect(entries.map((e) => ('label' in e ? e.label : null))).toEqual(['Enable…']);
    act(() => (entries[0] as { onSelect: () => void }).onSelect());
    const ask = await screen.findByRole('dialog', { name: 'Turn on CI to agent?' });
    expect(within(ask).queryByRole('button', { name: 'Dry run first' })).not.toBeInTheDocument();
    await userEvent.click(within(ask).getByRole('button', { name: 'Turn on' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ enabled: true }));
  });

  it("accepts an agent's proposal, from the banner and the Versions tab, though it edits nothing", async () => {
    stubPhone();
    const calls = stubApi({
      'GET /api/workflows/w1': detail({ proposed: 2 }),
      'POST /api/workflows/check': check,
      'GET /api/workflows/w1/versions': [
        { workflowId: 'w1', version: 2, author: 'agent', status: 'proposed', note: 'add a step', proposedBy: 'PM', createdAt: 2 },
        { workflowId: 'w1', version: 1, author: 'user', status: 'saved', note: '', proposedBy: null, createdAt: 1 },
      ],
      'GET /api/workflows/w1/diff': { nodesAdded: ['note'], nodesRemoved: [], nodesChanged: [], edgesAdded: [], edgesRemoved: [], metaChanged: false, unified: '--- v1\n+++ v2\n@@ -1,1 +1,2 @@\n {\n+  "x": 1\n' },
      'POST /api/workflows/w1/versions/2/accept': detail({ version: 2 }),
    });
    renderWithQuery(<WorkflowPage id="w1" catalog={CATALOG} projects={[]} onOpen={() => {}} />);
    const banner = (await screen.findByText(/An agent proposed version 2/)).closest('[data-tone]') as HTMLElement;
    expect(within(banner).getByRole('button', { name: 'Accept' })).toBeInTheDocument();
    await userEvent.click(screen.getByRole('radio', { name: 'Versions' }));
    const bar = await screen.findByRole('toolbar', { name: 'Version actions' });
    expect(within(bar).getByText(/v2 · PM/)).toBeInTheDocument();
    expect(within(bar).getByRole('button', { name: 'Discard' })).toBeInTheDocument();
    await userEvent.click(within(bar).getByRole('button', { name: 'Accept' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path === '/api/workflows/w1/versions/2/accept')).toBe(true));
  });
});

describe('text view', () => {
  it('applies a document that reads and shows why one does not', async () => {
    const onChange = vi.fn();
    renderWithQuery(<TextView doc={DOC} onChange={onChange} />);
    const editor = await screen.findByRole('textbox', { name: 'Workflow as JSON' });
    expect(editor.textContent).toContain('"name": "CI to agent"');
    await userEvent.click(screen.getByRole('radio', { name: 'TOML' }));
    await waitFor(() => expect(screen.getByRole('textbox', { name: 'Workflow as TOML' }).textContent).toContain('name = "CI to agent"'));
  });

  it('round-trips JSON and TOML, leaving out nulls', () => {
    const doc = { ...DOC, nodes: [{ ...DOC.nodes[0], timeoutMs: null }, DOC.nodes[1]] } as WorkflowDoc;
    const back = fromText(toText(doc, 'toml'), 'toml');
    expect('doc' in back && back.doc.nodes[1].config).toEqual(DOC.nodes[1].config);
    expect('doc' in back && 'timeoutMs' in back.doc.nodes[0]).toBe(false);
    expect(fromText('{"name": 1}', 'json')).toEqual({ error: 'name must be text' });
    expect('error' in fromText('{', 'json')).toBe(true);
  });
});

describe('runs view', () => {
  const run = (status: string, steps: object[]) => ({
    id: 'r1', workflowId: 'w1', workflowName: 'CI to agent', version: 1, status, runKey: 'k', triggerEventId: null, triggerNode: 'ci',
    trigger: { type: 'ci.run_failed', ticketKey: 'PDT-1' }, projectId: null, ticketId: null, attemptId: null, parentRunId: null,
    parentStepId: null, error: status === 'failed' ? 'tell failed' : null, output: null, wakeAt: null, startedAt: 1, resumedAt: null, endedAt: null, steps,
    resumeFrom: null as string | null,
  });
  const step = (id: string, nodeId: string, status: string, extra = {}) => ({
    id, runId: 'r1', seq: id === 's1' ? 1 : 2, nodeId, kind: nodeId === 'ci' ? 'ci.run_failed' : 'gate', status, input: {}, output: null,
    port: status === 'succeeded' ? 'out' : null, attempts: 1, error: null, wakeAt: null, wait: null, startedAt: 1, endedAt: null, ...extra,
  });

  const gateItem = (choices: InboxChoice[]): InboxItem => ({
    id: 'g1', kind: 'gate', group: 'gate', status: 'open', projectId: null, ticketId: null, ticketKey: null, ticketTitle: null,
    attemptId: null, sessionId: null, runId: 'r2', stepId: 's2', personaId: null, personaName: null, changeRequest: null, title: 'Go on?',
    body: { question: 'Go on?' }, choices, resolution: null, createdAt: 1, resolvedAt: null,
  });
  const waitingRun = (choices: string[]) =>
    ({ ...run('waiting', [step('s1', 'ci', 'succeeded'), step('s2', 'tell', 'waiting', { wait: { answer: { question: 'Go on?', choices } } })]), id: 'r2' });

  it('lists runs, retries a failed one and answers a waiting gate through its Inbox item', async () => {
    const failed = run('failed', [step('s1', 'ci', 'succeeded'), step('s2', 'tell', 'failed', { error: 'no session' })]);
    const waiting = waitingRun(['yes', 'no']);
    const calls = stubApi({
      'GET /api/workflow-runs': [failed, waiting],
      'GET /api/workflow-runs/r1': failed,
      'GET /api/workflow-runs/r2': waiting,
      'GET /api/workflows/w1/versions/1': { workflowId: 'w1', version: 1, author: 'user', status: 'saved', note: '', createdAt: 1, doc: DOC },
      'POST /api/workflows/check': check,
      'POST /api/workflow-runs/r1/retry': { ...failed, status: 'running' },
      'GET /api/inbox': { items: [gateItem([{ id: 'yes', title: 'Yes, go on', primary: true }, { id: 'no', title: 'No', primary: false }])], snoozed: [], total: 1 },
      'POST /api/inbox/g1/answer': {},
    });
    let runId: string | null = null;
    const { rerender } = renderWithQuery(<RunsView workflowId="w1" catalog={CATALOG} runId={runId} onRunChange={(id) => { runId = id; }} />);
    const detail = await screen.findByRole('region', { name: 'Run' });
    expect(within(detail).getByText('tell failed')).toBeInTheDocument();
    expect(await within(detail).findByText('no session')).toBeInTheDocument();
    await userEvent.click(within(detail).getByRole('button', { name: 'Retry from the failed step' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path.endsWith('/retry'))).toBe(true));
    await userEvent.click(within(screen.getByRole('navigation', { name: 'Runs' })).getAllByRole('row')[1]);
    rerender(<RunsView workflowId="w1" catalog={CATALOG} runId={runId} onRunChange={() => {}} />);
    expect(await screen.findByText('Go on?')).toBeInTheDocument();
    // The choice's title, not its id.
    await userEvent.click(await screen.findByRole('button', { name: 'Yes, go on' }));
    await waitFor(() => expect(calls.find((c) => c.path.endsWith('/answer'))?.body).toEqual({ choice: 'yes' }));
    expect(calls.some((c) => c.path.startsWith('/api/workflow-runs/') && c.path.endsWith('/answer'))).toBe(false);
  });

  it('asks again before a gate choice that always asks or acts outside PDT, and says it was confirmed', async () => {
    const waiting = waitingRun(['approve_merge', 'hand_to_coder']);
    const calls = stubApi({
      'GET /api/workflow-runs': [waiting],
      'GET /api/workflow-runs/r2': waiting,
      'GET /api/workflows/w1/versions/1': { workflowId: 'w1', version: 1, author: 'user', status: 'saved', note: '', createdAt: 1, doc: DOC },
      'POST /api/workflows/check': check,
      'GET /api/inbox': { items: [gateItem([
        { id: 'approve_merge', title: 'Approve & merge', primary: false, outward: true },
        { id: 'hand_to_coder', title: 'Hand to a Coder', primary: true, confirm: "a Coder runs the pull request's code on this computer" },
      ])], snoozed: [], total: 1 },
      'POST /api/inbox/g1/answer': {},
    });
    renderWithQuery(<RunsView workflowId="w1" catalog={CATALOG} runId="r2" onRunChange={() => {}} />);
    await userEvent.click(await screen.findByRole('button', { name: 'Hand to a Coder' }));
    expect(await screen.findByText(/Press again to confirm: A Coder runs the pull request's code on this computer/)).toBeInTheDocument();
    expect(calls.some((c) => c.path.endsWith('/answer'))).toBe(false);
    await userEvent.click(screen.getByRole('button', { name: 'Confirm hand to a Coder' }));
    await waitFor(() => expect(calls.find((c) => c.path.endsWith('/answer'))?.body).toEqual({ choice: 'hand_to_coder', confirmed: true }));
  });

  it('on a phone: the list is its own screen, and a run is its steps, each opening to its input and output', async () => {
    const failed = run('failed', [step('s1', 'ci', 'succeeded', { input: { ticket: 'PDT-1' } }), step('s2', 'tell', 'failed', { error: 'no session' })]);
    stubApi({
      'GET /api/workflow-runs': [failed],
      'GET /api/workflow-runs/r1': failed,
      'GET /api/workflows/w1/versions/1': { workflowId: 'w1', version: 1, author: 'user', status: 'saved', note: '', createdAt: 1, doc: DOC },
      'POST /api/workflows/check': check,
    });
    const onRunChange = vi.fn();
    const { rerender } = renderWithQuery(<RunsView workflowId="w1" catalog={CATALOG} runId={null} onRunChange={onRunChange} viewOnly />);
    const list = await screen.findByRole('navigation', { name: 'Runs' });
    await userEvent.click(await within(list).findByRole('row', { name: /ci\.run_failed/ }));
    expect(onRunChange).toHaveBeenCalledWith('r1');
    expect(screen.queryByRole('region', { name: 'Run' })).not.toBeInTheDocument();
    rerender(<RunsView workflowId="w1" catalog={CATALOG} runId="r1" onRunChange={onRunChange} viewOnly />);
    const detail = await screen.findByRole('region', { name: 'Run' });
    expect(screen.queryByRole('navigation', { name: 'Runs' })).not.toBeInTheDocument();
    expect(within(detail).queryByRole('button', { name: 'Retry from the failed step' })).not.toBeInTheDocument();
    expect(within(detail).queryByRole('application')).not.toBeInTheDocument();
    expect(await within(detail).findByText('no session')).toBeInTheDocument();
    const steps = within(detail).getByRole('list', { name: 'Steps' });
    const first = within(steps).getAllByRole('button')[0];
    expect(first).toHaveAttribute('aria-expanded', 'false');
    expect(within(steps).queryByText(/"ticket": "PDT-1"/)).not.toBeInTheDocument();
    await userEvent.click(first);
    expect(first).toHaveAttribute('aria-expanded', 'true');
    expect(within(steps).getByText(/"ticket": "PDT-1"/)).toBeInTheDocument();
  });

  it('says on a pull request\'s row and its step what its run waits on', async () => {
    const waiting = {
      ...run('waiting', [step('s1', 'ci', 'succeeded'), step('s2', 'tell', 'waiting', { kind: 'wait', output: { note: 'Waiting on main · PDT-639' } })]),
      trigger: { type: 'github.pull_request.opened', repo: 'o/r', number: 633 },
      output: { note: 'Waiting on main · PDT-639' },
    };
    stubApi({
      'GET /api/workflow-runs': [waiting],
      'GET /api/workflow-runs/r1': waiting,
      'GET /api/workflows/w1/versions/1': { workflowId: 'w1', version: 1, author: 'user', status: 'saved', note: '', createdAt: 1, doc: DOC },
      'POST /api/workflows/check': check,
    });
    renderWithQuery(<RunsView workflowId="w1" catalog={CATALOG} runId={null} onRunChange={() => {}} />);
    const list = await screen.findByRole('navigation', { name: 'Runs' });
    const row = await within(list).findByRole('row', { name: /o\/r#633/ });
    expect(within(row).getByText(/Waiting on main · PDT-639/)).toBeInTheDocument();
    const steps = await screen.findByRole('list', { name: 'Steps' });
    expect(within(steps).getByText('Waiting on main · PDT-639')).toBeInTheDocument();
  });

  it('with no runs, offers a dry run and says to turn an off workflow on', async () => {
    stubApi({ 'GET /api/workflow-runs': [] });
    const onDryRun = vi.fn();
    renderWithQuery(<RunsView workflowId="w1" catalog={CATALOG} runId={null} onRunChange={() => {}} enabled={false} onDryRun={onDryRun} />);
    expect(await screen.findByText(/Turn it on to run on its trigger\./)).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Dry run' }));
    expect(onDryRun).toHaveBeenCalled();
  });

  it('leaves the "Nothing to do" runs out until they are asked for', async () => {
    const failed = run('failed', [step('s1', 'ci', 'succeeded')]);
    const quiet = { ...run('quiet', [step('s1', 'ci', 'succeeded')]), id: 'r2', trigger: { type: 'schedule.fired' } };
    const calls = stubApi({
      'GET /api/workflow-runs': (c: { path: string }) => (c.path.includes('quiet=false') ? [failed] : [quiet, failed]),
      'GET /api/workflow-runs/r1': failed,
      'GET /api/workflow-runs/r2': quiet,
      'GET /api/workflows/w1/versions/1': { workflowId: 'w1', version: 1, author: 'user', status: 'saved', note: '', createdAt: 1, doc: DOC },
      'POST /api/workflows/check': check,
    });
    renderWithQuery(<RunsView workflowId="w1" catalog={CATALOG} runId={null} onRunChange={() => {}} />);
    const list = await screen.findByRole('navigation', { name: 'Runs' });
    expect(await within(list).findByRole('row', { name: /ci\.run_failed/ })).toBeInTheDocument();
    expect(within(list).queryByRole('row', { name: /schedule\.fired/ })).not.toBeInTheDocument();
    expect(calls.find((c) => c.path.startsWith('/api/workflow-runs?'))?.path).toContain('quiet=false');
    await userEvent.click(within(list).getByRole('switch', { name: 'Show “Nothing to do” runs' }));
    expect(await within(list).findByRole('row', { name: /schedule\.fired/ })).toBeInTheDocument();
  });

  it('opens an agent step\'s session from its step', async () => {
    const ended = run('succeeded', [step('s1', 'ci', 'succeeded'), step('s2', 'tell', 'succeeded', { output: { outcome: 'done', sessionId: 'sx' } })]);
    stubApi({
      'GET /api/workflow-runs': [ended],
      'GET /api/workflow-runs/r1': ended,
      'GET /api/workflows/w1/versions/1': { workflowId: 'w1', version: 1, author: 'user', status: 'saved', note: '', createdAt: 1, doc: DOC },
      'POST /api/workflows/check': check,
      'GET /api/sessions/sx': { id: 'sx', projectId: 'p1' },
    });
    const open = vi.fn();
    renderWithQuery(<OpenSessionContext.Provider value={open}><RunsView workflowId="w1" catalog={CATALOG} runId={null} onRunChange={() => {}} /></OpenSessionContext.Provider>);
    const steps = await screen.findByRole('list', { name: 'Steps' });
    const buttons = await within(steps).findAllByRole('button', { name: 'Open session' });
    expect(buttons).toHaveLength(1);
    await userEvent.click(buttons[0]);
    await waitFor(() => expect(open).toHaveBeenCalledWith(expect.objectContaining({ id: 'sx', projectId: 'p1' })));
  });

  it('resumes a run from the agent step it timed out at', async () => {
    const ended = { ...run('succeeded', [step('s1', 'ci', 'succeeded'), step('s2', 'tell', 'succeeded', { port: 'timeout' })]), resumeFrom: 's2' };
    const calls = stubApi({
      'GET /api/workflow-runs': [ended],
      'GET /api/workflow-runs/r1': ended,
      'GET /api/workflows/w1/versions/1': { workflowId: 'w1', version: 1, author: 'user', status: 'saved', note: '', createdAt: 1, doc: DOC },
      'POST /api/workflows/check': check,
      'POST /api/workflow-runs/r1/resume': { ...ended, status: 'running', resumeFrom: null },
    });
    renderWithQuery(<RunsView workflowId="w1" catalog={CATALOG} runId={null} onRunChange={() => {}} />);
    const detail = await screen.findByRole('region', { name: 'Run' });
    await userEvent.click(within(detail).getByRole('button', { name: 'Resume from tell' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path.endsWith('/resume'))).toBe(true));
    await waitFor(() => expect(within(detail).queryByRole('button', { name: 'Resume from tell' })).not.toBeInTheDocument());
  });
});

describe('versions', () => {
  it("shows a proposal's diff and accepts it", async () => {
    const calls = stubApi({
      'GET /api/workflows/w1/versions': [
        { workflowId: 'w1', version: 2, author: 'agent', status: 'proposed', note: 'add a step', createdAt: 2 },
        { workflowId: 'w1', version: 1, author: 'user', status: 'saved', note: '', createdAt: 1 },
      ],
      'GET /api/workflows/w1/diff': { nodesAdded: ['note'], nodesRemoved: [], nodesChanged: [], edgesAdded: [], edgesRemoved: [], metaChanged: false, unified: '--- v1\n+++ v2\n@@ -1,1 +1,2 @@\n {\n+  "x": 1\n' },
      'POST /api/workflows/w1/versions/2/accept': detail({ version: 2 }),
    });
    const onChanged = vi.fn();
    renderWithQuery(<VersionsView w={detail({ proposed: 2 })} dirty={false} onChanged={onChanged} />);
    expect(await screen.findByText('added note')).toBeInTheDocument();
    expect(screen.getByText(/An agent proposed this change/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Accept' }));
    await waitFor(() => expect(onChanged).toHaveBeenCalled());
    expect(calls.some((c) => c.path === '/api/workflows/w1/versions/2/accept')).toBe(true);
  });

  it('keeps Accept and Discard above the diff, which wraps its long lines instead of widening the pane', async () => {
    const long = `+  "prompt": "${'a very long line '.repeat(40)}"`;
    stubApi({
      'GET /api/workflows/w1/versions': [
        { workflowId: 'w1', version: 2, author: 'agent', status: 'proposed', note: '', proposedBy: null, createdAt: 2 },
        { workflowId: 'w1', version: 1, author: 'user', status: 'saved', note: '', proposedBy: null, createdAt: 1 },
      ],
      'GET /api/workflows/w1/diff': { nodesAdded: [], nodesRemoved: [], nodesChanged: ['ci'], edgesAdded: [], edgesRemoved: [], metaChanged: false, unified: `--- v1\n+++ v2\n@@ -1,1 +1,2 @@\n {\n${long}\n` },
    });
    renderWithQuery(<VersionsView w={detail({ proposed: 2 })} dirty={false} onChanged={() => {}} />);
    const line = await screen.findByText(/a very long line/);
    const bar = screen.getByRole('toolbar', { name: 'Version actions' });
    expect(within(bar).getByRole('button', { name: 'Accept' })).toBeInTheDocument();
    // The buttons sit outside the box that scrolls, and nothing in the pane may grow wider than it.
    const scroller = line.closest('.overflow-auto') as HTMLElement;
    expect(scroller).not.toBeNull();
    expect(scroller.contains(bar)).toBe(false);
    expect(scroller.className).toContain('min-w-0');
    expect(screen.getByRole('region', { name: 'Version' }).className).toContain('min-w-0');
    expect(line.closest('td')?.className).toMatch(/whitespace-pre-wrap.*wrap-anywhere/);
  });
});

describe('dry run', () => {
  it('runs the draft against a written event and shows what it would do', async () => {
    const calls = stubApi({
      'GET /api/events': [],
      'POST /api/workflows/check': check,
      'POST /api/workflows/dry-run': {
        issues: [],
        run: { triggers: [{ node: 'ci', matched: true, reason: null }], status: 'succeeded', steps: [
          { nodeId: 'ci', kind: 'ci.run_failed', input: {}, port: 'out', output: {}, error: null },
          { nodeId: 'tell', kind: 'session.send', input: {}, port: 'sent', output: { would: 'tell the agent: CI failed' }, error: null },
        ] },
      },
    });
    renderWithQuery(<DryRunDialog open onOpenChange={() => {}} doc={DOC} workflowId="w1" catalog={CATALOG} />);
    await userEvent.click(screen.getByRole('radio', { name: 'Write one' }));
    const payload = screen.getByRole('textbox', { name: 'Payload' });
    expect((payload as HTMLTextAreaElement).value).toContain('"attemptId"');
    fireEvent.change(payload, { target: { value: '{"ticketId": "t1"}' } });
    await userEvent.click(within(screen.getByRole('dialog')).getAllByRole('button', { name: 'Dry run' }).at(-1)!);
    expect(await screen.findByText('Would tell the agent: CI failed')).toBeInTheDocument();
    expect(screen.getByText('Would end: Succeeded')).toBeInTheDocument();
    expect(calls.find((c) => c.path === '/api/workflows/dry-run')?.body).toMatchObject({ doc: DOC, workflowId: 'w1', event: { type: 'ci.run_failed', payload: { ticketId: 't1' } }, eventId: null });
  });

  it('reports a dry run the server refused', async () => {
    stubApi({ 'GET /api/events': [], 'POST /api/workflows/dry-run': new Reply(400, { code: 'invalid_input', message: 'give event or eventId' }) });
    renderWithQuery(<DryRunDialog open onOpenChange={() => {}} doc={DOC} catalog={CATALOG} />);
    await userEvent.click(screen.getByRole('radio', { name: 'Write one' }));
    await userEvent.click(within(screen.getByRole('dialog')).getAllByRole('button', { name: 'Dry run' }).at(-1)!);
    expect(await screen.findByText('give event or eventId')).toBeInTheDocument();
  });
});

describe('schema form', () => {
  const kind = (id: string) => CATALOG.find((k) => k.id === id)!.configSchema as Record<string, unknown>;
  const prop = (id: string, key: string) => classify((kind(id).properties as Record<string, Record<string, unknown>>)[key], kind(id));

  it('reads the kinds of field the catalog uses', () => {
    expect(prop('gate', 'choices').field.kind).toBe('strings');
    expect(prop('gate', 'ahead').field.kind).toBe('objects');
    expect(prop('gate', 'ask').field).toMatchObject({ kind: 'enum', options: [{ value: 'wait' }, { value: 'skip' }] });
    expect(prop('session.send', 'text').field).toEqual({ kind: 'markdown' });
    expect(prop('gate', 'question').field).toEqual({ kind: 'markdown' });
    expect(prop('workflow.call', 'input').field).toEqual({ kind: 'json' });
    expect(prop('session.send', 'attempt')).toMatchObject({ field: { kind: 'string' }, nullable: true });
    expect(prop('ticket.finish', 'deleteBranch')).toMatchObject({ field: { kind: 'boolean' }, tpl: true });
    expect(prop('wait', 'ms')).toMatchObject({ field: { kind: 'number', integer: true }, tpl: true, nullable: true });
    expect(prop('wait', 'event').field.kind).toBe('object');
  });
});

describe('workflows list', () => {
  it('groups by where workflows apply: this host, personal, then projects by name', () => {
    const w = (id: string, scope: string, projectId: string | null = null) => ({ ...detail({ id, scope: scope as never, projectId }) });
    const groups = groupWorkflows([w('a', 'project', 'p2'), w('b', 'personal'), w('c', 'host'), w('d', 'project', 'p1')],
      [{ id: 'p1', name: 'Alpha' } as never, { id: 'p2', name: 'Beta' } as never]);
    expect(groups.map((g) => [g.label, g.items.map((i) => i.id)])).toEqual([['This host', ['c']], ['Personal', ['b']], ['Alpha', ['d']], ['Beta', ['a']]]);
  });
});
